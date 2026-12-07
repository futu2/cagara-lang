//! `cagara.toml`: the project defaults a run reads before its flags.
//!
//! The behaviour under test is the precedence and the discovery, because both
//! are invisible from the manifest itself: a flag has to win over the file, the
//! file has to be found from a subdirectory, and a file that does not parse has
//! to fail the run rather than compile for the wrong target.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A scratch directory that removes itself, so tests do not collide.
struct TempDir(tempfile::TempDir);

impl TempDir {
    fn new(tag: &str) -> Self {
        TempDir(
            tempfile::Builder::new()
                .prefix(&format!("cagara-config-{tag}-"))
                .tempdir()
                .expect("create temp dir"),
        )
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    /// Write `src` at `name`, creating parents, and return its path.
    fn write(&self, name: &str, src: &str) -> PathBuf {
        let p = self.0.path().join(name);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("parents");
        std::fs::write(&p, src).expect("write source");
        p
    }
}

/// Run the executable in `dir`, so `cagara.toml` discovery starts there.
fn cagara_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cagara"))
        .current_dir(dir)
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

/// A source whose lowering differs by target: PostgreSQL has a table-valued
/// `VALUES` constructor and ANSI does not.
const VALUES: &str = "main = values [{ id = 1 }]\n";

/// A source that reads a parameter the file does not define.
const PARAMETRIC: &str = "t : query { a = int } = table \"p\" \"t\"\n\
                          main = t & limit rows_n\n";

/// The manifest's dialect is the default; `--dialect` and `--no-config` are the
/// two ways to ask for something else.
#[test]
fn the_project_dialect_applies_when_the_flag_is_absent() {
    let dir = TempDir::new("dialect");
    dir.write("cagara.toml", "[defaults]\ndialect = \"postgres\"\n");
    dir.write("v.cagara", VALUES);

    let out = cagara_in(dir.path(), &["v.cagara"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("VALUES"),
        "the manifest's PostgreSQL: {}",
        stdout(&out)
    );

    let out = cagara_in(dir.path(), &["v.cagara", "--dialect", "ansi"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        !stdout(&out).contains("VALUES"),
        "the flag wins over the file: {}",
        stdout(&out)
    );

    let out = cagara_in(dir.path(), &["v.cagara", "--no-config"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        !stdout(&out).contains("VALUES"),
        "`--no-config` ignores the file: {}",
        stdout(&out)
    );
}

/// The search starts at the working directory and goes up: a command run in a
/// subdirectory is still the project's command.
#[test]
fn a_manifest_above_the_working_directory_is_found() {
    let dir = TempDir::new("above");
    dir.write("cagara.toml", "[defaults]\ndialect = \"postgres\"\n");
    dir.write("sub/v.cagara", VALUES);
    let sub = dir.path().join("sub");

    let out = cagara_in(&sub, &["v.cagara"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("VALUES"),
        "the parent manifest was found: {}",
        stdout(&out)
    );
}

/// A project parameter is a definition the source leaves to its caller; a
/// `--param` of the same name replaces the manifest's value.
#[test]
fn a_project_parameter_is_a_definition_the_file_reads() {
    let dir = TempDir::new("params");
    dir.write("cagara.toml", "[params]\nrows_n = 2\n");
    dir.write("q.cagara", PARAMETRIC);

    let out = cagara_in(dir.path(), &["q.cagara"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("LIMIT 2"), "{}", stdout(&out));

    let out = cagara_in(dir.path(), &["q.cagara", "--param", "rows_n=4"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("LIMIT 4"),
        "the flag wins over the manifest: {}",
        stdout(&out)
    );
}

/// A file that declares the parameter keeps its declared type: the manifest
/// supplies the value, not the definition.
#[test]
fn a_declared_parameter_keeps_its_type() {
    let dir = TempDir::new("declared");
    dir.write("cagara.toml", "[params]\nrows_n = 3\n");
    dir.write(
        "q.cagara",
        "t : query { a = int } = table \"p\" \"t\"\n\
         rows_n : int = 5\n\
         main = t & limit rows_n\n",
    );
    let out = cagara_in(dir.path(), &["q.cagara"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("LIMIT 3"), "{}", stdout(&out));

    // The type is still the file's: a value of another type is a type error, not
    // a silently retyped definition.
    let out = cagara_in(dir.path(), &["q.cagara", "--param", "rows_n=\"x\""]);
    assert!(!out.status.success(), "a string is not an int");
    assert!(stderr(&out).contains("int"), "{}", stderr(&out));
}

/// A manifest that does not parse is an error for every command that reads it,
/// and `--no-config` is the way past it.
#[test]
fn a_broken_manifest_fails_the_commands_that_read_it() {
    let dir = TempDir::new("broken");
    dir.write("cagara.toml", "[defualts]\ndialect = \"postgres\"\n");
    dir.write("v.cagara", VALUES);

    for args in [
        &["v.cagara"][..],
        &["check", "v.cagara"],
        &["build", "v.cagara"],
        &["doc", "v.cagara"],
    ] {
        let out = cagara_in(dir.path(), args);
        assert!(
            !out.status.success(),
            "{args:?} must fail on a broken manifest: {}",
            stdout(&out)
        );
        assert!(
            stderr(&out).contains("unknown field"),
            "{args:?}: {}",
            stderr(&out)
        );
    }

    let out = cagara_in(dir.path(), &["v.cagara", "--no-config"]);
    assert!(out.status.success(), "{}", stderr(&out));
}

/// A dialect the backend does not know is refused at the manifest, not treated
/// as an alias for ANSI.
#[test]
fn an_unknown_dialect_in_the_manifest_is_refused() {
    let dir = TempDir::new("dialect-bad");
    dir.write("cagara.toml", "[defaults]\ndialect = \"postgresql2\"\n");
    dir.write("v.cagara", VALUES);
    let out = cagara_in(dir.path(), &["v.cagara"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown dialect"), "{}", stderr(&out));
}

/// `build` takes both its target and its output directory from the manifest;
/// `--out` is the per-run exception.
#[test]
fn build_takes_its_dialect_and_directory_from_the_manifest() {
    let dir = TempDir::new("build");
    dir.write(
        "cagara.toml",
        "[defaults]\ndialect = \"postgres\"\n[build]\nout = \"sql\"\n",
    );
    dir.write("v.cagara", VALUES);

    let out = cagara_in(dir.path(), &["build", "v.cagara"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "", "the files are the output");
    let written = dir.path().join("sql/v.main.sql");
    let sql = std::fs::read_to_string(&written).expect("the artifact");
    assert!(sql.contains("VALUES"), "the manifest's dialect: {sql}");

    let out = cagara_in(dir.path(), &["build", "v.cagara", "--out", "other"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        dir.path().join("other/v.main.sql").is_file(),
        "`--out` wins over the manifest"
    );
}

/// A relative `[build] out` belongs to the manifest, so a command run in a
/// subdirectory still writes to the project's directory.
#[test]
fn build_from_a_subdirectory_writes_to_the_project() {
    let dir = TempDir::new("build-sub");
    dir.write("cagara.toml", "[build]\nout = \"sql\"\n");
    dir.write("sub/v.cagara", VALUES);
    let sub = dir.path().join("sub");

    let out = cagara_in(&sub, &["build", "v.cagara"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        dir.path().join("sql/v.main.sql").is_file(),
        "the manifest's directory, not the working one"
    );
}

/// `check` and `doc` see the project's parameters too: a source that reads one is
/// not reporting an unknown name to the tools that inspect it.
#[test]
fn check_and_doc_see_the_project_parameters() {
    let dir = TempDir::new("tools");
    dir.write("cagara.toml", "[params]\nrows_n = 2\n");
    dir.write("q.cagara", PARAMETRIC);

    let out = cagara_in(dir.path(), &["check", "q.cagara"]);
    assert!(
        out.status.success(),
        "check resolves the project's parameter: {}",
        stderr(&out)
    );

    let out = cagara_in(dir.path(), &["doc", "q.cagara"]);
    assert!(
        out.status.success(),
        "doc resolves the project's parameter: {}",
        stderr(&out)
    );

    // And `--no-config` is the way to see the file as it is without the project.
    let out = cagara_in(dir.path(), &["check", "q.cagara", "--no-config"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown name"), "{}", stderr(&out));
}
