//! `cagara doc`: the reference a file carries in its `---` and `--!` comments.
//!
//! The behaviour under test is the whole path — marker, attachment to the
//! definition, inferred signature, and the two renderings — because the point
//! of the feature is that the words a writer puts next to a definition are the
//! words a reader gets somewhere else.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A scratch directory that removes itself, so tests do not collide.
struct TempDir(tempfile::TempDir);

impl TempDir {
    fn new(tag: &str) -> Self {
        TempDir(
            tempfile::Builder::new()
                .prefix(&format!("cagara-doc-{tag}-"))
                .tempdir()
                .expect("create temp dir"),
        )
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, name: &str, src: &str) -> PathBuf {
        let p = self.0.path().join(name);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("parents");
        std::fs::write(&p, src).expect("write source");
        p
    }
}

fn cagara(args: Vec<std::ffi::OsString>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args(args)
        .output()
        .expect("run cagara")
}

/// `cagara doc <file> [flags...]`.
fn doc(file: &Path, flags: &[&str]) -> Output {
    let mut args: Vec<std::ffi::OsString> = vec!["doc".into(), file.into()];
    args.extend(flags.iter().map(std::ffi::OsString::from));
    cagara(args)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

use cagara_testkit::repo_root;

/// A documented query file: one definition with a doc block, one without.
const DOCUMENTED: &str = "--! The counting file.\n\
                          \n\
                          --- Counts the rows.\n\
                          rows : query { a = int } = table \"s\" \"t\"\n\
                          \n\
                          --- The answer.\n\
                          main = rows & select { x = .a }\n";

#[test]
fn the_reference_prints_the_file_doc_signatures_and_bodies() {
    let dir = TempDir::new("markdown");
    let f = dir.write("q.cagara", DOCUMENTED);
    let out = doc(&f, &[]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.starts_with("# "), "a file heading comes first: {text}");
    assert!(text.contains("The counting file."), "{text}");
    assert!(text.contains("## `rows`"), "{text}");
    assert!(text.contains("rows : query { a = int }"), "{text}");
    assert!(text.contains("Counts the rows."), "{text}");
    assert!(text.contains("## `main`"), "{text}");
    assert!(text.contains("main : query { x = int }"), "{text}");
}

/// JSON says the same thing in a shape a tool can read: one object per module,
/// one entry per definition, the doc text as a string or `null`.
#[test]
fn json_carries_the_same_words() {
    let dir = TempDir::new("json");
    let f = dir.write("q.cagara", DOCUMENTED);
    let out = doc(&f, &["--json"]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains(r#""version": 1"#), "{text}");
    assert!(text.contains(r#""path""#), "{text}");
    assert!(text.contains(r#""doc": "The counting file.""#), "{text}");
    assert!(text.contains(r#""name": "rows""#), "{text}");
    assert!(text.contains(r#""type": "query { a = int }""#), "{text}");
    assert!(text.contains(r#""doc": "Counts the rows.""#), "{text}");
}

/// `--check` reports what is undocumented and **succeeds**: a missing doc
/// comment is a writing task, not a build failure.
#[test]
fn check_warns_and_still_succeeds() {
    let dir = TempDir::new("check");
    let f = dir.write(
        "q.cagara",
        "rows : query { a = int } = table \"s\" \"t\"\n\
         --- Documented.\n\
         main = rows & select { x = .a }\n",
    );
    let out = doc(&f, &["--check"]);
    let err = stderr(&out);
    assert!(out.status.success(), "a warning must not fail: {err}");
    assert_eq!(
        err.matches("has no doc comment").count(),
        1,
        "exactly the undocumented definition is reported:\n{err}"
    );
    assert!(err.contains("`rows`"), "{err}");
    assert!(err.contains(":1:"), "the warning names the line:\n{err}");
    // The advice must name a marker the language actually has. It said `##` after
    // 0.5.0 renamed the doc markers to `---`, so following the warning broke the file
    // it was warning about.
    assert!(
        err.contains("put `--- ...`"),
        "the advice names the current marker:\n{err}"
    );
    assert!(!err.contains("##"), "and not the old spelling:\n{err}");
    assert!(!err.contains("`main`"), "`main` is documented:\n{err}");
    // Warnings go to stderr, so a redirected reference is unaffected.
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
}

/// `--check` on a fully documented file says nothing at all.
#[test]
fn check_is_silent_when_everything_is_documented() {
    let dir = TempDir::new("check-clean");
    let f = dir.write("q.cagara", DOCUMENTED);
    let out = doc(&f, &["--check"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).is_empty(), "{}", stderr(&out));
}

/// An overload set is one thing to document: the report names it once, and the
/// reference prints one section with both signatures.
#[test]
fn an_overload_set_is_documented_and_reported_once() {
    let dir = TempDir::new("overload");
    let f = dir.write(
        "q.cagara",
        "--- Adds a column up.\n\
         total : expr ?g ?r int -> expr agg ?r (maybe int) = sql \"SUM($1)\"\n\
         total : expr ?g ?r float -> expr agg ?r (maybe float) = sql \"SUM($1)\"\n\
         t : query { a = int } = table \"s\" \"t\"\n\
         main = t & agg { s = total .a }\n",
    );
    let out = doc(&f, &["--check"]);
    let err = stderr(&out);
    assert_eq!(
        err.matches("has no doc comment").count(),
        2,
        "only `t` and `main` are undocumented:\n{err}"
    );
    assert!(!err.contains("`total`"), "{err}");

    let out = doc(&f, &[]);
    let text = stdout(&out);
    assert_eq!(text.matches("## `total`").count(), 1, "{text}");
    assert_eq!(text.matches("Adds a column up.").count(), 1, "{text}");
    assert!(text.contains("total : expr ?g ?r int -> expr agg ?r (maybe int)"));
    assert!(text.contains("total : expr ?g ?r float -> expr agg ?r (maybe float)"));
}

/// A table's columns are fields of one definition, so a column's documentation
/// is the `---` block above the field in the signature that names it. It prints
/// under that definition, not as a section of its own.
const FIELDS: &str = "--- The user table.\n\
                      users : query {\n\
                      \x20 --- The primary key.\n\
                      \x20 id = int,\n\
                      \x20 --- The name, as the person writes it.\n\
                      \x20 name = string,\n\
                      \x20 password_hash = string\n\
                      } = table \"public\" \"users\"\n\
                      \n\
                      --- The answer.\n\
                      main = users\n";

#[test]
fn field_notes_print_under_their_table() {
    let dir = TempDir::new("fields");
    let f = dir.write("q.cagara", FIELDS);
    let out = doc(&f, &[]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("Fields:"), "{text}");
    assert!(text.contains("- `id` — The primary key."), "{text}");
    assert!(
        text.contains("- `name` — The name, as the person writes it."),
        "{text}"
    );
    // The signature already lists every column, so an undocumented field is not
    // repeated in prose.
    assert!(!text.contains("password_hash` —"), "{text}");
    // Field notes belong to the definition that names them.
    let (users, main) = text.split_once("## `main`").expect("a section for main");
    assert!(users.contains("Fields:"), "{users}");
    assert!(!main.contains("Fields:"), "{main}");
}

/// The same fields in JSON, with the undocumented one present and `null`: a
/// tool asking what columns a table has should not have to infer the gap.
#[test]
fn json_carries_the_fields_and_their_docs() {
    let dir = TempDir::new("fields-json");
    let f = dir.write("q.cagara", FIELDS);
    let out = doc(&f, &["--json"]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        text.contains(r#"{"name": "id", "line": 4, "doc": "The primary key."}"#),
        "{text}"
    );
    assert!(
        text.contains(r#"{"name": "password_hash", "line": 7, "doc": null}"#),
        "{text}"
    );
}

/// A field list that documents some of its columns and not the rest is almost
/// certainly an oversight, so `--check` names the rest — and still exits 0.
#[test]
fn a_partly_documented_record_is_reported() {
    let dir = TempDir::new("fields-partial");
    let f = dir.write("q.cagara", FIELDS);
    let out = doc(&f, &["--check"]);
    let err = stderr(&out);
    assert!(out.status.success(), "a warning must not fail: {err}");
    assert!(
        err.contains("field `password_hash` has no doc comment"),
        "{err}"
    );
    assert!(err.contains(":7:"), "the field's own line is named: {err}");

    // A record with no field docs at all says nothing: a table whose columns are
    // self-evident is not a gap.
    let f = dir.write(
        "plain.cagara",
        "--- The table.\nusers : query { id = int, name = string } = table \"s\" \"t\"\n\
         --- The answer.\nmain = users\n",
    );
    let out = doc(&f, &["--check"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).is_empty(), "{}", stderr(&out));
}

/// The formatter keeps the attachment: `---` lines stay above their definition,
/// and the reference reads the same after `cagara fmt` as before it.
#[test]
fn documents_survive_the_formatter() {
    let dir = TempDir::new("fmt");
    let f = dir.write(
        "q.cagara",
        "---   Deliberately   spaced.\nrows : query { a = int } = table \"s\" \"t\"\n\n--- Second.\nmain = rows & select { x = .a }\n",
    );
    let before = doc(&f, &[]);
    assert!(before.status.success(), "{}", stderr(&before));

    let formatted = cagara(vec!["fmt".into(), f.clone().into()]);
    assert!(formatted.status.success(), "{}", stderr(&formatted));

    let after = doc(&f, &[]);
    assert!(after.status.success(), "{}", stderr(&after));
    assert_eq!(
        stdout(&before),
        stdout(&after),
        "formatting must not change the reference"
    );
    // The doc text itself is not reformatted: it is prose, and the writer's
    // spacing inside it is theirs.
    assert!(
        stdout(&after).contains("  Deliberately   spaced."),
        "{}",
        stdout(&after)
    );
}

/// A file that does not parse is reported and prints no reference: a list of
/// An overload set is one object in `--json`, as it is one section in the markdown.
///
/// A consumer that got six entries called `sum`, five with `"doc": null`, would
/// publish five empty sections beside the real one — and no field told it that the
/// six were one name. The check is on a real prelude name, so it covers the shape
/// the prelude actually produces rather than a fixture.
#[test]
fn json_groups_an_overload_set() {
    let out = cagara(vec!["doc".into(), "--prelude".into(), "--json".into()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    // `sum` has six signatures in the prelude, and exactly one object.
    let objects: Vec<&str> = text
        .lines()
        .filter(|l| l.contains(r#""name": "sum""#))
        .collect();
    assert_eq!(objects.len(), 1, "one object for `sum`: {objects:?}");
    let line = objects[0];
    assert_eq!(
        line.matches(r#""type": "#).count(),
        6,
        "all six signatures: {line}"
    );
    assert!(
        line.contains(r#""doc": "#),
        "the doc rides the group: {line}"
    );
    assert!(!line.contains(r#""doc": null"#), "{line}");
}

/// definitions from a broken parse is not something to publish.
#[test]
fn a_broken_file_is_reported_and_prints_nothing() {
    let dir = TempDir::new("broken");
    let f = dir.write("q.cagara", "--- Docs.\nmain = = 1\n");
    let out = doc(&f, &[]);
    assert!(!out.status.success(), "{}", stderr(&out));
    assert!(!stderr(&out).is_empty(), "the syntax error is reported");
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
}

/// `--prelude` documents the built-in prelude, which is the same file the
/// compiler loads — so the reference cannot describe something else.
#[test]
fn the_prelude_is_available_without_a_file() {
    let out = cagara(vec!["doc".into(), "--prelude".into()]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("# <prelude>"), "{text}");
    assert!(text.contains("## `where`"), "{text}");
    assert!(text.contains("Filter rows"), "{text}");
}

/// Every definition in the prelude is documented.
///
/// This is the gate on *our* file, not on a user's: `cagara doc --check` warns
/// instead of failing, but the prelude ships as the language's own reference,
/// so a new definition added without a `---` block should be caught here.
#[test]
fn the_prelude_documents_every_definition() {
    let out = cagara(vec!["doc".into(), "--prelude".into(), "--check".into()]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).is_empty(),
        "the prelude has undocumented definitions:\n{}",
        stderr(&out)
    );
}

/// The same gate for the examples, which are copied from and read as models.
#[test]
fn the_examples_document_every_definition() {
    let root = repo_root(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("examples directory")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "cagara"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no examples found");
    let mut args: Vec<std::ffi::OsString> = vec!["doc".into(), "--check".into()];
    args.extend(files.iter().map(|p| p.clone().into()));
    let out = cagara(args);
    // `errors.cagara` fails to compile by design, and its type errors are
    // reported here; the documentation report is what this test reads, so the
    // assertion is about undocumented definitions rather than the exit code.
    assert!(
        !stderr(&out).contains("has no doc comment"),
        "{}",
        stderr(&out)
    );
}

/// A directory means every source under it, exactly as `cagara check` and
/// `cagara fmt` read one.
///
/// `doc` used to read each argument directly, so `cagara doc --check prelude`
/// failed with `Is a directory (os error 21)` while `cagara fmt --check prelude`
/// walked the same tree. The walk is the fix, and this pins both halves of it:
/// two files are documented, and a directory of sources is checked.
#[test]
fn a_directory_is_every_source_under_it() {
    let dir = TempDir::new("dir");
    dir.write("a.cagara", DOCUMENTED);
    dir.write(
        "sub/b.cagara",
        "--! The nested file.\n\
         \n\
         rows : query { a = int } = table \"s\" \"t\"\n\
         \n\
         --- The nested answer.\n\
         main = rows & select { y = .a }\n",
    );
    let out = doc(dir.path(), &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("The counting file."), "{text}");
    assert!(text.contains("The nested file."), "{text}");
    assert_eq!(
        text.matches("## `main`").count(),
        2,
        "one section per file: {text}"
    );
}

/// `--check` over a directory is the documented way to ask "what is not
/// documented yet", and the prelude is a directory of files that are all
/// documented. Before the walk this was `Is a directory`, an error for the one
/// command the manual says to run.
#[test]
fn check_reads_the_prelude_directory() {
    let out = doc(
        &repo_root(env!("CARGO_MANIFEST_DIR")).join("prelude"),
        &["--check"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).is_empty(),
        "the prelude documents every definition: {}",
        stderr(&out)
    );
}

/// `-` is stdin, so a file can be documented in a pipeline.
#[test]
fn stdin_is_accepted() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args(["doc", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn cagara");
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin.write_all(DOCUMENTED.as_bytes()).expect("write stdin");
    }
    let out = child.wait_with_output().expect("wait");
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("The counting file."), "{text}");
}
