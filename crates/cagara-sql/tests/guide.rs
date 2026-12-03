//! The language guide's operator claims, checked against the compiler.
//!
//! `docs/LEARN.md` teaches the stage shorthands with a table, and every
//! shorthand in it is a claim about two things: that the symbol is in the
//! compiler's fixed operator table, and that the prelude defines it as the
//! stage the table names. Both halves were wrong at once and nothing noticed.
//!
//! `&^` was documented as `offset` for several releases. It had been accurate
//! when written — `offset` then took a record of fields — and was left behind
//! when the symbol was rebound to `intersect`. A reader copying the guide's own
//! worked example got a type error on a symbol the guide had just taught them.
//!
//! The table was also **incomplete**, listing the six stage shorthands and
//! omitting the four set operations, which is what let the wrong entry survive
//! review: someone reading the table had no way to notice a symbol was missing,
//! and therefore no reason to doubt the symbol that was there.
//!
//! So this test parses both sides — the fixed table and the prelude — and
//! requires them to agree exactly. It is deliberately a *set* comparison in
//! both directions:
//!
//! * a shorthand in the fixed table that the guide omits fails, because an
//!   incomplete table is how a wrong entry hides;
//! * a guide row whose meaning differs from the prelude's binding fails, which
//!   is the `&^` bug directly;
//! * a guide row for a symbol the fixed table does not contain fails.
//!
//! A hand-written expectation would not have caught any of these, because
//! writing the table out again is exactly how the original error was introduced.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The stage shorthands `docs/LEARN.md` documents, as `symbol -> stage`.
///
/// Reads the markdown table between the "Shorthand" header and the paragraph
/// that ends it. `\|` is unescaped because that is how a pipe is written inside
/// a markdown cell.
fn documented() -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(repo_root().join("docs/LEARN.md")).expect("docs/LEARN.md");
    let mut out = BTreeMap::new();
    let mut in_table = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("| Shorthand") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if !t.starts_with('|') {
            break;
        }
        // Split on **unescaped** pipes only, then unescape. A pipe inside a
        // markdown cell is written `\|`, so removing the escapes before
        // splitting cuts the row in the wrong place: `| `&\|` | `union` |`
        // became three cells and the `&|` row was silently dropped, which is
        // the same class of quiet incompleteness this test exists to catch.
        let row = t.trim_matches('|');
        let mut cells: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut chars = row.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&'|') => {
                    cur.push('|');
                    chars.next();
                }
                '|' => {
                    cells.push(cur.trim().to_string());
                    cur.clear();
                }
                _ => cur.push(c),
            }
        }
        cells.push(cur.trim().to_string());
        // Skip the `|---|---|` separator.
        if cells.len() != 2 || cells[0].starts_with("---") {
            continue;
        }
        let symbol = cells[0].trim_matches('`').to_string();
        let stage = cells[1].trim_matches('`').to_string();
        if symbol.starts_with('&') {
            out.insert(symbol, stage);
        }
    }
    assert!(
        out.len() >= 10,
        "the shorthand table parsed as {} row(s), which means the parser is not \
         looking at the table any more: {out:?}",
        out.len()
    );
    out
}

/// Read the callee from each definition's body, independently of line
/// wrapping, type annotations and the names chosen for lambda parameters.
fn shorthands() -> BTreeMap<String, String> {
    use cagara_syntax::{
        ast::{lower_source, ExprKind},
        op_name, ops,
    };
    let (module, errors) = lower_source(concat!(
        include_str!("../../../prelude/core.cagara"),
        "\n",
        include_str!("../../../prelude/std.cagara")
    ));
    assert!(errors.is_empty(), "{errors:?}");
    ops()
        .stages()
        .into_iter()
        .filter(|op| *op != "&")
        .map(|op| {
            let def = module
                .defs
                .iter()
                .find(|d| d.name == op_name(op))
                .expect("stage shorthand has no prelude definition");
            let mut body = &def.body.kind;
            loop {
                match body {
                    ExprKind::Lambda(_, e) | ExprKind::App(e, _) => body = &e.kind,
                    ExprKind::Name(stage) => break (op.to_owned(), stage.clone()),
                    _ => panic!("{} does not call a named stage", def.name),
                }
            }
        })
        .collect()
}

/// The guide's operator table and the language's fixed table must agree.
#[test]
fn the_guide_teaches_every_operator_the_language_has() {
    // The guide's operator table is prose, and prose drifts. Compare it with
    // the shipped table in both directions: a shorthand the language has but
    // the guide never mentions is a missing page, and a shorthand the guide
    // teaches but the parser does not have is a lie. Both are quiet failures
    // without this test — the first leaves a useful spelling undocumented, the
    // second makes every copied example a syntax error.
    let guide = documented();
    let table = shorthands();
    for (op, named) in &table {
        match guide.get(op) {
            Some(taught) => assert_eq!(
                taught, named,
                "the guide pairs `{op}` with `{taught}`, the table with `{named}`"
            ),
            None => panic!("`{op}` is in the table but the guide never mentions it"),
        }
    }
    for op in guide.keys() {
        assert!(
            table.contains_key(op),
            "the guide teaches `{op}`, which the parser does not have"
        );
    }
}

/// A shorthand and the stage it names are the same query.
///
/// The table above says `&-` *means* `limit`; this says the two spellings produce
/// the same SQL. They are different claims, and the difference is the `&^` bug: the
/// table was right about the symbol existing and the prelude was wrong about what it
/// did, so a reader who copied the guide's own example got a type error on a symbol
/// the guide had just taught them.
///
/// The invariant is the language's own: every stage takes the query last, so
/// `q & stage p` and `stage p q` are the same expression. If the prelude's body were
/// `q => n => offset n q`, the two spellings would differ — and nothing else would
/// notice, because both compile.
///
/// The cases are the shorthands whose stage takes one *expression* argument, because
/// those are the ones two spellings can share verbatim. `&|` takes a list of sort
/// keys and reads them from the other side (`&|` is `q => ks => order ks q`), so the
/// two spellings are not `X arg t`; the set operations take a query. All of them are
/// covered by `CASES` in `engines.rs`, and by the table test above for their names.
#[test]
fn a_shorthand_and_its_stage_are_the_same_query() {
    const TABLE: &str =
        "t : query { id = int, a = int, v = maybe int } = table \"main\" \"nums\"\n";
    // The three that take one witness argument: the query is the *last* parameter,
    // so `t &X p` is `X p t`.
    for (symbol, stage, arg) in [("&?", "where", "(.a > 1)"), ("&-", "limit", "2")] {
        let src = format!(
            "{TABLE}short = t {symbol} {arg}\n\
             long = {stage} {arg} t\n"
        );
        let ws = cagara_hir::Workspace::from_source(&src);
        assert!(ws.diags.is_empty(), "{symbol}: {:?}", ws.diags);
        let rels = cagara_hir::root_queries(&ws);
        let sql = |n: &str| {
            let (_, r) = rels
                .iter()
                .find(|(name, _)| name == n)
                .unwrap_or_else(|| panic!("{n}"));
            let rel = r
                .as_ref()
                .unwrap_or_else(|d| panic!("{symbol} / {n}: {}", d.message));
            cagara_sql::compile(
                rel,
                cagara_sql::Options {
                    dialect: cagara_sql::Dialect::DuckDb,
                    ..cagara_sql::Options::default()
                },
            )
            .unwrap_or_else(|e| panic!("{symbol} / {n}: {e}"))
        };
        assert_eq!(
            sql("short"),
            sql("long"),
            "`{symbol}` and `{stage}` disagree: the prelude's body does not match \
             the stage the guide names"
        );
    }
}
