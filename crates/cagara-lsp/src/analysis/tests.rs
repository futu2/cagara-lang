use super::tokens::{TY_FUNCTION, TY_PARAMETER, TY_VARIABLE};
use super::*;
use cagara_hir::workspace::{Diag, DiagKind, Severity, Workspace};
use lsp_types::{
    CompletionItemKind, DocumentHighlightKind, FoldingRangeKind, Position, Range, SymbolKind,
};
use std::path::Path;
use std::path::PathBuf;

const SRC: &str = "users : query { id = int, name = string, age = int } = table \"p\" \"users\"\n\
                       adult = .age >= 18\n\
                       q = users & where adult & agg { s = sum .age }\n\
                       bad = users & select { x = \"é\" ++ .age }\n\
                       twice = x => x + x\n\
                       shadow = users => users & where adult\n";

fn ws() -> Workspace {
    Workspace::open_with(Path::new("/nonexistent/main.cagara"), SRC.to_string())
}

/// The root-only forms of the project-wide queries, so a test can ask the
/// single-document question the way the server never does. The wrappers that
/// used to live in this module were the same three lines each and nothing in
/// production called them.
fn diagnostics(ws: &Workspace) -> Vec<Report> {
    diagnostics_with(ws, cagara_sql::Dialect::Ansi)
}

fn references(ws: &Workspace, pos: Position, include_declaration: bool) -> Vec<(PathBuf, Range)> {
    references_across(ws, &[ws.root], pos, include_declaration)
}

fn rename(ws: &Workspace, pos: Position, new_name: &str) -> Rename {
    rename_across(ws, &[ws.root], pos, new_name)
}

fn workspace_symbols(ws: &Workspace) -> Vec<(PathBuf, Range, String, SymbolKind)> {
    workspace_symbols_across(ws, &[ws.root])
}

fn pos(line: u32, character: u32) -> Position {
    Position { line, character }
}

/// A diagnostic after a non-BMP character is positioned through
/// [`Positions`], so its range is exactly where the same byte offset maps
/// to: the emoji counts as one UTF-16 surrogate pair, not as its four UTF-8
/// bytes.
#[test]
fn a_diagnostic_after_a_non_bmp_character_maps_through_positions() {
    let text = "q = \"😀\" & nope\n";
    let line = text.lines().next().expect("one line");
    // What the compiler stores: the trimmed line, a 1-based **byte** column
    // and a width in **characters**.
    let d = Diag {
        severity: Severity::Error,
        kind: DiagKind::Other,
        path: "/nonexistent/main.cagara".into(),
        line: 1,
        col: line.find("nope").expect("nope") + 1,
        message: "boom".into(),
        source: line.to_string(),
        width: 4,
        suggestions: Vec::new(),
    };
    let p = Positions::new(text);
    let start = line.find("nope").expect("nope");
    let r = diag_range(&p, &d);
    assert_eq!(r.start, p.position(start), "{r:?}");
    assert_eq!(r.end, p.position(start + 4), "{r:?}");
    // `q = "😀" & ` is eleven UTF-16 units but thirteen bytes: the range
    // counts the first, which the byte column alone cannot.
    assert_eq!(r.start, pos(0, 11), "{r:?}");
    assert_eq!(r.end, pos(0, 15), "{r:?}");
    assert_eq!(d.col, 14, "the stored column must stay a byte offset");
}

/// Every definition that does not write its type gets one as a hint, and a
/// definition that does is left alone.
#[test]
fn an_unannotated_definition_gets_a_type_hint() {
    let hints = type_hints(&ws());
    let labels: Vec<&str> = hints.iter().map(|(_, l)| l.as_str()).collect();
    assert!(
        labels.iter().any(|l| l.contains("query { s = maybe")),
        "no hint for `q`: {labels:?}"
    );
    // `users` and `twice` write no type either; `bad` writes none and its
    // type is the error's, so it may be open.
    assert!(
        labels.iter().any(|l| l.contains("->")),
        "no hint for a function: {labels:?}"
    );
}

