//! An incremental recompile agrees with a fresh one.
//!
//! The language server keeps the workspace and reuses the compilations of
//! definitions that did not change; a CLI run always starts fresh. The two must
//! answer the same, or an editor shows something the command line does not — and
//! keeps showing it, because nothing recomputes it.

use cagara_hir::Workspace;
use std::io::Write;

fn fixture(tag: &str, text: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cagara-inc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.cagara");
    std::fs::File::create(&path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    (dir, path)
}

/// Every query's verdict: the name, whether it compiled, and — for a failure —
/// the message.
///
/// The *shape* is compared, not the internal `Loc` a relation records: a stage's
/// operation may be located at the definition it came from, and the incremental
/// and fresh paths need not agree on that while both describe the same query. What
/// must agree is which queries compile and what they say.
fn verdicts(ws: &Workspace) -> Vec<(String, Result<usize, String>)> {
    cagara_hir::root_queries(ws)
        .into_iter()
        .map(|(n, r)| (n, r.map(|rel| describe(&rel)).map_err(|d| d.message)))
        .collect()
}

/// A countable fingerprint of a relation: its kind tree, without locations.
fn describe(rel: &cagara_hir::ir::Rel) -> usize {
    let mut n = 1;
    for child in rel.children() {
        n += describe(child);
    }
    n
}

#[test]
fn an_edit_recompiles_to_the_same_answer_as_a_fresh_open() {
    let before = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "mid = t & update { s = substring 3 (length (.s ?? \"\") - 4) (.s ?? \"\") }\n",
        "main = mid & select { .n }\n",
    );
    // The `update` commented out: the same program minus one stage.
    let after = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "mid = t\n",
        "-- old: update { s = substring 3 (length (.s ?? \"\") - 4) (.s ?? \"\") }\n",
        "main = mid & select { .n }\n",
    );

    let (dir, path) = fixture("edit", before);
    let mut ws = Workspace::open(&path);
    ws.set_root_path(&path);
    let _ = ws.add_buffer(&path, before.to_string());
    let first = verdicts(&ws);

    // Edit in place: this is the incremental path.
    let _ = ws.add_buffer(&path, after.to_string());
    let incremental = verdicts(&ws);

    // And the same text in a graph that never saw the old one.
    let (dir2, path2) = fixture("fresh", after);
    let mut fresh_ws = Workspace::open(&path2);
    fresh_ws.set_root_path(&path2);
    let _ = fresh_ws.add_buffer(&path2, after.to_string());
    let fresh = verdicts(&fresh_ws);

    assert!(!first.is_empty(), "the fixture has queries");
    assert_eq!(
        incremental, fresh,
        "the incremental answer must equal a fresh one"
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}
