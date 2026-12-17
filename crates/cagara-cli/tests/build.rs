//! `cagara build`: every root query under a path, for a build system.
//!
//! The behaviour under test is the contract a consumer relies on: which
//! definitions become artifacts, the shape of the JSON document, where `--out`
//! puts the files, and that a failure is reported where a machine looks for it.

use std::process::{Command, Output};

/// A scratch directory that removes itself, so tests do not collide.
struct TempDir(tempfile::TempDir);

impl TempDir {
    fn new(tag: &str) -> Self {
        TempDir(
            tempfile::Builder::new()
                .prefix(&format!("cagara-build-{tag}-"))
                .tempdir()
                .expect("create temp dir"),
        )
    }

    fn path(&self) -> &std::path::Path {
        self.0.path()
    }

    /// Write `src` at `name` (creating parents) and return its path.
    fn write(&self, name: &str, src: &str) -> std::path::PathBuf {
        let p = self.0.path().join(name);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("parents");
        std::fs::write(&p, src).expect("write source");
        p
    }
}

fn cagara<I, S>(args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args(args)
        .output()
        .expect("run cagara")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The JSON a `--json` run prints, parsed: the test asserts the document is a
/// document, not a stream of lines, which is what a build system has to consume.
fn document(out: &Output) -> serde_json::Value {
    serde_json::from_str(&stdout(out)).unwrap_or_else(|e| {
        panic!(
            "stdout is one JSON document ({e}):\n{}\nstderr:\n{}",
            stdout(out),
            stderr(out)
        )
    })
}

/// A file with one table, one query, and a scalar helper.
const SOURCE: &str = "t : query { a = int, b = string } = table \"s\" \"t\"\n\
                      q = t & select { x = .a }\n\
                      helper : int = 1\n";

/// Every root query is built and a scalar helper is not: `build` answers with
/// *artifacts*, and a scalar is not one.
#[test]
fn every_root_query_is_built() {
    let dir = TempDir::new("all");
    let f = dir.write("q.cagara", SOURCE);
    let out = cagara([std::ffi::OsStr::new("build"), f.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains(&format!("-- {}: t\n", f.display())), "{text}");
    assert!(text.contains(&format!("-- {}: q\n", f.display())), "{text}");
    assert!(text.contains("SELECT a, b FROM s.t;"), "{text}");
    assert!(text.contains("SELECT a AS x FROM s.t;"), "{text}");
    assert!(!text.contains("helper"), "a scalar has no SQL: {text}");
}

/// `--json` is one document for the whole run: dialect, files, queries, and the
/// diagnostics that stopped it. A consumer reads it with one parser.
#[test]
fn json_is_one_document_for_the_run() {
    let dir = TempDir::new("json");
    let f = dir.write("q.cagara", SOURCE);
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc = document(&out);
    assert_eq!(doc["version"], 1, "the document's shape is versioned");
    assert_eq!(doc["dialect"], "ansi");
    assert_eq!(doc["files"][0]["path"], f.display().to_string());
    let names: Vec<&str> = doc["files"][0]["queries"]
        .as_array()
        .expect("queries")
        .iter()
        .map(|q| q["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names, ["t", "q"], "source order, scalar omitted");
    assert_eq!(
        doc["files"][0]["queries"][1]["sql"],
        "SELECT a AS x FROM s.t;"
    );
    assert!(
        doc["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .is_empty(),
        "a clean build says so"
    );
}

/// A file that does not check contributes diagnostics and no artifacts, and the
/// run fails — but in JSON mode the document is still there for the caller.
#[test]
fn a_failing_file_reports_diagnostics_in_the_document() {
    let dir = TempDir::new("fail");
    let f = dir.write("bad.cagara", "main = nope\n");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(!out.status.success(), "a broken file fails the build");
    let doc = document(&out);
    assert!(doc["files"].as_array().expect("files").is_empty());
    let diagnostics = doc["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1, "{doc:#}");
    assert_eq!(diagnostics[0]["severity"], "error");
    // The machine-readable identity travels with the report: a caller filters
    // on this, not on the wording of the message.
    assert_eq!(diagnostics[0]["kind"], "unknown-name");
    assert_eq!(diagnostics[0]["path"], f.display().to_string());
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .expect("a message")
            .contains("unknown name `nope`"),
        "{doc:#}"
    );
}

/// A warning is reported and the build succeeds: the program compiles and means
/// what its types say.
#[test]
fn a_warning_does_not_fail_the_build() {
    let dir = TempDir::new("warn");
    let f = dir.write(
        "q.cagara",
        "t : query { a = int } = table \"p\" \"t\"\n\
         q = t & limit 20 & offset 40\n",
    );
    let out = cagara([std::ffi::OsStr::new("build"), f.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("warning:"), "{err}");
    assert!(err.contains("`limit` then `offset`"), "{err}");
    assert!(stdout(&out).contains("SELECT"), "{}", stdout(&out));
}

/// `--out` writes one file per definition, and prints nothing: the files are the
/// answer.
#[test]
fn out_writes_one_file_per_definition() {
    let dir = TempDir::new("out");
    let f = dir.write("q.cagara", SOURCE);
    let out_dir = dir.path().join("sql");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--out"),
        out_dir.as_os_str(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "", "the files are the output");
    assert_eq!(
        std::fs::read_to_string(out_dir.join("q.t.sql")).expect("t artifact"),
        "SELECT a, b FROM s.t;\n"
    );
    assert_eq!(
        std::fs::read_to_string(out_dir.join("q.q.sql")).expect("q artifact"),
        "SELECT a AS x FROM s.t;\n"
    );
    assert!(
        !out_dir.join("q.helper.sql").exists(),
        "a scalar is not an artifact"
    );
}

/// `--out --json` writes the files and prints a manifest that names them, so a
/// build system does not have to guess the naming rule.
#[test]
fn json_manifests_the_files_out_wrote() {
    let dir = TempDir::new("manifest");
    let f = dir.write("q.cagara", SOURCE);
    let out_dir = dir.path().join("sql");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--out"),
        out_dir.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc = document(&out);
    let written: Vec<&str> = doc["files"][0]["queries"]
        .as_array()
        .expect("queries")
        .iter()
        .map(|q| q["out"].as_str().expect("an out path"))
        .collect();
    assert_eq!(
        written,
        [
            out_dir.join("q.t.sql").display().to_string(),
            out_dir.join("q.q.sql").display().to_string(),
        ]
    );
    for path in written {
        assert!(std::path::Path::new(path).is_file(), "{path} was written");
    }
}

/// Two sources with the same stem would produce the same artifact name. That is
/// a hard error, and neither file is written: a build must not pick one silently.
#[test]
fn a_stem_collision_is_refused_and_writes_nothing() {
    let dir = TempDir::new("collide");
    dir.write("a/report.cagara", "main = values [{ id = 1 }]\n");
    dir.write("b/report.cagara", "main = values [{ id = 2 }]\n");
    let out_dir = dir.path().join("sql");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        dir.path().as_os_str(),
        std::ffi::OsStr::new("--out"),
        out_dir.as_os_str(),
    ]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let err = stderr(&out);
    assert!(err.contains("report.main.sql"), "{err}");
    assert!(err.contains("a/report.cagara"), "{err}");
    assert!(err.contains("b/report.cagara"), "{err}");
    assert!(
        !out_dir.join("report.main.sql").exists(),
        "a collided artifact is not written"
    );
}

/// The dialect applies to every query in the run, not just the first.
#[test]
fn the_dialect_applies_to_every_query() {
    let dir = TempDir::new("dialect");
    let f = dir.write("q.cagara", "main = values [{ id = 1 }]\n");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--dialect"),
        std::ffi::OsStr::new("postgres"),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc = document(&out);
    assert_eq!(doc["dialect"], "postgres");
    let sql = doc["files"][0]["queries"][0]["sql"].as_str().expect("sql");
    assert!(sql.contains("VALUES"), "the PostgreSQL constructor: {sql}");
}

/// A directory is every source under it, in walk order.
#[test]
fn a_directory_is_every_source_under_it() {
    let dir = TempDir::new("walk");
    dir.write("a.cagara", "main = values [{ id = 1 }]\n");
    dir.write("sub/b.cagara", "main = values [{ id = 2 }]\n");
    let out = cagara([std::ffi::OsStr::new("build"), dir.path().as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    let a = text.find("a.cagara: main").expect("the first file");
    let b = text.find("b.cagara: main").expect("the nested file");
    assert!(a < b, "walk order: {text}");
}

/// Usage errors exit 2 and say what was wrong, like every other subcommand.
#[test]
fn usage_errors_exit_2() {
    for args in [
        vec!["build"],
        vec!["build", "--nope", "q.cagara"],
        vec!["build", "--dialect", "nope", "q.cagara"],
        vec!["build", "-"],
    ] {
        let out = cagara(args.clone());
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?} must be a usage error: {}",
            stderr(&out)
        );
    }
}

/// A literal-mode build substitutes the run's values, and a bind-mode build
/// reports the parameters the host has to supply.
#[test]
fn build_carries_parameter_values_or_placeholders() {
    let dir = TempDir::new("params");
    let f = dir.write(
        "q.cagara",
        "t : query { a = int } = table \"p\" \"t\"\n\
         main = t & where (.a > (param \"min\" : int))\n",
    );

    // Literal mode.
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--param"),
        std::ffi::OsStr::new("min=5"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("(a > 5)"), "{}", stdout(&out));

    // Bind mode, text: the list is above the statement.
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--bind"),
        std::ffi::OsStr::new("--dialect"),
        std::ffi::OsStr::new("postgres"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("-- params: $1 min : int"), "{text}");
    assert!(text.contains("(a > ($1))"), "{text}");

    // Bind mode, JSON: the same list as data, and the artifact names it too.
    let out_dir = dir.path().join("sql");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        f.as_os_str(),
        std::ffi::OsStr::new("--bind"),
        std::ffi::OsStr::new("--dialect"),
        std::ffi::OsStr::new("postgres"),
        std::ffi::OsStr::new("--out"),
        out_dir.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc = document(&out);
    let queries = doc["files"][0]["queries"].as_array().expect("queries");
    let main = queries
        .iter()
        .find(|q| q["name"] == "main")
        .expect("the main query");
    assert_eq!(main["params"][0]["name"], "min");
    assert_eq!(main["params"][0]["type"], "int");
    assert_eq!(main["params"][0]["placeholder"], "$1");
    let artifact = std::fs::read_to_string(out_dir.join("q.main.sql")).expect("artifact");
    assert!(
        artifact.starts_with("-- params: $1 min : int\n"),
        "{artifact}"
    );
    assert!(artifact.contains("(a > ($1))"), "{artifact}");
}

/// Output-layer failures belong in the JSON document too: a name collision, an
/// output directory that cannot be created, or a file that cannot be written is
/// a diagnostic like any compile error, not a stderr-only line `--json` drops.
#[test]
fn json_includes_output_layer_failures() {
    let dir = TempDir::new("json-out-fail");
    dir.write("a/report.cagara", "main = values [{ id = 1 }]\n");
    dir.write("b/report.cagara", "main = values [{ id = 2 }]\n");
    let out_dir = dir.path().join("sql");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        dir.path().as_os_str(),
        std::ffi::OsStr::new("--out"),
        out_dir.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(!out.status.success(), "a collision fails the build");
    let doc = document(&out);
    let diagnostics = doc["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diagnostics.iter().any(|d| {
            d["severity"] == "error"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("wanted by"))
                && d["path"]
                    .as_str()
                    .is_some_and(|p| p.contains("report.main.sql"))
        }),
        "the collision must be in the document: {doc:#}"
    );
    assert!(!stderr(&out).contains("wanted by"), "{}", stderr(&out));
    assert!(!out_dir.join("report.main.sql").exists());

    // A file standing where the output directory should be is the other
    // output-layer failure: creating the directory fails before any write.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, "not a directory").expect("blocker");
    let source = dir.path().join("a/report.cagara");
    let out = cagara([
        std::ffi::OsStr::new("build"),
        source.as_os_str(),
        std::ffi::OsStr::new("--out"),
        blocker.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    assert!(!out.status.success(), "an unusable --out fails the build");
    let doc = document(&out);
    assert!(
        doc["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .any(|d| {
                d["severity"] == "error"
                    && d["path"] == blocker.display().to_string()
                    && d["message"].is_string()
            }),
        "{doc:#}"
    );
}
