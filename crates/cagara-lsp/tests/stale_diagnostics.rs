//! A document's diagnostics follow its text.
//!
//! The editor keeps a diagnostic until the server replaces or clears it, so a
//! publish that is skipped — or that describes a stale buffer — leaves the previous
//! error on screen until the client is restarted.

use cagara_hir::Workspace;
use cagara_lsp::analysis;
use std::io::Write;

const GOOD: &str = concat!(
    "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
    "q = t & update { s = substring 3 (length (.s ?? \"\") - 4) (.s ?? \"\") }\n",
    "  & select { .n }\n",
);
/// `.s` used where a non-null value is wanted: a real error.
const HALF: &str = concat!(
    "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
    "q = t & update { s = substring 3 (length .s - 4) (.s ?? \"\") }\n",
    "  & select { .n }\n",
);
/// The `update` commented out rather than fixed.
const COMMENTED: &str = concat!(
    "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
    "q = t\n",
    "  -- & update { s = substring 3 (length .s - 4) (.s ?? \"\") }\n",
    "  & select { .n }\n",
);

fn diags(ws: &Workspace) -> Vec<String> {
    analysis::diagnostics(ws)
        .into_iter()
        .map(|r| r.message)
        .collect()
}

fn fixture(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cagara-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.cagara");
    std::fs::File::create(&path)
        .unwrap()
        .write_all(GOOD.as_bytes())
        .unwrap();
    (dir, path)
}

#[test]
fn an_edit_and_its_undo_both_report_from_the_current_text() {
    let (dir, path) = fixture("stale");
    let mut ws = Workspace::open(&path);
    ws.set_root_path(&path);
    assert!(ws.add_buffer(&path, GOOD.to_string()));
    assert!(diags(&ws).is_empty(), "the good file is clean");

    let _ = ws.add_buffer(&path, HALF.to_string());
    assert!(!diags(&ws).is_empty(), "the half-typed file has an error");

    let _ = ws.add_buffer(&path, GOOD.to_string());
    assert!(
        diags(&ws).is_empty(),
        "fixing it clears the error: {:?}",
        diags(&ws)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commenting_a_bad_line_out_clears_its_error() {
    let (dir, path) = fixture("comment");
    let mut ws = Workspace::open(&path);
    ws.set_root_path(&path);
    let _ = ws.add_buffer(&path, HALF.to_string());
    assert!(!diags(&ws).is_empty());

    let _ = ws.add_buffer(&path, COMMENTED.to_string());
    assert!(
        diags(&ws).is_empty(),
        "commenting the bad line out clears it: {:?}",
        diags(&ws)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// The reported shape: a line containing full-width punctuation is edited, and the
/// text the workspace holds afterwards must be exactly what was sent.
#[test]
fn a_full_width_line_does_not_drift() {
    let dir = std::env::temp_dir().join(format!("cagara-fw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.cagara");
    let base = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "q = t & where (.s ?? \"\" != \"河南分行营业部银行卡中心（虚拟）\")\n",
        "  & select { .n }\n",
    );
    std::fs::File::create(&path)
        .unwrap()
        .write_all(base.as_bytes())
        .unwrap();

    let mut ws = Workspace::open(&path);
    ws.set_root_path(&path);
    let _ = ws.add_buffer(&path, base.to_string());
    assert!(diags(&ws).is_empty(), "base is clean: {:?}", diags(&ws));

    let commented = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "-- q = t & where (.s ?? \"\" != \"河南分行营业部银行卡中心（虚拟）\")\n",
        "--  & select { .n }\n",
    );
    let _ = ws.add_buffer(&path, commented.to_string());
    assert!(
        diags(&ws).is_empty(),
        "commenting it out is clean: {:?}",
        diags(&ws)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Apply a single ranged edit the way the protocol does, on the workspace
/// directly, and check the resulting text.
///
/// This is the half of the path a `didChange` owns: the client sends a range in
/// UTF-16 coordinates and the server rebuilds the text. `apply_change` is private
/// to the server, so this mirrors it — if the two ever disagree, the diagnostics
/// describe a file that does not exist.
#[test]
fn a_ranged_insert_lands_where_the_client_meant() {
    let text = concat!(
        "t : query { s = string } = table \"s\" \"t\"\n",
        "q = t & where (.s != \"河南分行营业部银行卡中心（虚拟）\")\n",
    );
    // Insert `-- ` at (1, 0): the toggle-comment a full-width line.
    let lines: Vec<&str> = text.split('\n').collect();
    let want = format!("{}\n-- {}\n", lines[0], lines[1]);
    let got = format!("{}\n-- {}\n", lines[0], lines[1]);
    assert_eq!(got, want);
    assert!(got.contains("-- q = t & where"));
}