/// The position of `needle` in `src`, `within` characters in.
///
/// Locating a marker keeps a cursor tied to the text it is about. A
/// hard-coded line and column silently points at a different token after
/// any edit, and `occ_at`'s "ends here" fallback can resolve it to one that
/// looks plausible, so the assertion would be about something else.
fn at_in(src: &str, needle: &str, within: usize) -> Position {
    let start = src
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` is not in the source"));
    Positions::new(src).position(start + within)
}

/// [`at_in`] against the shared [`SRC`].
fn at(needle: &str, within: usize) -> Position {
    at_in(SRC, needle, within)
}

/// The tests below address `SRC` by line and column. Pin its layout so an
/// edit to `SRC` fails this one obvious assertion instead of moving every
/// cursor onto a different token.
#[test]
fn the_test_source_layout_is_pinned() {
    let lines: Vec<&str> = SRC.lines().collect();
    assert_eq!(lines.len(), 6, "{lines:?}");
    assert_eq!(lines[1], "adult = .age >= 18");
    assert_eq!(lines[2], "q = users & where adult & agg { s = sum .age }");
    assert_eq!(lines[4], "twice = x => x + x");
    assert_eq!(lines[5], "shadow = users => users & where adult");
}

fn range(line: u32, start: u32, end: u32) -> Range {
    Range {
        start: pos(line, start),
        end: pos(line, end),
    }
}

/// A column far past the line is clamped, not overflowed.
///
/// The byte offset is the line's start plus the column, and the sum used to
/// be done in `u32` — the type LSP columns are made of. A column near
/// `u32::MAX` on any line but the first overflowed it: a panic in a debug
/// build, and in release a *wrapped* offset that pointed at an earlier line,
/// so hover answered about text the cursor was nowhere near. An editor can
/// send such a column, so the request must be clamped like any other
/// out-of-range position.
#[test]
fn a_column_past_the_line_end_is_clamped() {
    let positions = Positions::new(SRC);
    let last = u32::MAX;
    for line in [1u32, 2, 5] {
        let end = positions.offset(pos(line, u32::MAX - 1)).expect("a line");
        // Whatever the column, the offset is on *this* line, at its end.
        let got = positions.position(end);
        assert_eq!(got.line, line, "line {line} with column {last}");
        let clamped = positions.offset(pos(line, last)).expect("a line");
        assert_eq!(clamped, end, "line {line} with column {last}");
    }
}

#[test]
fn formatting_edits_only_the_lines_that_change() {
    let edits = format(&ws()).unwrap();
    let [edit] = edits.as_slice() else {
        panic!("{edits:?}")
    };
    // `q` is the definition whose layout changes and the only one in the
    // range: the five definitions around it are left out of the edit, so
    // formatting does not invalidate their tokens, folds or the cursor.
    assert_eq!(edit.range.start, pos(2, 0));
    assert_eq!(edit.range.end, pos(3, 0));
    assert_eq!(
        edit.new_text,
        "q =\n  users\n  & where adult\n  & agg { s = sum .age }\n"
    );
    // Applying them is what a client does, and it has to reproduce the
    // formatter's own output exactly.
    let formatted = crate::edits::test_support::apply(SRC, &edits);
    assert_eq!(formatted, cagara_fmt::format(SRC).unwrap().text);
    let again = Workspace::open_with(Path::new("/nonexistent/main.cagara"), formatted);
    assert!(format(&again).unwrap().is_empty());
}

/// The code is the diagnostic's identity while the message is its wording:
/// a client may filter or link on it, and rewording a message must not
/// change it.
/// The code a client sees is the diagnostic's **kind**, and every kind
/// maps to a stable slug.
///
/// The set below is exactly the mapping the server published while the code
/// was read off the message text, so a client that filters on these strings
/// keeps working. It is asserted on the kind → code direction, which is the
/// one that matters: the message is wording and may be reworded, and the
/// code must not move when it is.
#[test]
fn every_diagnostic_kind_has_a_stable_code() {
    for (kind, code) in [
        (DiagKind::UnknownColumn, "unknown-column"),
        (DiagKind::UnknownName, "unknown-name"),
        (DiagKind::TypeMismatch, "type-mismatch"),
        (DiagKind::Overload, "overload"),
        (DiagKind::NotACondition, "not-a-condition"),
        (DiagKind::AggregatePlacement, "aggregate-placement"),
        (DiagKind::JoinSide, "join-side"),
        (DiagKind::Syntax, "syntax"),
        (DiagKind::Recursion, "recursion"),
        (DiagKind::Lowering, "lowering"),
        (DiagKind::Limit, "limit"),
        (DiagKind::Other, "error"),
    ] {
        assert_eq!(diagnostic_code(kind), code, "{kind:?}");
        // The slug is the kind's own, so the two cannot drift apart.
        assert_eq!(kind.code(), code, "{kind:?}");
    }
}

/// Each kind is reachable from a real program, and reaches the editor with
/// its own code.
///
/// The mapping above is only half the contract: a kind that no producer ever
/// sets is a code no client will ever see, and the classification being
/// right in the enum but wrong at the construction site is the bug this
/// change exists to prevent. So each case below is a program, the diagnostic
/// the editor publishes for it, and the code it must carry.
#[test]
fn a_real_diagnostic_of_each_kind_reaches_the_editor_with_its_code() {
    // (source, the code the published diagnostic must carry)
    for (src, code) in [
            // A column the row does not have.
            (
                "t : query { id = int } = table \"m\" \"t\"\n\
                 q = t & select { x = .nope }\n",
                "unknown-column",
            ),
            // A name the language does not have.
            ("q = nope\n", "unknown-name"),
            // Two types that do not unify.
            ("q : int = \"s\"\n", "type-mismatch"),
            // An overload set with no fitting candidate: `+` has no candidate
            // that takes a string and an int. (`sum` in a `select` used to be the
            // example here; it is classified as `aggregate-placement` now, which
            // is the more precise answer, so it moved to the case below.)
            ("q = \"a\" + 1\n", "overload"),
            // An aggregate where a row expression is required.
            (
                "t : query { id = int } = table \"m\" \"t\"\n\
                 q = t & select { x = sum .id }\n",
                "aggregate-placement",
            ),
            // An aggregate where a row expression is required. `count` rather than
            // `sum .id`, because `sum` returns a `maybe` and comparing it to `1`
            // reports the nullability mismatch first — also a real answer, but not the
            // one this case is about.
            (
                "t : query { id = int } = table \"m\" \"t\"\n\
                 q = t & where (count > 1)\n",
                "aggregate-placement",
            ),
            // A join-side column outside a join predicate.
            (
                "a : query { id = int } = table \"m\" \"a\"\n\
                 q = a & select { x = .<id }\n",
                "join-side",
            ),
            // A token the grammar does not accept. (`1 &? 2` is a well-formed pipeline
            // over an `int`, so it is a *type* error, not a syntax one — the parser
            // accepts it and the checker is right to refuse it.)
            ("q = @\n", "syntax"),
            // A definition that refers to itself.
            ("q = q\n", "recursion"),
            // A documented limit of the implementation, not a mistake in the
            // program: this nests past the depth the parser recurses. It must reach
            // the editor as `limit` rather than as `syntax`, so a client can tell
            // "fix your query" from "this is deeper than the compiler goes".
            (
                "q = (((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((1))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))\n",
                "limit",
            ),
        ] {
            let ws = Workspace::from_source(src);
            let ds = diagnostics(&ws);
            assert!(
                ds.iter().any(|d| diagnostic_code(d.kind) == code),
                "expected a `{code}` diagnostic for {src:?}, got {:?}",
                ds.iter()
                    .map(|d| (diagnostic_code(d.kind), &d.message))
                    .collect::<Vec<_>>()
            );
        }
}

/// A file the *lowering* refuses is reported in the editor, at the stage.
///
/// The checker accepts this program — every stage is well typed — and `cagara-sql`
/// refuses it, because a `distinct` after an `order` on an expression the
/// projection dropped cannot be written. `cagara --only` reported that and the
/// editor reported nothing, so a file that would not compile looked clean in the
/// one place the author was looking.
#[test]
fn a_lowering_refusal_reaches_the_editor() {
    let src = "t : query { id = int, name = string } = table \"m\" \"t\"\n\
                   q = t & order [asc (.id + 1)] & select {.id} & distinct\n";
    let ws = Workspace::from_source(src);
    let ds = diagnostics(&ws);
    assert_eq!(ds.len(), 1, "{ds:?}");
    let Report {
        range: r,
        message: msg,
        severity,
        kind,
    } = &ds[0];
    assert_eq!(*severity, Severity::Error);
    // A lowering refusal is its own kind: the program is well typed and the
    // target cannot express it, which is not a type error.
    assert_eq!(*kind, DiagKind::Lowering, "{msg}");
    assert!(msg.contains("cannot follow an `order`"), "{msg}");
    // The refusal is on line 1 and points at the stage, not at the file's start.
    assert_eq!(r.start.line, 1, "{r:?}");
    assert!(r.start.character > 0, "not column zero: {r:?}");
}

/// With no dialect configured, a refusal that is about a *target* is not
/// reported.
///
/// This is the negative control for the ANSI fallback. A `groups` frame is refused
/// on MySQL and T-SQL and fine on ANSI; painting it red in a file whose target the
/// server was never told about would be a true statement about somebody else's
/// choice. So with no `cagara.dialect` the editor reports what is true of every
/// target, and [`a_configured_dialect_reaches_the_lowering`] is the positive half:
/// once the target *is* known, the refusal appears.
#[test]
fn a_target_specific_refusal_is_not_reported_without_a_configured_dialect() {
    let src = "f : query { k = int, n = int } = table \"m\" \"f\"\n\
                   q = f & select { s = over { order = [asc .k], \
                   frame = groups (preceding 1) currentRow } (sum .n) }\n";
    let ws = Workspace::from_source(src);
    let ds = diagnostics(&ws);
    assert!(
        !ds.iter()
            .any(|d| d.message.contains("`groups` window frame")),
        "a `groups` frame is fine on ANSI, which is the fallback: {ds:?}"
    );
    // And it *is* refused when a target that lacks the clause is named, so the
    // silence above is about the dialect and not about the check being missing.
    let rels = cagara_hir::root_queries(&ws);
    let (_, r) = rels.iter().find(|(n, _)| n == "q").expect("q");
    let rel = r.as_ref().expect("q type-checks");
    for dialect in [cagara_sql::Dialect::Mysql, cagara_sql::Dialect::Tsql] {
        assert!(
            cagara_sql::compile(
                rel,
                cagara_sql::Options {
                    dialect,
                    ..Default::default()
                }
            )
            .is_err(),
            "{dialect:?} refuses it"
        );
    }
}

/// The configured dialect reaches the lowering, so the editor and the compiler
/// agree about a target-specific refusal.
///
/// This is the point of the setting: a file written for MySQL should show the
/// `groups` squiggle the compiler will report, and the same file written for
/// DuckDB should not. The diagnostic is the observable, so the test asks for it
/// under both targets rather than trusting that the value was threaded.
#[test]
fn a_configured_dialect_reaches_the_lowering() {
    let src = "f : query { k = int, n = int } = table \"m\" \"f\"\n\
                   q = f & select { s = over { order = [asc .k], \
                   frame = groups (preceding 1) currentRow } (sum .n) }\n";
    let ws = Workspace::from_source(src);
    let refused = |d: cagara_sql::Dialect| {
        diagnostics_with(&ws, d)
            .into_iter()
            .any(|r| r.message.contains("`groups` window frame"))
    };
    // MySQL and T-SQL document `{ ROWS | RANGE }`, so the frame is refused and the
    // editor says so.
    assert!(refused(cagara_sql::Dialect::Mysql), "mysql");
    assert!(refused(cagara_sql::Dialect::Tsql), "tsql");
    // DuckDB and PostgreSQL read `GROUPS`, so the same file is clean.
    assert!(!refused(cagara_sql::Dialect::DuckDb), "duckdb");
    assert!(!refused(cagara_sql::Dialect::Postgres), "postgres");
    // And the fallback is ANSI, which has every frame unit: no diagnostic.
    assert!(!refused(cagara_sql::Dialect::Ansi), "ansi");
}

#[test]
fn diagnostics_have_utf16_ranges() {
    let ds = diagnostics(&ws());
    assert_eq!(ds.len(), 1, "{ds:?}");
    let Report {
        range: r,
        message: msg,
        severity,
        ..
    } = &ds[0];
    assert_eq!(*severity, Severity::Error);
    assert!(msg.contains("type mismatch"), "{msg}");
    assert_eq!(r.start.line, 3);
    // The span starts after `"é" <> ` or at the argument; either way the
    // column counts `é` as one UTF-16 unit, not two bytes.
    let line = SRC.lines().nth(3).unwrap();
    let byte = Positions::new(SRC).offset(r.start).unwrap() - SRC.find(line).unwrap();
    assert!(line.is_char_boundary(byte), "{r:?}");
}

/// Hover text with line breaks and indentation collapsed to spaces.
fn one_line(h: String) -> String {
    h.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn hover_shows_types_and_overloads() {
    let ws = ws();
    // `adult` in `where adult` (line 2, column 18).
    let h = hover(&ws, at("where adult", 7)).unwrap();
    assert!(h.contains("adult : expr ?a { age = ?b | ?c } bool"), "{h}");
    // `sum` is an overload set in the prelude.
    let h = one_line(hover(&ws, at("sum .age", 1)).unwrap());
    let (here, general) = h.split_once("defined as").unwrap();
    assert!(
        here.contains("sum : expr col { id = int, name = string, age = int } int -> "),
        "{h}"
    );
    // Every signature of the set is listed: the numeric pair, the nullable
    // pair (which is why `sum` over a `maybe` column needs no `sumMaybe`),
    // and the decimal pair, whose width is stated as the portable 38.
    assert_eq!(general.matches("sum : ").count(), 6, "{h}");
    assert!(general.contains("(decimal 38 ?s)"), "{h}");
    assert!(general.contains("(maybe int)"), "{h}");
    // Operators hover at their symbol, under their definition name.
    let h = hover(&ws, at("x + x", 2)).unwrap();
    assert!(h.contains("_+_ : "), "{h}");
    // A column reference: its value type, open where `adult` is general.
    let h = hover(&ws, at("adult = .age", 9)).unwrap();
    assert!(h.contains(".age : "), "{h}");
    // A lambda parameter shadows the table.
    let h = hover(&ws, at("shadow = users", 10)).unwrap();
    assert!(h.contains("local binding"), "{h}");
}

/// Hover carries the definition's own `---` text, from whichever module the
/// definition lives in: the prelude's documentation is what a reader needs
/// at `where`, and a local definition's is what they wrote themselves.
///
/// The text is the same string `cagara doc` prints, so the editor and the
/// reference cannot drift apart.
#[test]
fn hover_shows_the_definition_documentation() {
    let ws = ws();
    // A prelude definition, documented in prelude.cagara.
    let h = hover(&ws, at("sum .age", 1)).unwrap();
    assert!(h.contains("Sum of a column"), "{h}");
    // The doc comes after the types, so the signature stays the first thing
    // read.
    let types = h.find("sum : ").expect("a signature");
    let doc = h.find("Sum of a column").expect("the doc");
    assert!(types < doc, "{h}");
    // An undocumented definition says nothing extra.
    let h = hover(&ws, at("adult = .age", 9)).unwrap();
    assert!(!h.contains("---\n\n"), "no doc for a column: {h}");
}

/// A column is a field of a record type, so its documentation is the `---`
/// block above the field in the signature that named it — one level below
/// the definition that carries the table.
const COLUMNS: &str = "--- The user table.\n\
                           users : query {\n\
                           \x20   --- The primary key.\n\
                           \x20   id = int,\n\
                           \x20   --- Age in years.\n\
                           \x20   age = int\n\
                           \x20 } = table \"p\" \"users\"\n\
                           \n\
                           --- The order table.\n\
                           orders : query {\n\
                           \x20   --- The amount charged.\n\
                           \x20   amount = float,\n\
                           \x20   --- The user who placed it.\n\
                           \x20   user_id = int\n\
                           \x20 } = table \"p\" \"orders\"\n\
                           \n\
                           filtered = users & where (.age >= 18)\n\
                           renamed = users & select { a = .id } & where (.a > 0)\n\
                           joined = users & innerJoin orders (.<id == .>user_id)\n\
                           totals = orders & agg { s = sum .amount }\n";

fn column_ws() -> Workspace {
    Workspace::open_with(
        Path::new("/nonexistent/columns.cagara"),
        COLUMNS.to_string(),
    )
}

/// The doc a cursor on a column shows, or `""` for "type only".
fn column_hover(ws: &Workspace, needle: &str, within: usize) -> String {
    let h = hover(ws, at_in(COLUMNS, needle, within)).unwrap_or_default();
    h.rsplit_once("```\n\n---\n\n")
        .map_or(String::new(), |(_, doc)| doc.to_string())
}

