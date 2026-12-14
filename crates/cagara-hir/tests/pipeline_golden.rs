//! The pipeline's observable output, pinned as text.
//!
//! # Why this exists
//!
//! The compiler's production normalizer and relational arena must keep the
//! observable pipeline stable. For every program in the repository, this pins
//! the erased relation of each query, the fault classification of each
//! definition, and every diagnostic with its location.
//!
//! This file records exactly that and compares it against a checked-in
//! snapshot. It deliberately names no lowering implementation, so a refactor
//! cannot update the test without changing the compiler's output.
//!
//! # What is deliberately not compared
//!
//! Nothing is stripped. The `Rel` rendering keeps its locations and origins,
//! because changing a stage's origin would still print the same SQL while
//! blaming the wrong line, and diagnostics are part of the behavior.

use cagara_hir::{check, compile_input, CompilerInput, Workspace};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use cagara_testkit::repo_root;

/// Every source file the repository compiles: the shipped examples plus the
/// HIR corpus, which between them exercise every stage, join, set operation,
/// window, aggregate, helper and alias spelling the language has.
fn sources() -> Vec<PathBuf> {
    let root = repo_root(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in [
        root.join("examples"),
        root.join("crates/cagara-hir/tests/corpus"),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut in_dir: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "cagara"))
            .collect();
        in_dir.sort();
        files.extend(in_dir);
    }
    files
}

/// Programs written here rather than in a file: the shape coverage the unit
/// suites exercise, kept at the pipeline boundary so a consolidation cannot
/// quietly narrow it.
const INLINE_PROGRAMS: &[(&str, &str)] = &[
    (
        "scalar expressions",
        "q = users & select { a = .id, b = .name, c = upper .name, d = .id + 1 }\n",
    ),
    (
        "composition",
        "q = users & select { x = (trim >>> upper) .name }\n",
    ),
    (
        "inline lambda",
        "q = users & select { x = (f => upper f) .name }\n",
    ),
    (
        "aliases",
        "f = upper\ng = f\nq = users & select { x = g .name }\n",
    ),
    (
        "composed alias",
        "up = upper\np = trim >>> up\nq = users & select { x = p .name }\n",
    ),
    (
        "conditional",
        "q = users & select { x = ifThenElse .active 1 2 }\n",
    ),
    (
        "case",
        "q = users & select { x = case { .id > 1 => \"a\"; true => \"b\" } }\n",
    ),
    ("membership", "q = users & where (inList [\"a\"] .name)\n"),
    ("filter", "q = users & where (.age > 1)\n"),
    ("projection", "q = users & select { .name }\n"),
    ("join", "q = users & innerJoin orders (.<id == .>user_id)\n"),
    (
        "left join",
        "q = users & leftJoin orders (.<id == .>user_id)\n",
    ),
    ("piped join", "q = users ?< orders (.<id == .>user_id)\n"),
    ("set operation", "q = users & union admins\n"),
    ("named set", "q = users & union admins\n"),
    ("except", "q = users & except admins\n"),
    (
        "aggregate",
        "q = users & agg { a = group .age, n = count }\n",
    ),
    (
        "window",
        "q = users & select { r = rowNumber {order = [asc .id]} }\n",
    ),
    ("named stage", "s = select { .id }\nq = users & s\n"),
    (
        "composed stage",
        "s = where (.age > 1) >>> select { .id }\nq = users & s\n",
    ),
    (
        "inline lambda stage",
        "q = users & (x => where (.age > 1) x)\n",
    ),
    (
        "pipeline",
        "q = users & where (.age > 1) & select { .id } & order [asc .id] & limit 2\n",
    ),
    (
        "prefix chain",
        "q = users & prefix \"u_\" & suffix \"_v2\"\n",
    ),
    ("omit", "q = users & omit \"age\"\n"),
    ("distinct", "q = users & distinct\n"),
    ("update", "q = users & update { older = .age + 1 }\n"),
    (
        "helper with two stages",
        "two = p => q => q & prefix p & prefix p\nq = users & two \"x_\"\n",
    ),
    ("recursive query", "a = b\nb = a\nq = a\n"),
    (
        "recursive scalar",
        "f = f\nq = users & select { x = f 1 }\n",
    ),
    (
        "unknown table",
        "t : query { id = int } = table \"s\" \"t\"\nq = t & where (.id > 1)\n",
    ),
    ("unknown column", "q = users & where (.nope > 1)\n"),
];

const TABLES: &str = "users : query { id = int, name = string, age = int, active = bool } = \
                      table \"public\" \"users\"\n\
                      orders : query { id = int, user_id = int, amount = float } = \
                      table \"public\" \"orders\"\n\
                      admins : query { id = int, name = string, age = int, active = bool } = \
                      table \"public\" \"admins\"\n";

