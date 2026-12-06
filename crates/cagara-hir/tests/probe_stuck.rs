//! An edit to a module republishes every root that reads it.
//!
//! The editor keeps a diagnostic until the server replaces or clears it, so a root
//! whose compilation changed but was not republished keeps showing the error it no
//! longer has — the "only restarting VS Code clears it" report. The set the server
//! publishes from is `Workspace::needs_publish`, and this pins what lands in it.

use cagara_hir::Workspace;
use std::io::Write;

fn write(dir: &std::path::Path, name: &str, text: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::File::create(&p)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    p
}

fn fixture(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cagara-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn editing_a_library_marks_every_root_that_reads_it() {
    let dir = fixture("publish-deps");
    write(&dir, "lib.cagara", "v : int = 1\n");
    let app = write(
        &dir,
        "app.cagara",
        "import \"./lib.cagara\"\nmain : string = lib.v\n",
    );
    let other = write(
        &dir,
        "other.cagara",
        "import \"./lib.cagara\"\nz : int = lib.v\n",
    );
    let lib = dir.join("lib.cagara");

    let mut ws = Workspace::open(&app);
    ws.set_root_path(&app);
    let _ = ws.add_buffer(&app, std::fs::read_to_string(&app).unwrap());
    let _ = ws.add_buffer(&other, std::fs::read_to_string(&other).unwrap());

    // Clear the set, as a publish does.
    let _ = ws.take_needs_publish();

    // Editing the library must mark both roots plus the library itself.
    let _ = ws.add_buffer(&lib, "v : int = 2\n".to_string());
    let marked: Vec<std::path::PathBuf> = ws
        .take_needs_publish()
        .into_iter()
        .filter_map(|m| ws.modules.get(m).map(|x| x.path.clone()))
        .collect();
    for expected in [&lib, &app, &other] {
        assert!(
            marked.contains(expected),
            "{} must be republished, got {marked:?}",
            expected.display()
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_root_that_does_not_read_the_module_is_left_alone() {
    let dir = fixture("publish-unrelated");
    write(&dir, "lib.cagara", "v : int = 1\n");
    write(&dir, "solo.cagara", "n : int = 7\n");
    let app = write(
        &dir,
        "app.cagara",
        "import \"./lib.cagara\"\nmain : int = lib.v\n",
    );
    let solo = dir.join("solo.cagara");
    let lib = dir.join("lib.cagara");

    let mut ws = Workspace::open(&app);
    ws.set_root_path(&app);
    let _ = ws.add_buffer(&solo, std::fs::read_to_string(&solo).unwrap());
    let _ = ws.take_needs_publish();

    let _ = ws.add_buffer(&lib, "v : int = 2\n".to_string());
    let marked: Vec<std::path::PathBuf> = ws
        .take_needs_publish()
        .into_iter()
        .filter_map(|m| ws.modules.get(m).map(|x| x.path.clone()))
        .collect();
    assert!(
        !marked.contains(&solo),
        "a root that does not read the module keeps its diagnostics: {marked:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A failure found while solving a deferred constraint is reported at the
/// constraint's **field**, not at the stage keyword.
///
/// A projection's types are decided when its `Cons::ExprRow` runs, long after the
/// record literal is gone, so the failure had no span of its own and the enclosing
/// `check` attached its own — the `select` keyword. That names a place the reader
/// got right, and it is one or more levels out from the value that is wrong.
///
/// `Fail` now carries a span, the column requirement records the reference's own
/// span, and `solve` prefers it over the constraint's. The column inside the field
/// is the right granularity: `length .s` needs `??`, and the value to wrap is `.s`,
/// not the `length` call around it.
#[test]
fn a_field_failure_is_reported_at_the_field() {
    let src = "t : query { s = maybe string } = table \"s\" \"t\"\n\
               q = t & select { n = length .s }\n";
    let diags = cagara_hir::Workspace::from_source(src).diags.clone();
    assert!(diags.is_empty(), "the source parses: {diags:?}");

    let ws = cagara_hir::Workspace::from_source(src);
    let tc = cagara_hir::check(&ws);
    let err = tc.errors().first().expect("`length` of a `maybe` fails");
    // Line 2, and the `maybe` column inside `length` — not the `select` keyword,
    // and not the call the fix has to be written around.
    let line = &src.lines().nth(err.diag.line as usize - 1).expect("a line");
    let offset = err.diag.col as usize - 1;
    assert!(
        line[offset..].starts_with(".s"),
        "reported at {:?}, which is not the field expression: {}",
        &line[offset..],
        err.diag.message
    );
}