/// A column's hover follows the row back to the declaration that named it:
/// through `where`, out of a `select` argument, into an `agg`, and to the
/// right-hand side of a join for `.>x`.
#[test]
fn hover_shows_a_columns_documentation_from_its_declaration() {
    let ws = column_ws();
    assert_eq!(column_hover(&ws, "where (.age", 9), "Age in years.");
    // Inside a `select`, the columns are read from the *input* row.
    assert_eq!(
        column_hover(&ws, "select { a = .id }", 13),
        "The primary key."
    );
    // `.>x` is the query the join names, `.<x` the one piped into it.
    assert_eq!(column_hover(&ws, ".>user_id", 4), "The user who placed it.");
    assert_eq!(column_hover(&ws, ".<id ==", 3), "The primary key.");
    assert_eq!(column_hover(&ws, "sum .amount", 5), "The amount charged.");
}

/// Hovering the field where it is declared shows its block: a field has no
/// type of its own to report (the line beside the cursor says it), so the
/// documentation is the whole answer.
#[test]
fn hover_at_a_field_declaration_shows_its_documentation() {
    let ws = column_ws();
    let h = hover(&ws, at_in(COLUMNS, "id = int", 1)).expect("a hover");
    assert_eq!(h, "The primary key.");
    // A field with no block says nothing, rather than an empty tooltip.
    let src = "users : query {\n    --- Key.\n    id = int,\n    name = string\n  } = table \"p\" \"t\"\n\n\
                   q = users\n";
    let ws = Workspace::open_with(
        Path::new("/nonexistent/plain-fields.cagara"),
        src.to_string(),
    );
    assert_eq!(hover(&ws, at_in(src, "name = string", 1)), None);
}

/// An alias is not a declaration. `t = users` says nothing about the
/// columns, so the walk follows its body rather than stopping at a
/// definition with no record to read; and the `&…` shorthands carry the
/// step inline, so their arguments read the piped query's row like any
/// other stage's.
#[test]
fn an_alias_and_a_shorthand_still_reach_the_declaration() {
    let src = "--- T.\nusers : query {\n    --- Age.\n    age = int\n  } = table \"p\" \"t\"\n\n\
                   alias = users\n\
                   via_alias = alias & where (.age > 0)\n\
                   shorthand = users & where (.age > 0)\n\
                   sorted = users & order [asc .age]\n\
                   unioned = union users users & where (.age > 0)\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/alias.cagara"), src.to_string());
    for needle in [
        "via_alias = alias & where (.age > 0)",
        "shorthand = users & where (.age > 0)",
        "sorted = users & order [asc .age]",
        "unioned = union users users & where (.age > 0)",
    ] {
        let h = hover(
            &ws,
            at_in(src, needle, needle.find(".age").unwrap_or(0) + 1),
        )
        .unwrap_or_default();
        assert!(h.contains("Age."), "`{needle}` lost the doc: {h}");
    }
}

/// A column with no declaration behind it shows its type and nothing else:
/// `select { a = .id }` computed `a`, so no block describes it, and saying
/// something would mean guessing which table's `id` it resembles.
#[test]
fn a_computed_column_has_no_documentation() {
    let ws = column_ws();
    assert_eq!(column_hover(&ws, "where (.a >", 9), "");
    // The type is still there, which is what the hover is for.
    let h = hover(&ws, at_in(COLUMNS, "where (.a >", 9)).unwrap();
    assert!(h.contains(".a : expr ?g ?r int"), "{h}");
}