/// One program's whole pipeline output, rendered.
fn render_program(label: &str, ws: &Workspace) -> String {
    let tc = check(ws);
    let compiled = compile_input(CompilerInput::new(ws, &tc));
    let mut out = String::new();
    let root = ws.root;
    let _ = writeln!(
        out,
        "== {label} ({} modules, root {root})",
        ws.modules.len()
    );
    let mut diags: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|diag| {
            format!(
                "{}:{}:{} {}",
                display_path(&diag.path),
                diag.line,
                diag.col,
                diag.message
            )
        })
        .collect();
    diags.sort();
    for diag in diags {
        let _ = writeln!(out, "diagnostic {diag}");
    }
    // The root module's definition order is a fact about the program, so the
    // queries are rendered in it rather than sorted by name.
    for query in &compiled.queries {
        let _ = write!(
            out,
            "query {} def {} fault {:?}: ",
            query.name, query.id.def, query.fault
        );
        match &query.result {
            Ok(rel) => {
                let _ = writeln!(out, "{rel:?}");
            }
            Err(diag) => {
                let _ = writeln!(
                    out,
                    "ERR {}:{}:{} {}",
                    display_path(&diag.path),
                    diag.line,
                    diag.col,
                    diag.message
                );
            }
        }
    }
    out
}

/// A diagnostic's path, relative to the repository when it is inside it.
///
/// The snapshot is checked in, so it cannot record an absolute path: the same
/// program has to produce the same bytes on every checkout. Opening a file as a
/// file (rather than as in-memory text) is what gives a diagnostic its real
/// path, so the renderer strips the repository prefix and leaves anything
/// outside it — a temporary import, an editor buffer — as it came.
fn display_path(path: &str) -> String {
    let root = repo_root(env!("CARGO_MANIFEST_DIR"));
    let canon = root.canonicalize().unwrap_or(root);
    Path::new(path)
        .strip_prefix(&canon)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_string())
}

fn render_inline(label: &str, body: &str) -> String {
    let ws = Workspace::from_source(&format!("{TABLES}{body}"));
    render_program(label, &ws)
}

fn render_sources() -> String {
    let mut out = String::new();
    let mut seen = 0usize;
    for path in sources() {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // Open the file *as a file*: an in-memory root resolves imports
        // against the process's working directory, so the two modules in this
        // repository that import a sibling (`examples/public.cagara`,
        // `corpus/qual.cagara`) recorded `cannot import` in the snapshot and
        // their alias paths were never exercised here.
        let ws = Workspace::open_with(&path, text);
        let label = path
            .strip_prefix(repo_root(env!("CARGO_MANIFEST_DIR")))
            .unwrap_or(&path)
            .display()
            .to_string();
        out.push_str(&render_program(&label, &ws));
        seen += 1;
    }
    assert!(seen >= 10, "only {seen} source files were found");
    for (label, body) in INLINE_PROGRAMS {
        out.push_str(&render_inline(label, body));
    }
    out
}

fn snapshot_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/pipeline_golden.txt")
}

/// The pipeline's output matches the checked-in snapshot.
///
/// `UPDATE_SNAPSHOTS=1` rewrites it. That is the only way to accept a change,
/// and a change accepted that way must be explained in the commit that does it:
/// the whole point is that a refactor which claims to preserve behaviour gets
/// this file byte-for-byte.
///
/// One change is not a behaviour change and *is* expected to need a re-record:
/// moving definitions between prelude files. The snapshot pins each `Loc`'s
/// span, and a span is a byte offset into the joined prelude, so reordering
/// the files shifts every offset after the move while the pipeline it
/// describes stays the same. Erasing the `Span { .. }` payloads from both
/// recorded and produced output is the check that this is what happened; a
/// diff that survives that erasure is a real change and is not to be
/// re-recorded without an explanation.
///
/// Adding a definition to the prelude does the same thing for the same reason:
/// the text before every later definition grows, so every offset after the
/// insertion moves. The re-record that added `requirePresent` and `lookupJoin`
/// was checked exactly this way — erasing the `Span { .. }` payloads from both
/// sides left them byte-identical.
#[test]
fn the_pipeline_output_matches_its_snapshot() {
    let rendered = render_sources();
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        let path = snapshot_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("snapshot directory");
        }
        std::fs::write(&path, &rendered).expect("write snapshot");
        return;
    }
    let expected = std::fs::read_to_string(snapshot_path()).unwrap_or_else(|error| {
        panic!(
            "no pipeline snapshot at {}: {error}; run with UPDATE_SNAPSHOTS=1 once to record it",
            snapshot_path().display()
        )
    });
    if expected == rendered {
        return;
    }
    // Show the first differing program rather than 4000 lines of dump.
    let mut line = 1usize;
    let mut expected_lines = expected.lines();
    let mut rendered_lines = rendered.lines();
    loop {
        match (expected_lines.next(), rendered_lines.next()) {
            (Some(left), Some(right)) if left == right => line += 1,
            (left, right) => {
                panic!(
                    "the pipeline output changed at line {line} of {}.\n\
                     recorded: {left:?}\n\
                     produced: {right:?}\n\
                     If the change is intended, re-record with UPDATE_SNAPSHOTS=1 and \
                     explain it where it happens.",
                    snapshot_path().display()
                );
            }
        }
    }
}