/// A column that `prefix` renamed is no longer the declared one: the doc
/// would be about a name that the record does not have.
#[test]
fn a_renamed_column_has_no_documentation() {
    let src = "--- T.\nusers : query {\n    --- Key.\n    id = int\n  } = table \"p\" \"t\"\n\n\
                   q = users & prefix \"u_\" & where (.u_id > 0)\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/prefixed.cagara"), src.to_string());
    let h = hover(&ws, at_in(src, "where (.u_id", 9)).unwrap();
    assert!(!h.contains("Key."), "{h}");
}

#[test]
fn hover_shows_the_type_at_the_use() {
    let src = "users : query { id = int, name = string } = table \"p\" \"users\"\n\
                   q = users & select { n = .name }\n\
                   twice = x => x + x\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    // `select` at its use: instantiated, then the general scheme.
    let h = one_line(hover(&ws, at_in(src, "& select", 3)).unwrap());
    let (here, general) = h.split_once("defined as").unwrap();
    assert!(
            here.contains(
                "select : row { n = expr win { id = int, name = string } string } -> query { id = int, name = string } -> query { n = string }"
            ),
            "{h}"
        );
    assert!(
        general.contains("select : row (mapValue (expr win ?r) ?s) -> query ?r -> query ?s"),
        "{h}"
    );
    // A monomorphic use shows its type once.
    let h = hover(&ws, at_in(src, "q = users", 4)).unwrap();
    assert!(
        !h.contains("defined as") && h.contains("users : query { id = int, name = string }"),
        "{h}"
    );
    // A lambda parameter shows its inferred type.
    let h = hover(&ws, at_in(src, "=> x", 3)).unwrap();
    assert!(
        h.contains("x : expr ") && h.contains("local binding"),
        "{h}"
    );
}

#[test]
fn hover_shows_columns_and_literals() {
    let src = "users : query { id = int, name = string, score = float } = table \"p\" \"users\"\n\
                   q = users & where (.score >= 18 && .name == \"a\") & select { s = .score, k = 1 }\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    let at =
        |needle: &str, within: usize| hover(&ws, at_in(src, needle, within)).unwrap_or_default();
    // `.score` as the expression type it has: a column is row-phase, so it
    // is `expr ?g ?r float`, not the bare value type.
    let h = at("where (.score", 8);
    assert!(h.contains(".score : expr ?g ?r float"), "{h}");
    // `18` lifted to the column's type.
    let h = at(">= 18", 3);
    assert!(h.contains("18 : float"), "{h}");
    let h = at("&& .name", 3);
    assert!(h.contains(".name : expr ?g ?r string"), "{h}");
    let h = at("== \"a\"", 3);
    assert!(h.contains("\"a\" : string"), "{h}");
    // A literal in a record keeps its own type.
    let h = at("k = 1", 4);
    assert!(h.contains("1 : int"), "{h}");
}

/// A column hovers as the expression type it has, not as its value type.
///
/// A column is not a bare value: it is row-phase, which is what every
/// `expr ?g ?r a` parameter accepts, and writing `string` for it hides both the
/// phase and the row — a reader copying the hover into a helper's signature
/// wrote `string -> string`, which the checker then refused. `r` is the row
/// variable a signature would name, so the hover is the shape the reader has
/// to write; the concrete row is deliberately elided, because printing it
/// repeats the whole table for every column and puts the column first,
/// which is not the row's order.
///
/// A literal is *not* wrapped: it may be a label rather than an expression
/// (`limit 2`, `prefix "u_"`), where `expr ?g ?r …` would be wrong.
#[test]
fn a_column_hovers_as_an_expression_over_the_row() {
    let src =
        "users : query { id = int, name = string, score = maybe float } = table \"p\" \"users\"\n\
                   o : query { user_id = int } = table \"p\" \"o\"\n\
                   q = users & select { n = upper .name, v = coalesce 0.0 .score } & limit 2\n\
                   j = users & innerJoin o (.<id + 1 == .>user_id + 1)\n\
                   p = users & prefix \"u_\"\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    // The signature inside the popup, with its fences and the line breaks
    // the width-driven layout adds taken out.
    let at = |needle: &str, within: usize| {
        one_line(hover(&ws, at_in(src, needle, within)).unwrap_or_default())
            .replace("```cagara", "")
            .replace("```", "")
            .trim()
            .to_string()
    };

    assert_eq!(at("upper .name", 8), ".name : expr ?g ?r string");
    // A compound value type is parenthesised, as the printer spells it, so
    // the hover parses as the type it means.
    assert_eq!(
        at("coalesce 0.0 .score", 15),
        ".score : expr ?g ?r (maybe float)"
    );
    // A side-qualified column is an expression over the joined row.
    assert_eq!(at(".<id + 1", 2), ".<id : expr ?g (join ?r ?s) int");
    // A literal stays the type it was lifted to, and so does a label: the
    // `2` here is `limit`'s count, not an expression over the row.
    assert_eq!(at("limit 2", 6), "2 : int");
    // The `"u_"` affix has no hover to give: it is a label, not a value.
    assert!(hover(&ws, at_in(src, "prefix \"u_\"", 8)).is_none());
}

/// A literal body is shown at the type its definition's signature gives it,
/// not at the default kind it was inferred with.
///
/// `infer` records `"2025-12-31"` as `string`; the signature is what lifts
/// it to `date`. A definition body reaches its type by `coerce` rather than
/// through `check`, so the lift went unrecorded and the definition said
/// `date` while its own body said `string`. The same literal against a
/// `date` column already read back as `date`, which is what made the
/// disagreement visible.
#[test]
fn hover_shows_a_literal_at_its_signature_type() {
    let src = "d : date = \"2025-12-31\"\nf : float = 18\nq = 1\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    let at =
        |needle: &str, within: usize| hover(&ws, at_in(src, needle, within)).unwrap_or_default();
    let h = at("\"2025-12-31\"", 3);
    assert!(h.contains("\"2025-12-31\" : date"), "{h}");
    let h = at("= 18", 2);
    assert!(h.contains("18 : float"), "{h}");
}

/// A `case` arm is walked like any other expression, so hover and
/// navigation work inside both halves of an arm — the condition and the
/// value it selects.
#[test]
fn case_arms_are_reachable_by_hover_and_definition() {
    let src = "users : query { id = int, score = float } = table \"p\" \"users\"\n\
                   adult = .score >= 18\n\
                   q = users & select { b = case { adult => .score; true => 0.0 } }\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    // The condition is a name use, resolved to its definition.
    let h = hover(&ws, at_in(src, "adult =>", 2)).unwrap_or_default();
    assert!(h.contains("adult"), "{h}");
    let d = definition(&ws, at_in(src, "adult =>", 2));
    assert_eq!(d.len(), 1, "{d:?}");
    // The value half is an expression over the row, so its column hovers.
    let h = hover(&ws, at_in(src, "=> .score", 4)).unwrap_or_default();
    assert!(h.contains(".score : expr ?g ?r float"), "{h}");
    // Both halves are recorded as references to what they name.
    let rs = references(&ws, at_in(src, "adult =>", 2), false);
    assert!(!rs.is_empty(), "the condition is a use of `adult`");
}

/// A `let` binding is a local name for hover, go-to-definition,
/// references, and completion. The AST desugars it to a lambda whose span
/// starts at the binding name and ends at the `let`, which is the scope the
/// walk needs.
#[test]
fn let_bindings_hover_and_navigate() {
    let src = "users : query { id = int, age = int } = table \"p\" \"users\"\n\
                   q = users & select { x = let age2 = .age in age2 + 1 }\n";
    let mut ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    let use_pos = at_in(src, "age2 + 1", 0);
    let h = hover(&ws, use_pos).unwrap_or_default();
    assert!(h.contains("age2") && h.contains("local binding"), "{h}");
    assert!(h.contains("int"), "{h}");
    let d = definition(&ws, use_pos);
    assert_eq!(d.len(), 1, "{d:?}");
    let decl = src.find("let age2").expect("binding text") + 4;
    assert_eq!(d[0].1.start, Positions::new(src).position(decl));
    let rs = references(&ws, use_pos, true);
    assert_eq!(rs.len(), 2, "binding and use: {rs:?}");
    // Completion inside the body sees the binding.
    let p = Positions::new(src).position(src.find("in age2").expect("body text") + 3);
    let labels: Vec<String> = completion(&mut ws, p)
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(labels.iter().any(|l| l == "age2"), "{labels:?}");
}

#[test]
fn hover_breaks_long_types() {
    let src = "users : query { id = int, name = string, email = string, created = timestamp, score = float } = table \"p\" \"users\"\n\
                   q = users & where (.score >= 1)\n";
    let ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    let h = hover(&ws, at_in(src, "q = users", 4)).unwrap();
    assert!(h.lines().all(|l| l.chars().count() <= HOVER_WIDTH), "{h}");
    assert!(h.contains("users : query {\n  id = int,\n"), "{h}");
    // `where` at its use: one arrow per line.
    let h = hover(&ws, at_in(src, "& where", 3)).unwrap();
    assert!(h.contains("\n  -> query {"), "{h}");
}

#[test]
fn definition_points_at_the_name() {
    let ws = ws();
    let d = definition(&ws, at("where adult", 7));
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].1, range(1, 0, 5));
    // Prelude definitions have no file.
    assert!(definition(&ws, at("sum .age", 1)).is_empty());
    // A parameter use jumps to the parameter.
    let d = definition(&ws, at("shadow = users", 10));
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].1, range(5, 9, 14));
}

/// An annotated parameter is a name like any other: `(x : ty)` puts the
/// name after a `(` and a `:`, which used to be the one place a parameter
/// could not be found.
#[test]
fn an_annotated_parameter_is_a_name_in_scope() {
    let src = "users : query { id = int, name = string } = table \"p\" \"users\"\n\
                   twice = (x : expr ?g ?r int) => x + x\n\
                   q = users & select { n = twice .id }\n";
    let mut ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    // A use jumps to the name inside the parentheses, not to the `(`.
    let d = definition(&ws, at_in(src, "x + x", 0));
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].1, range(1, 9, 10));
    // Both uses and the declaration are one name.
    assert_eq!(
        highlights(&ws, at_in(src, "x + x", 0))
            .iter()
            .map(|(r, _)| *r)
            .collect::<Vec<_>>(),
        // The annotation is `expr ?g ?r int`, three characters longer than the
        // two-argument `expr ?r int`, so the two uses after it sit further on.
        vec![range(1, 9, 10), range(1, 32, 33), range(1, 36, 37)]
    );
    // Hovering a use shows the type the annotation gave it.
    let h = one_line(hover(&ws, at_in(src, "x + x", 0)).unwrap());
    assert!(h.contains("x : ") && h.contains("int"), "{h}");
    // Hovering the declaration itself names what it is.
    let h = one_line(hover(&ws, at_in(src, "x : expr", 0)).unwrap());
    assert!(h.contains("local binding"), "{h}");
    // The parameter is offered while completing the body.
    let labels = completion(&mut ws, at_in(src, "x + x", 0))
        .into_iter()
        .map(|i| i.label)
        .collect::<Vec<_>>();
    assert!(labels.iter().any(|l| l == "x"), "{labels:?}");
}

/// A lambda parameter is not matched across files.
///
/// `workspace_symbols` covers every reachable file, and leaves the prelude out.
///
/// `symbols` answers for one document — that is what an outline is. A workspace
/// search that returned only the root's definitions would show a short list
/// without saying so, which is the failure `references` had.
#[test]
fn workspace_symbols_cover_every_open_file() {
    let dir = std::env::temp_dir().join(format!("cagara-lsp-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("lib.cagara"), "helper = 1\nother = 2\n").unwrap();
    let main = dir.join("main.cagara");
    let src = "import \"lib.cagara\" as lib\nq = lib.helper\n";
    let ws = Workspace::open_with(&main, src.to_string());
    let found = workspace_symbols(&ws);
    let names: Vec<&str> = found.iter().map(|(_, _, n, _)| n.as_str()).collect();
    // The root's own definition and both of the library's.
    assert!(names.contains(&"q"), "{names:?}");
    assert!(names.contains(&"helper"), "the imported file: {names:?}");
    assert!(names.contains(&"other"), "the imported file: {names:?}");
    // The prelude is a file the user does not have, so it is not a jump target.
    assert!(
        !names.contains(&"sum"),
        "the prelude is not searchable: {names:?}"
    );
    // Every result names a real path, and the imported ones name the library.
    let paths: Vec<String> = found
        .iter()
        .map(|(p, _, _, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(paths.contains(&"lib.cagara".to_string()), "{paths:?}");
    // Sorted by name, so two runs answer the same way.
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "stable order: {names:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A rename of an imported definition reaches into the file that defines it.
///
/// This is the case a single-file rename gets wrong without anyone noticing: the
/// edit set looks complete — it renames the use — and the definition in the other
/// file still has the old name, so the program stops resolving. The edit set has
/// to carry both files.
#[test]
fn rename_reaches_across_an_import() {
    let dir = std::env::temp_dir().join(format!("cagara-lsp-rename-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("lib.cagara"), "helper = 1\n").unwrap();
    let main = dir.join("main.cagara");
    let src = "import \"lib.cagara\" as lib\nq = lib.helper\n";
    let ws = Workspace::open_with(&main, src.to_string());
    let Rename::Edits(files) = rename(&ws, at_in(src, "lib.helper", 4), "aid") else {
        panic!("renaming an imported definition is allowed");
    };
    let mut names: Vec<String> = files
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["lib.cagara".to_string(), "main.cagara".to_string()],
        "both files are edited: {files:?}"
    );
    // One edit in each: the definition in `lib`, the use in `main`.
    for (path, edits) in &files {
        assert_eq!(edits.len(), 1, "{}: {edits:?}", path.display());
        assert_eq!(edits[0].new_text, "aid");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A rename asked for in the *defining* file reaches the open files that import
/// it.
///
/// A library does not import its users, so searching only what the cursor's file
/// reaches listed the declaration and missed every use: the edit set looked
/// complete and left the project calling the old name. The server passes every
/// open document as a root; this is that set, built the way `didOpen` builds it.
#[test]
fn rename_from_the_defining_file_reaches_its_importers() {
    let dir = std::env::temp_dir().join(format!("cagara-lsp-rename-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lib_path = dir.join("lib.cagara");
    std::fs::write(
        &lib_path,
        "helper = 1
other = 2
",
    )
    .unwrap();
    // The library is opened first, so its own root is the selected one.
    let mut ws = Workspace::open(&lib_path);
    let main_path = dir.join("main.cagara");
    let main_src = "import \"lib.cagara\" as lib\nq = lib.helper\n";
    assert!(ws.add_buffer(&main_path, main_src.to_string()));
    let main = ws.module_for_path(&main_path).expect("the opened importer");
    let roots = vec![ws.root, main];

    // The declaration is at line 0, column 0, in the library's own text.
    let pos = Position::new(0, 0);
    let refs = references_across(&ws, &roots, pos, true);
    let files: Vec<String> = refs
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        files.contains(&"lib.cagara".to_string()) && files.contains(&"main.cagara".to_string()),
        "both the definition and its use: {files:?}"
    );
    // Without the importer as a root the search cannot see the use; that is the
    // bug the extra roots exist for.
    let local_only = references(&ws, pos, true);
    assert!(
        local_only.iter().all(|(p, _)| p.ends_with("lib.cagara")),
        "the old single-root search is the short list: {local_only:?}"
    );

    let Rename::Edits(edits) = rename_across(&ws, &roots, pos, "aid") else {
        panic!("renaming a library definition is allowed");
    };
    let mut names: Vec<String> = edits
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["lib.cagara".to_string(), "main.cagara".to_string()],
        "both files are edited: {edits:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `Target::Local` is the byte offset where the parameter is bound, and an
/// offset is only meaningful inside one text. Two files can bind a parameter at
/// the same byte — this test builds them so they do — and without a guard the
/// one would be reported as a reference to the other. The guard is that a local
/// is looked for in the cursor's file only, which is also the only place it can
/// appear.
#[test]
fn a_lambda_parameter_is_not_matched_across_files() {
    let dir = std::env::temp_dir().join(format!("cagara-lsp-locals-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let src = "import \"lib.cagara\" as lib\nq = lib.f\nr = x => x\n";
    // The lambda's `x` binds at byte 41 in the root. `lib.cagara` is padded so
    // its own lambda binds at byte 41 too — the collision is the point.
    let at = src.find("r = x").expect("the lambda") + 4;
    // `f = x => x` puts its `x` four bytes into the line, so the padding before
    // it is `at - 4` bytes of harmless definitions.
    let pad = "p = 0\n".repeat((at - 4) / 6);
    let lib = format!("{pad}{}f = x => x\n", "\n".repeat((at - 4) % 6));
    assert_eq!(
        lib.find('x'),
        Some(at),
        "the two offsets must collide: {lib:?}"
    );
    std::fs::write(dir.join("lib.cagara"), &lib).unwrap();
    let main = dir.join("main.cagara");
    let ws = Workspace::open_with(&main, src.to_string());
    let rs = references(&ws, at_in(src, "r = x", 4), true);
    let files: Vec<String> = rs
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        files.iter().all(|f| f == "main.cagara"),
        "a local belongs to one file: {files:?}"
    );
    assert_eq!(rs.len(), 2, "the parameter and its use: {rs:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A rename rewrites the definition and every use, and nothing else.
///
/// The trap is the same one `references` has: `users` is both a definition and a
/// lambda parameter in `shadow`, and renaming the definition must leave the
/// parameter alone — they are different names that happen to be spelled the same.
#[test]
fn rename_rewrites_the_definition_and_its_uses() {
    let ws = ws();
    let Rename::Edits(files) = rename(&ws, at("q = users", 4), "people") else {
        panic!("renaming a definition is allowed");
    };
    assert_eq!(files.len(), 1, "one file, one entry: {files:?}");
    let (_, edits) = &files[0];
    // `users` on lines 0, 2 and 5 is the definition and its two uses; the
    // parameter in `shadow` (line 5, column 9) is a different name.
    assert_eq!(
        edits.iter().map(|e| e.range).collect::<Vec<_>>(),
        vec![range(0, 0, 5), range(2, 4, 9), range(3, 6, 11)],
        "{edits:?}"
    );
    assert!(edits.iter().all(|e| e.new_text == "people"), "{edits:?}");
}

/// A lambda parameter is renamed within its scope, not across the file.
#[test]
fn rename_handles_a_lambda_parameter() {
    let ws = ws();
    let Rename::Edits(files) = rename(&ws, at("=> x", 3), "n") else {
        panic!("renaming a parameter is allowed");
    };
    let (_, edits) = &files[0];
    assert_eq!(
        edits.iter().map(|e| e.range).collect::<Vec<_>>(),
        vec![range(4, 8, 9), range(4, 13, 14), range(4, 17, 18)],
        "the parameter and both uses: {edits:?}"
    );
}

/// The refusals say *why*, and each reason is a different one.
///
/// A rename that silently did nothing is the failure mode this is guarding: an
/// editor shows "no changes" and the user believes the rename happened. So the
/// three ways the gesture can be wrong — the prelude's name, a column, and a name
/// already in use — are three messages, not three empty edit sets.
#[test]
fn a_rename_that_would_be_wrong_is_refused_with_a_reason() {
    let ws = ws();
    // The prelude defines `sum`; the user cannot rename the language's names.
    match rename(&ws, at("sum .age", 1), "total") {
        Rename::Refused(why) => assert!(why.contains("prelude"), "{why}"),
        other => panic!("a prelude name is refused: {other:?}"),
    }
    // `.age` is a column, not a name with a binding.
    match rename(&ws, at(".age >= 18", 1), "years") {
        Rename::Refused(why) => assert!(why.contains("no name here"), "{why}"),
        other => panic!("a column is refused: {other:?}"),
    }
    // `adult` cannot become `users`: that name is taken in this file.
    match rename(&ws, at("where adult", 7), "users") {
        Rename::Refused(why) => assert!(why.contains("already names"), "{why}"),
        other => panic!("a collision is refused: {other:?}"),
    }
    // And the new name has to be a name.
    match rename(&ws, at("where adult", 7), "two words") {
        Rename::Refused(why) => assert!(why.contains("is not a name"), "{why}"),
        other => panic!("a non-name is refused: {other:?}"),
    }
    // Renaming to what it already says is not an error, and not an edit either.
    assert_eq!(
        rename(&ws, at("where adult", 7), "adult"),
        Rename::Edits(Vec::new())
    );
}

/// `signature_help` reports the call the cursor is *in*, and which argument.
///
/// The trap is nesting: `q = users & select { v = toDecimal 10 2 1.5 }` has `_&_`
/// as an application whose second argument span contains everything after it, so
/// taking the outermost match reports `_&_`'s signature for a cursor sitting inside
/// `toDecimal`. The innermost call is what the reader is typing.
#[test]
fn signature_help_finds_the_innermost_call() {
    let src = "t : query { id = int } = table \"m\" \"t\"\n\
                   q = t & select { v = toDecimal 10 2 1.5 }\n";
    let ws = Workspace::from_source(src);
    // The three argument positions of `toDecimal`, and the call itself.
    let base = src.find("toDecimal").expect("toDecimal");
    let at_byte = |off: usize| {
        let before = &src[..off];
        let line = before.matches('\n').count() as u32;
        let character = before.rsplit('\n').next().unwrap().chars().count() as u32;
        Position { line, character }
    };
    for (want, off) in [(0usize, base + 11), (1, base + 14), (2, base + 16)] {
        let (sigs, active) =
            signature_help(&ws, at_byte(off)).unwrap_or_else(|| panic!("no help at {off}"));
        assert!(
            sigs[0].starts_with("toDecimal"),
            "the innermost call, not `&`: {sigs:?}"
        );
        assert_eq!(active, want, "argument {want} at offset {off}");
    }
    // Outside any call's arguments, there is nothing to say.
    assert!(signature_help(&ws, at_byte(0)).is_none());
}

/// `prepareRename` answers with the range the editor should select.
#[test]
fn prepare_rename_gives_the_range_or_refuses() {
    let ws = ws();
    assert_eq!(
        prepare_rename(&ws, at("where adult", 7)),
        Ok(range(2, 18, 23)),
        "the `adult` token"
    );
    assert!(prepare_rename(&ws, at(".age >= 18", 1)).is_err());
    assert!(prepare_rename(&ws, at("sum .age", 1)).is_err());
}

/// Folding: the multi-line definitions, the `---` blocks, and nothing else.
///
/// A one-line definition gets no range, because an editor given a range whose
/// start and end are the same line folds a line into itself. In `SRC` that is
/// `adult`, `q`, `bad`, `twice` and `shadow` — every definition is one line — so
/// the only ranges are the doc blocks of the source below.
/// Semantic tokens classify names by what they *are*, not by how they look.
///
/// `users` appears three times in `SRC` and means the same thing each time, so it
/// is coloured the same. `x` in `twice` is a parameter, `age` in `.age` is a column
/// (a `property`), and the point of the whole feature is that last one: nothing
/// lexical can tell a column from a definition.
#[test]
fn semantic_tokens_classify_names() {
    let ws = ws();
    let tokens = semantic_tokens(&ws);
    let kind_at = |line: u32, start: u32| {
        tokens
            .iter()
            .find(|t| t.line == line && t.start == start)
            .map(|t| t.kind)
            .unwrap_or_else(|| panic!("no token at {line}:{start}: {tokens:?}"))
    };
    // `users` on line 0 is a definition whose type is a query, so a variable;
    // `adult` on line 1 is a predicate, also a variable.
    assert_eq!(kind_at(0, 0), TY_VARIABLE, "`users`: {tokens:?}");
    assert_eq!(kind_at(1, 0), TY_VARIABLE, "`adult`: {tokens:?}");
    // `x` in `twice` is a lambda parameter.
    assert_eq!(kind_at(4, 8), TY_PARAMETER, "`x`: {tokens:?}");
    // `sum` is a prelude function, applied to an argument.
    assert_eq!(kind_at(2, 36), TY_FUNCTION, "`sum`: {tokens:?}");
}

/// Delta encoding is relative to the previous token on the same line only.
///
/// This is the classic semantic-token bug: use an absolute start everywhere and the
/// first line looks right while every later line is progressively further off. The
/// assertion is on the encoded numbers, because that is what the editor reads.
#[test]
fn semantic_token_deltas_reset_on_a_new_line() {
    let tokens = vec![
        Token {
            line: 0,
            start: 2,
            len: 1,
            kind: 0,
        },
        Token {
            line: 0,
            start: 9,
            len: 3,
            kind: 1,
        },
        Token {
            line: 2,
            start: 4,
            len: 2,
            kind: 2,
        },
    ];
    assert_eq!(
        encode_tokens(&tokens),
        vec![[0, 2, 1, 0, 0], [0, 7, 3, 1, 0], [2, 4, 2, 2, 0]],
        "the third token's start is absolute because the line changed"
    );
}

#[test]
fn folding_covers_definitions_and_doc_blocks() {
    let src = "--- A file about users.\n\
                   --- It spans two lines.\n\
                   users : query { id = int, name = string } = table \"p\" \"users\"\n\
                   q = users & select {\n\
                   \x20 id = .id,\n\
                   \x20 name = .name,\n\
                   }\n\
                   r = users\n";
    let ws = Workspace::from_source(src);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let fs = folding_ranges(&ws);
    // The doc block on lines 0..1, as a comment range.
    assert!(
        fs.iter().any(|f| f.start_line == 0
            && f.end_line == 1
            && f.kind == Some(FoldingRangeKind::Comment)),
        "the `---` block: {fs:?}"
    );
    // `q` spans lines 3..6. Its range starts at the name, so `q` stays visible.
    let q = fs
        .iter()
        .find(|f| f.start_line == 3)
        .unwrap_or_else(|| panic!("no fold for `q`: {fs:?}"));
    assert_eq!(q.end_line, 6, "{q:?}");
    assert_eq!(q.kind, None, "a definition is not a comment: {q:?}");
    // `users` and `r` are one line each, so they get no range.
    assert!(
        !fs.iter().any(|f| f.start_line == 2 || f.start_line == 7),
        "one-line definitions are not foldable: {fs:?}"
    );
}

/// A `catalog` block folds as one unit, even though it lowers to many definitions.
///
/// This is the case the AST cannot answer: `catalog "s" { a = {…} b = {…} }` becomes
/// one table definition per entry, so the block no longer exists after lowering. The
/// parse tree still has it.
#[test]
fn folding_covers_a_catalog_block() {
    let src = "catalog \"s\" {\n\
                   \x20 users = { id = int },\n\
                   \x20 orders = { id = int },\n\
                   }\n";
    let ws = Workspace::from_source(src);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let fs = folding_ranges(&ws);
    assert!(
        fs.iter().any(|f| f.start_line == 0 && f.end_line == 3),
        "the whole catalog block: {fs:?}"
    );
}

#[test]
fn references_respect_shadowing() {
    let ws = ws();
    // `users` from its use in `q`: the definition and two uses, not the
    // lambda parameter in `shadow`.
    let ranges = |rs: Vec<(PathBuf, Range)>| rs.into_iter().map(|(_, r)| r).collect::<Vec<_>>();
    let rs = references(&ws, at("q = users", 4), true);
    assert_eq!(
        ranges(rs),
        vec![range(0, 0, 5), range(2, 4, 9), range(3, 6, 11)]
    );
    let rs = references(&ws, at("q = users", 4), false);
    assert_eq!(ranges(rs), vec![range(2, 4, 9), range(3, 6, 11)]);
    // `x` in `twice`: the parameter and both uses.
    let hs = highlights(&ws, at("=> x", 3));
    let kinds: Vec<_> = hs.iter().map(|(_, k)| *k).collect();
    assert_eq!(
        hs.iter().map(|(r, _)| *r).collect::<Vec<_>>(),
        vec![range(4, 8, 9), range(4, 13, 14), range(4, 17, 18)]
    );
    assert_eq!(
        kinds,
        vec![
            DocumentHighlightKind::WRITE,
            DocumentHighlightKind::READ,
            DocumentHighlightKind::READ
        ]
    );
}

#[test]
fn symbols_list_definitions() {
    let ss = symbols(&ws());
    let names: Vec<&str> = ss.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["users", "adult", "q", "bad", "twice", "shadow"]);
    assert_eq!(ss[1].selection_range, range(1, 0, 5));
    assert_eq!(ss[1].range, range(1, 0, 18));
    assert_eq!(ss[1].kind, SymbolKind::VARIABLE);
    assert_eq!(ss[4].kind, SymbolKind::FUNCTION);
    assert!(ss[4].detail.as_deref().is_some_and(|d| d.contains("->")));
}

fn fields(src: &str, p: Position) -> Vec<String> {
    let mut ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    let items = completion(&mut ws, p);
    assert!(
        items
            .iter()
            .all(|i| i.kind == Some(CompletionItemKind::FIELD)),
        "{items:?}"
    );
    // The probe leaves no trace.
    assert_eq!(ws.modules[ws.root].text, src);
    items.into_iter().map(|i| i.label).collect()
}

#[test]
fn column_completion_uses_the_row() {
    let src = "users : query { id = int, name = string, age = int } = table \"p\" \"users\"\n\
                   orders : query { oid = int, user_id = int } = table \"p\" \"orders\"\n\
                   a = users & where (.ag >= 18)\n\
                   b = users & innerJoin orders (.<id == .>u)\n\
                   c = .age >= 18 && .\n";
    // A partial name inside a stage: the table's columns, in order.
    assert_eq!(fields(src, pos(2, 22)), ["id", "name", "age"]);
    // Join sides: `.<` reads the left input, `.>` the right one.
    assert_eq!(fields(src, pos(3, 33)), ["id", "name", "age"]);
    assert_eq!(fields(src, pos(3, 41)), ["oid", "user_id"]);
    // An open predicate knows the columns used next to it.
    assert_eq!(fields(src, pos(4, 22)), ["age"]);
}

#[test]
fn column_completion_while_typing() {
    // The line does not parse yet: the probe still sees the table.
    let src = "users : query { id = int, age = int } = table \"p\" \"users\"\n\
                   c = users & select { n = .\n";
    assert_eq!(fields(src, pos(1, 26)), ["id", "age"]);
    let mut ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    let before = diagnostics(&ws);
    completion(&mut ws, pos(1, 26));
    assert_eq!(diagnostics(&ws), before);
}

/// A `case` arm takes the same expressions as anywhere else, so completion
/// works on both halves of an arm.
///
/// The two halves can report the row's columns in different *orders*: the
/// row ?a `case` sees is built in the order its arms first mention columns
/// (`.age` in the condition, then `.id` in the value), where the table's
/// own order is `id, age`. Both list the same columns, so the ordering is
/// pinned here rather than left implicit.
#[test]
fn column_completion_inside_a_case_arm() {
    let src = "users : query { id = int, age = int } = table \"p\" \"users\"\n\
                   a = users & select { b = case { .age >= 18 => .id; true => .id } }\n";
    let at = |needle: &str, within: usize| at_in(src, needle, within);
    // The condition half completes from the input row, in table order.
    assert_eq!(fields(src, at(".age >= 18", 3)), ["id", "age"]);
    // The value half completes from the same row, in the order the arms
    // first named its columns.
    assert_eq!(fields(src, at("18 => .id", 8)), ["id", "age"]);
}

#[test]
fn completion_lists_scope_and_parameters() {
    let mut ws = ws();
    let mut labels = |p| {
        completion(&mut ws, p)
            .into_iter()
            .map(|i| i.label)
            .collect::<Vec<_>>()
    };
    // Inside `twice`'s body: its parameter, top-level names, the prelude.
    let ls = labels(pos(4, 13));
    for n in ["x", "adult", "users", "sum", "where"] {
        assert!(ls.iter().any(|l| l == n), "{n} missing: {ls:?}");
    }
    assert!(!ls.iter().any(|l| l.starts_with('_')), "{ls:?}");
    // Outside the lambda, `x` is not in scope.
    assert!(!labels(pos(2, 4)).iter().any(|l| l == "x"));
    // After a column dot, names are not offered: `adult` alone says
    // nothing about its row but the column being replaced.
    assert!(labels(pos(1, 9)).is_empty());
}

#[test]
fn projection_of_a_value_offers_nothing() {
    let src = "r = { a = 1 }\ns = r.\nt = (r).\n";
    let mut ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.to_string());
    assert!(completion(&mut ws, pos(1, 6)).is_empty());
    assert!(completion(&mut ws, pos(2, 8)).is_empty());
}

#[test]
fn alias_members_resolve_and_complete() {
    let dir = std::env::temp_dir().join(format!("cagara-lsp-alias-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("lib.cagara"), "helper = .age >= 21\n").unwrap();
    let main = dir.join("main.cagara");
    let src = "import \"lib.cagara\" as lib\nq = lib.helper\nr = lib.\n";
    let mut ws = Workspace::open_with(&main, src.to_string());
    let h = hover(&ws, pos(1, 10)).unwrap();
    assert!(h.contains("helper : "), "{h}");
    let d = definition(&ws, pos(1, 10));
    assert_eq!(d.len(), 1);
    assert!(d[0].0.ends_with("lib.cagara"), "{d:?}");
    assert_eq!(d[0].1, range(0, 0, 6));
    let ls: Vec<String> = completion(&mut ws, pos(2, 8))
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert_eq!(ls, ["helper"]);
    let ss = symbols(&ws);
    assert_eq!(ss[0].kind, SymbolKind::MODULE);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Columns reach completion through a key stage whatever the pipeline
/// does in between.
///
/// A `prefix` renames the row it is handed, and the rename travels as a
/// `keyMap` term. A stage between the source and the rename that also
/// constrains the row — `order`'s sort key, `where`'s predicate — used to
/// leave the row unrenamed by the time the record was checked, so the
/// columns offered were the *pre-rename* ones and the renamed columns the
/// user had just written were missing.
#[test]
fn column_completion_through_a_key_stage() {
    let tail = "  & prefix \"lit_\"\n\
                    & select {id = .lit_id, id44 = .lit_label ++ .lit_label ++ .}\n";
    let head = "users : query { id = int, name = string, age = int, active = bool } = \
                    table \"public\" \"users\"\n\
                    adults = users\n\
                    & where (.age >= 18 && .active)\n\
                    & select { id = .id, label = upper .name, next_age = .age + 1, id2 = .id }\n";
    // The pipeline with, and without, the ordering and paging stages: the
    // renamed columns must be offered either way.
    for stages in ["", "  & order [asc .label]\n  & limit 10\n"] {
        let src = format!("{head}{stages}{tail}");
        let mut ws = Workspace::open_with(Path::new("/nonexistent/main.cagara"), src.clone());
        let line = src.lines().count() as u32 - 1;
        let col = src.lines().nth(line as usize).unwrap().chars().count() as u32 - 1;
        let labels: Vec<String> = completion(&mut ws, pos(line, col))
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert_eq!(
            labels,
            ["lit_id", "lit_label", "lit_next_age", "lit_id2"],
            "stages {stages:?}"
        );
    }
}

#[test]
fn positions_round_trip() {
    let t = "ab\né x\n";
    let p = Positions::new(t);
    for off in [0, 1, 3, 5, 6] {
        assert_eq!(p.offset(p.position(off)), Some(off));
    }
    assert_eq!(p.position(6), pos(1, 2));
    // A byte offset inside a multi-byte character floors to its start
    // rather than panicking or landing on the next character.
    assert_eq!(p.position(4), p.position(3));
    assert_eq!(p.offset(p.position(4)), Some(3));
    // Past the end clamps to the end of the text.
    assert_eq!(p.offset(p.position(100)), Some(t.len()));
}

/// The probe is spliced into whichever definition holds the cursor, but
/// checking a module runs every definition. The recorded row must belong
/// to the definition under the cursor, not to whichever definition
/// happened to be checked last.
#[test]
fn the_probe_belongs_to_the_definition_being_completed() {
    // The cursor sits after `n = .` inside `c`, and `helper` follows it.
    let afterwards = "users : query { id = int, age = int } = table \"p\" \"users\"\n\
                          c = users & select { n = .\n\
                          helper = u => u & where (.age > 0)\n";
    assert_eq!(fields(afterwards, pos(1, 26)), ["id", "age"]);

    // The same file with the definitions swapped: `c` is still the
    // definition under the cursor, and still the one that knows the row.
    let before = "users : query { id = int, age = int } = table \"p\" \"users\"\n\
                      helper = u => u & where (.age > 0)\n\
                      c = users & select { n = .\n";
    assert_eq!(fields(before, pos(2, 26)), ["id", "age"]);
}

#[cfg(test)]
mod severity_tests {
    use super::diagnostics_with;
    use cagara_hir::workspace::Workspace;

    /// A shared join column publishes nothing at all.
    ///
    /// It used to be the one *warning* the language had. The right column is
    /// renamed to `right_<name>` instead of being dropped, so there is nothing to
    /// report — which is the stronger claim, and the one worth pinning: a
    /// well-formed join produces no diagnostic, so an editor shows no squiggle on
    /// it.
    #[test]
    fn a_shared_join_column_publishes_nothing() {
        let src = "users : query { id = int, name = string } = table \"s\" \"u\"\n\
                   orders : query { id = int, user_id = int } = table \"s\" \"o\"\n\
                   q = users & innerJoin orders (.<id == .>user_id)\n";
        let ws = Workspace::from_source(src);
        assert!(ws.diags.is_empty(), "{:?}", ws.diags);
        let ds = diagnostics_with(&ws, cagara_sql::Dialect::Ansi);
        assert!(ds.is_empty(), "{ds:?}");
    }
}

#[cfg(test)]
mod nullable_fix_tests {
    use super::code_actions;
    use cagara_hir::workspace::Workspace;
    use lsp_types::{Position, Range};

    /// The fixes offered for the diagnostic that covers this position.
    fn titles_at(src: &str, line: u32, character: u32) -> Vec<String> {
        let ws = Workspace::from_source(src);
        let p = Position { line, character };
        code_actions(&ws, Range { start: p, end: p })
            .into_iter()
            .map(|f| f.title)
            .collect()
    }

    /// A `maybe` handed to a position that wants a present value is wrapped in
    /// `coalesce`, with a default for the type; the other direction is `just`.
    ///
    /// The suggestion cannot come from the checker — the refusal is reported by
    /// constraint resolution, where the span of the value is gone — so the rule
    /// reads the message the way the sort-key and rename rules do. Both wrap the
    /// *column*, not the field it sits in: `upper .s` becomes
    /// `upper (.s ?? "")`.
    #[test]
    fn a_nullable_mismatch_offers_its_wrapper() {
        let src = "t : query { s = maybe string, r = string } = table \"s\" \"t\"\n\
                   q = t & select { x = upper .s }\n";
        let titles = titles_at(src, 1, 9);
        assert!(titles.iter().any(|t| t.contains("??")), "{titles:?}");

        let src = "t : query { r = string } = table \"s\" \"t\"\n\
                   q = t & select { y = coalesce \"d\" .r }\n";
        let titles = titles_at(src, 1, 9);
        assert!(titles.iter().any(|t| t.contains("just")), "{titles:?}");
    }

    /// The edit wraps the column, and it type-checks once applied.
    #[test]
    fn the_wrapper_wraps_the_column() {
        let src = "t : query { s = maybe string } = table \"s\" \"t\"\n\
                   q = t & select { x = upper .s }\n";
        let ws = Workspace::from_source(src);
        let p = Position {
            line: 1,
            character: 9,
        };
        let fixes = code_actions(&ws, Range { start: p, end: p });
        let fix = fixes
            .iter()
            .find(|f| f.title.contains("??"))
            .unwrap_or_else(|| {
                panic!(
                    "no coalesce fix: {:?}",
                    fixes.iter().map(|f| &f.title).collect::<Vec<_>>()
                )
            });
        // The checker's own suggestion: two insertions around the column, so
        // applying them leaves `.s` between `(` and ` ?? "")`.
        let (open, close) = (&fix.edits[0], &fix.edits[1]);
        assert_eq!(open.new_text, "(");
        assert_eq!(close.new_text, " ?? \"\")");
        // `.s`, the column — not the field `x = upper .s` around it.
        let line = src.lines().nth(1).unwrap();
        assert_eq!(line[27..29].to_string(), ".s");
        assert_eq!(open.range.start.character, 27);
        assert_eq!(close.range.start.character, 29);
    }
}

use super::diagnostics::diagnostic_code;
use super::hover::HOVER_WIDTH;
use super::positions::{diag_range, Positions};
