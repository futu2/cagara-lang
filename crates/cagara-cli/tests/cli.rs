//! Behaviour of the `cagara` executable as a user sees it: what it prints on
//! stderr, and the exit code it leaves behind.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output};

/// `--types` is a report, not a validation shortcut.
///
/// A program that type-checks but cannot be erased used to print its types and
/// exit 0, so a CI job running `cagara --types` passed files that `cagara`
/// rejects. The erasure pass runs here too, and its diagnostics are reported.
#[test]
fn types_reports_what_the_erasure_pass_refuses() {
    let dir = TempDir::new("types-erasure");
    // `unnest` adds a column called `value`, and this row already has one.
    let f = dir.write(
        "q.cagara",
        "v : query { id = int, xs = list int } = table \"p\" \"v\"\n\
         main = v & update { value = \"s\" } & unnest .xs\n",
    );
    let out = cagara([f.as_os_str(), OsStr::new("--types")]);
    assert!(!out.status.success(), "--types must not pass a broken file");
    assert!(
        stderr(&out).contains("`unnest` adds a column"),
        "{}",
        stderr(&out)
    );
    // The types are still printed: they are right, and a reader fixing the
    // erasure error wants them.
    assert!(stdout(&out).contains("main : "), "{}", stdout(&out));
}

/// `--only` on a scalar definition is an error: only query definitions compile.
///
/// It used to answer with the scalar's type, which made the command's output
/// depend on what kind of definition was named. `--types` is the report for
/// types; `cagara` compiles queries.
#[test]
fn only_refuses_a_definition_that_is_not_a_query() {
    let dir = TempDir::new("only-scalar");
    let f = dir.write("q.cagara", "x : int = 42\n");
    let out = cagara([f.as_os_str(), OsStr::new("--only"), OsStr::new("x")]);
    assert!(!out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    assert!(stderr(&out).contains("is not a query"), "{}", stderr(&out));
    // `--types` is the explicit report, and still answers.
    let out = cagara([
        f.as_os_str(),
        OsStr::new("--types"),
        OsStr::new("--only"),
        OsStr::new("x"),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out).trim(), "x : int");
}

/// A scratch directory that removes itself, so tests do not collide.
struct TempDir(tempfile::TempDir);

impl TempDir {
    fn new(tag: &str) -> Self {
        TempDir(
            tempfile::Builder::new()
                .prefix(&format!("cagara-cli-test-{tag}-"))
                .tempdir()
                .expect("create temp dir"),
        )
    }

    /// Write `src` as a file and return its path.
    fn write(&self, name: &str, src: &str) -> PathBuf {
        let p = self.0.path().join(name);
        std::fs::write(&p, src).expect("write source");
        p
    }
}

fn run(path: &PathBuf) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg(path)
        .output()
        .expect("run cagara")
}

/// Run the executable with arbitrary arguments.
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

/// Run with a source file plus extra flags.
fn run_with(path: &PathBuf, extra: &[&str]) -> Output {
    let mut args: Vec<std::ffi::OsString> = vec![path.into()];
    args.extend(extra.iter().map(Into::into));
    cagara(args)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A small but complete schema, used by tests that only care about the CLI
/// surface rather than the language.
const SMALL: &str = "t : query { a = int, b = string } = table \"s\" \"t\"\n\
                     q = t & select { x = .a }\n";

/// One failing helper is reached twice — as itself and through the query that
/// uses it — so the same diagnostic used to be printed twice.
#[test]
fn a_shared_failure_is_reported_once() {
    let dir = TempDir::new("dup");
    let f = dir.write(
        "dup.cagara",
        "bad : expr ?g ?r int -> expr ?g ?r int = sql \"$0\"\n\
         t : query { a = int } = table \"s\" \"t\"\n\
         q = t & select { x = bad .a }\n",
    );
    let out = run(&f);
    let err = stderr(&out);
    let hits = err.matches("1-based").count();
    assert_eq!(hits, 1, "the same diagnostic printed {hits} times:\n{err}");
    assert!(!out.status.success(), "a failed compile must exit non-zero");
}

/// Deduplicating must not collapse two errors that differ only in position.
#[test]
fn distinct_failures_are_all_reported() {
    let dir = TempDir::new("distinct");
    let f = dir.write(
        "two.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         q1 = t & select { x = .a + \"s\" }\n\
         q2 = t & select { y = .a * \"s\" }\n",
    );
    let out = run(&f);
    let err = stderr(&out);
    assert_eq!(
        err.matches("type mismatch").count(),
        2,
        "both errors must be reported:\n{err}"
    );
    assert!(err.contains(":2:") && err.contains(":3:"), "{err}");
}

/// A failing helper with no user is still reported, once.
#[test]
fn an_unused_failing_definition_is_reported_once() {
    let dir = TempDir::new("unused");
    let f = dir.write(
        "unused.cagara",
        "bad : expr ?g ?r int -> expr ?g ?r int = sql \"$0\"\n",
    );
    let out = run(&f);
    let err = stderr(&out);
    assert_eq!(err.matches("1-based").count(), 1, "{err}");
    assert!(!out.status.success(), "{err}");
}

/// A lone `offset` must compile to SQL the target engine accepts: SQLite
/// rejects a bare OFFSET, so the "no limit" has to be spelled out.
#[test]
fn offset_without_limit_is_spelled_per_dialect() {
    let dir = TempDir::new("offset");
    let f = dir.write(
        "off.cagara",
        "t : query { id = int } = table \"public\" \"t\"\n\
         q = t & order [asc .id] & offset 5\n",
    );
    let sql = |dialect: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_cagara"))
            .args([f.as_os_str(), "--only".as_ref(), "q".as_ref()])
            .arg("--dialect")
            .arg(dialect)
            .output()
            .expect("run cagara");
        assert!(
            out.status.success(),
            "{dialect}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let sqlite = sql("sqlite");
    assert!(
        sqlite.contains("LIMIT -1 OFFSET 5"),
        "SQLite needs `LIMIT -1` with a lone OFFSET: {sqlite}"
    );
    let tsql = sql("tsql");
    assert!(
        tsql.contains("OFFSET 5 ROWS FETCH NEXT"),
        "T-SQL needs a FETCH with OFFSET: {tsql}"
    );
}

// ── output modes ──────────────────────────────────────────────────────────

/// A scalar `main` used to compile cleanly and print nothing. It is now an
/// error: a file's entry point is a query. A library is still allowed to have no
/// `main` at all.
#[test]
fn main_must_be_a_query() {
    let dir = TempDir::new("main-scalar");
    let f = dir.write("scalar.cagara", "main = 1\n");
    let out = run(&f);
    let err = stderr(&out);
    assert!(!out.status.success(), "scalar main must fail:\n{err}");
    assert!(
        err.contains("`main` must be a query") && err.contains("int"),
        "{err}"
    );
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));

    // A library without `main` remains a normal outcome.
    let lib = dir.write("lib.cagara", "q = 1\n");
    let out = run(&lib);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
}

/// `--types` prints one `name : type` line per root definition.
#[test]
fn types_prints_inferred_types() {
    let dir = TempDir::new("types");
    let f = dir.write("t.cagara", SMALL);
    let out = run_with(&f, &["--types"]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("q : query { x = int }"), "{text}");
    assert!(text.contains("t : query { a = int, b = string }"), "{text}");
}

/// `--types --only DEF` prints just that definition.
#[test]
fn types_only_selects_one_definition() {
    let dir = TempDir::new("types-only");
    let f = dir.write("t.cagara", SMALL);
    let out = run_with(&f, &["--types", "--only", "q"]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("q : query { x = int }"), "{text}");
    assert!(
        !text.contains("t : query"),
        "only `q` was asked for: {text}"
    );
}

/// A `--only` naming nothing is an error, not a silent success.
#[test]
fn only_with_no_match_fails() {
    let dir = TempDir::new("only-missing");
    let f = dir.write("t.cagara", SMALL);
    let out = run_with(&f, &["--types", "--only", "nope"]);
    assert!(!out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("no definition named `nope`"),
        "{}",
        stderr(&out)
    );
    // Without `--types`, the message names queries specifically.
    let out = run_with(&f, &["--only", "nope"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("no query definition named `nope`"),
        "{}",
        stderr(&out)
    );
}

/// `--only` picks one query out of several.
#[test]
fn only_prints_one_query() {
    let dir = TempDir::new("only");
    let f = dir.write(
        "t.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         one = t & select { x = .a }\n\
         two = t & select { y = .a }\n",
    );
    let out = run_with(&f, &["--only", "two"]);
    let text = stdout(&out);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(text.contains("-- two"), "{text}");
    assert!(!text.contains("-- one"), "{text}");
}

/// `--pretty` lays the statement out over several lines.
#[test]
fn pretty_formats_the_sql() {
    let dir = TempDir::new("pretty");
    let f = dir.write("t.cagara", SMALL);
    let plain = stdout(&run_with(&f, &["--only", "q"]));
    let pretty = stdout(&run_with(&f, &["--only", "q", "--pretty"]));
    assert!(pretty.lines().count() > plain.lines().count(), "{pretty}");
    assert!(pretty.contains("SELECT"), "{pretty}");
}

/// Each query is printed under a `-- name` header and ends with a semicolon.
#[test]
fn queries_are_labelled_and_terminated() {
    let dir = TempDir::new("labels");
    let f = dir.write("t.cagara", SMALL);
    let text = stdout(&run_with(&f, &["--only", "q"]));
    assert!(text.starts_with("-- q\n"), "{text}");
    assert!(text.trim_end().ends_with(';'), "{text}");
}

/// A file is compiled for its `main`, not for every definition in it.
///
/// Helpers are not answers: printing them buried the one statement the file
/// was written for, and made reading a module of table declarations dump its
/// whole schema.
#[test]
fn only_main_is_printed() {
    let dir = TempDir::new("mainonly");
    let f = dir.write(
        "t.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         helper = t & select { x = .a }\n\
         main = t & select { y = .a }\n",
    );
    let text = stdout(&run(&f));
    assert!(text.contains("-- main"), "{text}");
    assert!(text.contains("AS y"), "{text}");
    assert!(
        !text.contains("-- helper") && !text.contains("AS x"),
        "a helper was printed as an answer: {text}"
    );
}

/// A file with no `main` is a library, so it compiles and prints nothing —
/// and, being a successful compile, says so with exit code 0.
#[test]
fn a_file_without_main_prints_nothing_and_succeeds() {
    let dir = TempDir::new("nomain");
    let f = dir.write(
        "lib.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         helper = t & select { x = .a }\n",
    );
    let out = run(&f);
    assert_eq!(stdout(&out), "", "a library printed SQL");
    assert_eq!(stderr(&out), "", "silence is not a diagnostic");
    assert!(out.status.success(), "a library is not a failure");
}

/// Printing nothing must not mean checking nothing: a broken helper in a
/// library is still a broken file, and a silently-green build would hide it.
#[test]
fn a_broken_helper_is_reported_even_when_nothing_is_printed() {
    let dir = TempDir::new("brokenlib");
    let f = dir.write(
        "lib.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         broken = t & select { .nonexistent }\n",
    );
    let out = run(&f);
    let err = stderr(&out);
    assert_eq!(stdout(&out), "", "nothing to print, so nothing printed");
    assert!(
        err.contains("nonexistent"),
        "the error was swallowed: {err}"
    );
    assert!(!out.status.success(), "a broken library must exit non-zero");
}

/// `--only` still reads one helper, which is how a definition that is not the
/// entry point is inspected.
#[test]
fn only_reads_a_definition_that_is_not_main() {
    let dir = TempDir::new("onlyhelper");
    let f = dir.write(
        "t.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         helper = t & select { x = .a }\n\
         main = t & select { y = .a }\n",
    );
    let text = stdout(&run_with(&f, &["--only", "helper"]));
    assert!(
        text.contains("-- helper") && text.contains("AS x"),
        "{text}"
    );
    assert!(!text.contains("AS y"), "{text}");
}

// ── dialects ──────────────────────────────────────────────────────────────

/// Dialect names are validated up front, with a non-zero exit.
#[test]
fn an_unknown_dialect_is_a_usage_error() {
    let dir = TempDir::new("dialect");
    let f = dir.write("t.cagara", SMALL);
    let out = run_with(&f, &["--dialect", "nope"]);
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("unknown dialect `nope`"), "{err}");
}

/// A dialect switch reaches the emitted SQL.
#[test]
fn the_dialect_changes_the_sql() {
    let dir = TempDir::new("dialect-use");
    let f = dir.write(
        "t.cagara",
        "t : query { a = int, b = string } = table \"s\" \"t\"\n\
         q = t & select { s = .b ++ \"x\" }\n",
    );
    let ansi = stdout(&run_with(&f, &["--only", "q"]));
    let mysql = stdout(&run_with(&f, &["--only", "q", "--dialect", "mysql"]));
    let tsql = stdout(&run_with(&f, &["--only", "q", "--dialect", "tsql"]));
    assert!(ansi.contains("||"), "ANSI concatenates with `||`: {ansi}");
    assert!(mysql.contains("CONCAT"), "MySQL needs CONCAT: {mysql}");
    assert!(tsql.contains("CONCAT"), "T-SQL needs CONCAT: {tsql}");
}

// ── usage and errors ──────────────────────────────────────────────────────

/// A missing file, and a bad flag, are usage errors (exit code 2), while a
/// file that exists but does not check is a compile failure (exit code 1).
#[test]
fn usage_errors_exit_2_and_compile_errors_exit_1() {
    let dir = TempDir::new("exit-codes");
    let missing = dir.0.path().join("does-not-exist.cagara");
    let out = cagara([&missing]);
    assert!(!out.status.success());
    assert!(!stderr(&out).is_empty(), "expected a diagnostic");

    let bad = dir.write("bad.cagara", "q = t & select { x = .a }\n");
    let out = run(&bad);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));

    let out = cagara([OsStr::new("--nope")]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("Usage: cagara"), "{}", stderr(&out));

    let out = cagara::<[&OsStr; 0], &OsStr>([]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

/// `--help` prints usage on stdout and succeeds.
#[test]
fn help_succeeds_on_stdout() {
    let out = cagara(["--help"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("Usage: cagara"), "{}", stdout(&out));
}

/// `--dialect` without a value is a usage error rather than a hang or panic.
#[test]
fn a_flag_missing_its_value_is_rejected() {
    let dir = TempDir::new("missing-value");
    let f = dir.write("t.cagara", SMALL);
    for flag in ["--dialect", "--only"] {
        let out = run_with(&f, &[flag]);
        assert_eq!(out.status.code(), Some(2), "{flag}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("a value is required"),
            "{flag}: {}",
            stderr(&out)
        );
    }
}

// ── `cagara fmt` ──────────────────────────────────────────────────────────

/// `fmt` rewrites a file in place and leaves it formatted (idempotent).
#[test]
fn fmt_rewrites_in_place_and_is_idempotent() {
    let dir = TempDir::new("fmt");
    let f = dir.write(
        "t.cagara",
        "q   =   t &    select{x=.a}\nt : query{a=int} = table \"s\" \"t\"\n",
    );
    let out = cagara([OsStr::new("fmt"), f.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let once = std::fs::read_to_string(&f).unwrap();
    let out = cagara([OsStr::new("fmt"), f.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        once,
        std::fs::read_to_string(&f).unwrap(),
        "fmt is not idempotent"
    );
    assert!(!once.contains("select{x=.a}"), "still unformatted: {once}");
}

#[cfg(windows)]
#[test]
fn fmt_preserves_the_original_when_replacement_is_denied() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = TempDir::new("fmt-replace");
    let original = "main   =   1\n";
    let path = dir.write("locked.cagara", original);
    const FILE_SHARE_READ: u32 = 1;
    let _reader = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .unwrap();
    let output = cagara([OsStr::new("fmt"), path.as_os_str()]);
    assert!(!output.status.success());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    assert_eq!(std::fs::read_dir(dir.0.path()).unwrap().count(), 1);
}

/// `fmt` on a directory formats the sources under it, as `check` reads them.
///
/// `cagara fmt examples/` used to fail with `Is a directory (os error 21)` while
/// `cagara check examples/` walked the same tree — two commands disagreeing about what
/// a path is, with no reason behind it. Both use one walk now.
#[test]
fn fmt_walks_a_directory() {
    let dir = TempDir::new("fmt-dir");
    let top = dir.write("a.cagara", "q=1\n");
    std::fs::create_dir_all(dir.0.path().join("sub")).expect("mkdir");
    let nested = dir.0.path().join("sub/b.cagara");
    std::fs::write(&nested, "x=2\n").expect("write");
    // A file that is not a source is left alone, not read as one.
    let other = dir.write("notes.txt", "not cagara\n");

    let out = cagara([OsStr::new("fmt"), dir.0.path().as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    for (path, want) in [(&top, "q = 1\n"), (&nested, "x = 2\n")] {
        assert_eq!(
            std::fs::read_to_string(path).expect("read"),
            want,
            "{} was not formatted",
            path.display()
        );
    }
    assert_eq!(
        std::fs::read_to_string(&other).expect("read"),
        "not cagara\n",
        "a non-source file was rewritten"
    );

    // `--check` sees the whole tree too: a directory that is already formatted passes.
    let out = cagara([
        OsStr::new("fmt"),
        OsStr::new("--check"),
        dir.0.path().as_os_str(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    // And one unformatted file anywhere under it fails the run.
    std::fs::write(&nested, "x=3\n").expect("write");
    let out = cagara([
        OsStr::new("fmt"),
        OsStr::new("--check"),
        dir.0.path().as_os_str(),
    ]);
    assert!(!out.status.success(), "an unformatted file under the tree");
    // `--check` lists the files that need formatting on stdout, so a hook can pipe
    // them into `fmt`.
    assert!(
        stdout(&out).contains("b.cagara"),
        "the failing file is named: {}",
        stdout(&out)
    );
}

/// A directory with no sources under it says so and is not an error.
///
/// A tree that has been cleaned, or one whose sources live elsewhere, is a normal
/// thing to point at. Silence would leave the reader wondering whether it ran.
#[test]
fn fmt_says_when_a_directory_has_no_sources() {
    let dir = TempDir::new("fmt-empty");
    std::fs::create_dir_all(dir.0.path().join("nothing")).expect("mkdir");
    let out = cagara([OsStr::new("fmt"), dir.0.path().join("nothing").as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("no `.cagara` files"),
        "says so: {}",
        stderr(&out)
    );
}

/// `fmt --check` reports an unformatted file and fails, without rewriting it.
#[test]
fn fmt_check_reports_without_rewriting() {
    let dir = TempDir::new("fmt-check");
    let src = "q   =   t\n";
    let f = dir.write("t.cagara", src);
    let out = cagara([OsStr::new("fmt"), OsStr::new("--check"), f.as_os_str()]);
    assert!(!out.status.success(), "{}", stderr(&out));
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        src,
        "file was rewritten"
    );

    // An already-formatted file passes.
    let f2 = dir.write("ok.cagara", "q = t\n");
    let out = cagara([OsStr::new("fmt"), OsStr::new("--check"), f2.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
}

/// `fmt` on a file with a syntax error reports it and leaves the file alone.
#[test]
fn fmt_leaves_an_unparseable_file_unchanged() {
    let dir = TempDir::new("fmt-bad");
    let src = "q = t & select {\n";
    let f = dir.write("t.cagara", src);
    let out = cagara([OsStr::new("fmt"), f.as_os_str()]);
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(stderr(&out).contains("error"), "{}", stderr(&out));
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        src,
        "file was rewritten"
    );
}

/// `fmt -` reads stdin and writes the formatted text to stdout.
#[test]
fn fmt_reads_stdin_and_writes_stdout() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args(["fmt", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn cagara fmt -");
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin.write_all(b"q   =   t\n").expect("write stdin");
    }
    let out = child.wait_with_output().expect("wait");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "q = t\n");
}

/// `fmt` with no files is a usage error.
#[test]
fn fmt_without_files_is_a_usage_error() {
    let out = cagara([OsStr::new("fmt")]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("required arguments"),
        "{}",
        stderr(&out)
    );
}

/// `--version` and `-V` print the version and nothing else, from any
/// subcommand position, since it is the only information flag there is.
#[test]
fn version_is_printed_for_both_spellings() {
    let expected = format!("cagara {}\n", env!("CARGO_PKG_VERSION"));
    for args in [vec!["--version"], vec!["-V"], vec!["fmt", "--version"]] {
        let out = cagara(args.iter().copied());
        assert!(out.status.success(), "{}", stderr(&out));
        assert_eq!(stdout(&out), expected, "for {args:?}");
        assert!(stderr(&out).is_empty(), "{}", stderr(&out));
    }
}

/// `cagara -` compiles stdin, so a query can come from a pipe.
#[test]
fn compile_reads_stdin() {
    let src = "t : query { a = int } = table \"s\" \"t\"\nmain = t & select { x = .a }\n";
    let mut child = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn cagara -");
    {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(src.as_bytes())
            .expect("write stdin");
    }
    let out = child.wait_with_output().expect("wait");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("SELECT"), "{}", stdout(&out));
}

/// An error in stdin text names `<stdin>`, not a path that does not exist.
#[test]
fn stdin_errors_are_reported_against_stdin() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn cagara -");
    {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(b"main = nope\n")
            .expect("write stdin");
    }
    let out = child.wait_with_output().expect("wait");
    assert!(!out.status.success(), "a failed compile must exit non-zero");
    let err = stderr(&out);
    assert!(err.contains("<stdin>:"), "{err}");
    assert!(!err.contains("No such file"), "{err}");
}

/// A missing file is one line, without a `1:1` pointing at a line that does
/// not exist.
#[test]
fn a_missing_file_has_no_position() {
    let dir = TempDir::new("missing");
    let missing = dir.0.path().join("absent.cagara");
    let out = run(&missing);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("cannot read file"), "{err}");
    assert!(!err.contains(":1:1"), "a missing file has no line: {err}");
}

/// Diagnostics name the file the way the user typed it, not the canonical
/// absolute path the workspace loaded it as.
#[test]
fn diagnostics_use_the_path_as_typed() {
    let dir = TempDir::new("rebase");
    let f = dir.write(
        "rel.cagara",
        "t : query { a = int } = table \"s\" \"t\"\nmain = t & where (.nope > 1)\n",
    );
    // Run from the temp directory and name the file relatively.
    let out = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg("rel.cagara")
        .current_dir(dir.0.path())
        .output()
        .expect("run cagara");
    let err = stderr(&out);
    assert!(err.contains("rel.cagara:"), "{err}");
    let abs = f.canonicalize().expect("canonical");
    assert!(
        !err.contains(&abs.display().to_string()),
        "the absolute path leaked into a diagnostic: {err}"
    );
}

/// A UTF-8 BOM is transport metadata: compile it, and preserve it when
/// formatting so a Windows file does not silently change encoding.
#[test]
fn bom_input_compiles_and_is_preserved_by_fmt() {
    let dir = TempDir::new("bom");
    let f = dir.write(
        "bom.cagara",
        "\u{feff}t : query { a = int } = table \"s\" \"t\"\nmain=t\n",
    );
    let out = run(&f);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("SELECT a FROM s.t;"),
        "{}",
        stdout(&out)
    );

    let out = cagara([OsStr::new("fmt"), f.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = std::fs::read_to_string(&f).expect("read formatted file");
    assert!(
        text.starts_with('\u{feff}'),
        "fmt dropped the BOM: {text:?}"
    );
    assert!(text.contains("main = t"), "fmt did not format: {text:?}");
}

/// `cagara lsp --help` explains the subcommand instead of rejecting the flag.
#[test]
fn lsp_help_succeeds() {
    for flag in ["--help", "-h"] {
        let out = cagara(["lsp", flag]);
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(stdout(&out).contains("cagara lsp"), "{}", stdout(&out));
        assert!(stderr(&out).is_empty(), "{}", stderr(&out));
    }
}

/// `--list` prints every root query, and `--arg` applies a definition to
/// literals — both are ways to read a file of many definitions.
///
/// `--arg` needs no compiler support: it builds one more definition,
/// `__cagara_args = <selected> <literal> …`, and compiles that, so a wrong
/// argument type is reported by the ordinary checker and the output is labelled
/// with the definition the user asked for, not the wrapper.
#[test]
fn list_prints_every_query_and_arg_applies_literals() {
    let dir = TempDir::new("list-arg");
    let path = dir.write(
        "q.cagara",
        "t : query { id = int, d = date } = table \"s\" \"t\"\n\
         a = t & where (.id > 1)\n\
         b = t & select { .id }\n",
    );
    let out = run_with(&path, &["--list"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("-- a\n"), "{text}");
    assert!(text.contains("-- b\n"), "{text}");
    assert!(text.contains("WHERE (id > 1)"), "{text}");

    // A definition applied to a literal: a string literal widens to `date`.
    let path = dir.write(
        "since.cagara",
        "t : query { id = int, d = date } = table \"s\" \"t\"\n\
         since = (day : date) => t & where (.d >= day)\n",
    );
    let out = run_with(&path, &["--only", "since", "--arg", "2024-01-01"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.starts_with("-- since\n"), "{text}");
    assert!(text.contains("(d >= '2024-01-01')"), "{text}");

    // A number stays a number, and `main` may itself be the function.
    let path = dir.write(
        "n.cagara",
        "t : query { id = int } = table \"s\" \"t\"\n\
         main = (n : int) => t & where (.id > n)\n",
    );
    let out = run_with(&path, &["--arg", "5"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).contains("(id > 5)"), "{}", stdout(&out));

    // A value the definition cannot take fails like any other call.
    let out = run_with(&path, &["--arg", "2024-01-01"]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(!stderr(&out).is_empty(), "expected a diagnostic");
}

/// `--only alias.name` reads a definition out of an imported module, and asks
/// for `--arg` when that definition is a function.
///
/// Both go through the same one-line wrapper (`__cagara_args = <name> …`), so
/// an unknown module member is the ordinary "module `s` has no definition"
/// error rather than a CLI-specific one.
#[test]
fn only_reaches_into_an_imported_module() {
    let dir = TempDir::new("only-import");
    std::fs::create_dir_all(dir.0.path().join("lib")).expect("lib dir");
    dir.write(
        "lib/s.cagara",
        "users : query { id = int, name = string } = table \"p\" \"u\"\n\
         byId = (i : int) => users & where (.id == i)\n",
    );
    let path = dir.write(
        "top.cagara",
        "import \"lib/s.cagara\" as s\nmain = s.users\n",
    );

    let out = run_with(&path, &["--only", "s.byId", "--arg", "3"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.starts_with("-- s.byId\n"), "{text}");
    assert!(text.contains("WHERE (id = 3)"), "{text}");

    // A function with no arguments supplied says what to do.
    let out = run_with(&path, &["--only", "s.byId"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("is a function of 1 argument(s)") && stderr(&out).contains("--arg"),
        "{}",
        stderr(&out)
    );

    // An unknown member is the ordinary module error.
    let out = run_with(&path, &["--only", "s.nope"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("has no definition `nope`"),
        "{}",
        stderr(&out)
    );

    // `--types` labels the result with the name that was asked for.
    let out = run_with(&path, &["--only", "s.byId", "--types"]);
    let text = stdout(&out);
    assert!(text.starts_with("s.byId : "), "{text}");
}

/// `cagara check` answers "is this tree sound", one file per run, and says so
/// in a machine-readable form with `--json`.
///
/// `check` reports the fix a diagnostic knows, in both forms.
///
/// The suggestion is data on the diagnostic (`Diag::suggestions`), which is what
/// lets a consumer that is not the language server — a hook, a script reading
/// `--json` — act on it instead of re-deriving it from the message.
#[test]
fn check_reports_the_fix_a_diagnostic_knows() {
    let dir = TempDir::new("check-fix");
    dir.write("main.cagara", "import \"q.cagara\" as lib\nmain = lib.q\n");
    dir.write(
        "q.cagara",
        "t : query { s = maybe string } = table \"s\" \"t\"\n\
         q = t & select { x = upper .s }\n",
    );
    let out = cagara([
        std::ffi::OsString::from("check"),
        std::ffi::OsString::from("--json"),
        dir.0.path().into(),
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let json = stdout(&out);
    assert!(json.contains("\"fixes\":["), "{json}");
    // The fix belongs to the imported file, and its text must come from that
    // file: reading the root module's text would show the wrong span or none.
    let imported: Vec<_> = json
        .lines()
        .filter(|line| line.contains("type mismatch"))
        .collect();
    assert!(!imported.is_empty(), "{json}");
    for line in &imported {
        assert!(line.contains("Use `??"), "{json}");
        // The stream is JSON, so the quotes in the rewrite arrive escaped.
        assert!(line.contains(r#".s → (.s ?? \"\")"#), "{json}");
    }
}

/// `check` reports what the *compiler* rejects, not only what the checker does.
///
/// The two are different questions. A set operation whose sides have the same columns
/// in different orders type-checks — row unification matches by name — and cannot be
/// lowered, because a set operation is positional in SQL. `check` reported nothing and
/// `cagara --only` refused to compile the same file: a pre-commit hook passing on
/// something the compiler rejects, which is the one thing a checker must not do.
#[test]
fn check_reports_a_lowering_error() {
    let dir = TempDir::new("check-lowering");
    // A `distinct` after an `order` on an expression the projection dropped. The
    // checker accepts it — every stage is well typed — and the *SQL* lowering refuses
    // it, with a message telling the author what to write instead. `cagara --only`
    // reported it and `cagara check` did not.
    let f = dir.write(
        "t.cagara",
        "t : query { id = int, name = string } = table \"m\" \"t\"\n\
         bad = t & order [asc (.id + 1)] & select {.id} & distinct\n",
    );
    // `check`, not the compile mode: `run` runs `cagara <path>`, which is the SQL
    // path and would refuse the file anyway. The assertion that matters is that the
    // *checker* mode does too.
    let out = cagara([
        std::ffi::OsString::from("check"),
        f.clone().into_os_string(),
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(
        stderr(&out).contains("cannot follow an `order`"),
        "{}",
        stderr(&out)
    );
    // And the compile path agrees, which is the point.
    let sql = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg(&f)
        .args(["--only", "bad"])
        .output()
        .expect("run cagara");
    assert!(!sql.status.success(), "{}", stdout(&sql));
}

/// `& limit -1` explains the precedence instead of leaking a function type.
///
/// `-` binds tighter than `&`, so `limit -1` is `limit - 1` — subtracting from the
/// `limit` *function*. The diagnostic used to be
/// `type mismatch: expected expr ?a b, found expr ?a int -> query ?a -> query ?a`, which
/// names neither the operator nor the fix.
#[test]
fn a_negative_stage_argument_explains_the_precedence() {
    let dir = TempDir::new("negative-arg");
    for stage in ["limit", "offset"] {
        let f = dir.write(
            "t.cagara",
            &format!("t : query {{ id = int }} = table \"m\" \"t\"\nq = t & {stage} -1\n"),
        );
        let out = Command::new(env!("CARGO_BIN_EXE_cagara"))
            .arg(&f)
            .args(["--only", "q"])
            .output()
            .expect("run cagara");
        assert!(!out.status.success(), "{stage}: should fail");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains(&format!("`{stage} -1` reads as `{stage} - 1`")),
            "{stage}: {err}"
        );
        assert!(
            err.contains(&format!("Write `{stage} (-1)`")),
            "{stage} names the fix: {err}"
        );
        assert!(
            !err.contains("expr ?g ?a b"),
            "{stage}: no leaked type: {err}"
        );
    }
    // The parenthesised spelling gets the stage's own refusal, which is about the
    // value rather than about parsing.
    let f = dir.write(
        "p.cagara",
        "t : query { id = int } = table \"m\" \"t\"\nq = t & limit (-1)\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg(&f)
        .args(["--only", "q"])
        .output()
        .expect("run cagara");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("non-negative count"), "{err}");
    assert!(!err.contains("binds tighter than `&`"), "{err}");
}

/// A lowering refusal names a line and column, not `0:0`.
///
/// The refusal comes from `cagara-sql`, whose `Rel` is built bottom-up — only
/// `Rel::At` remembers where a stage was written. Before this, `check` printed
/// `file.cagara:0:0: error: …`, which puts the diagnostic at the top of the file: a
/// pre-commit hook's output was unusable and an editor would underline the wrong line.
#[test]
fn a_lowering_error_names_a_position() {
    let dir = TempDir::new("check-lowering-position");
    let f = dir.write(
        "t.cagara",
        "t : query { id = int, name = string } = table \"m\" \"t\"\n\
         q = t & order [asc (.id + 1)] & select {.id} & distinct\n",
    );
    let out = cagara([
        std::ffi::OsString::from("check"),
        f.clone().into_os_string(),
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let err = stderr(&out);
    // `file:line:col:` with a line that is not zero.
    let at = err
        .split(':')
        .nth(1)
        .unwrap_or_else(|| panic!("no position in {err}"))
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("line is not a number: {err}"));
    assert_eq!(at, 2, "the refusal is on line 2: {err}");
    assert!(!err.contains(":0:0:"), "not the top of the file: {err}");

    // The SQL mode reports the same position.
    let sql = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg(&f)
        .args(["--only", "q"])
        .output()
        .expect("run cagara");
    assert!(!sql.status.success(), "{}", stdout(&sql));
    let serr = String::from_utf8_lossy(&sql.stderr);
    assert!(
        serr.contains(":2:"),
        "the SQL mode names the line too: {serr}"
    );
}

/// A file with no query — a table declaration or a bare helper — still checks.
///
/// `check` is documented as checking a file as a *library*, so a directory of table
/// declarations is reportable without one of them being `main`. Reporting the
/// compiler's diagnostics must not turn "this file has no entry point" into an error,
/// or the mode becomes unusable for the thing it exists for.
#[test]
fn check_accepts_a_library_with_no_entry_point() {
    let dir = TempDir::new("check-library");
    dir.write(
        "table.cagara",
        "t : query { id = int } = table \"m\" \"t\"\n",
    );
    dir.write("helper.cagara", "helper = .x > 1\n");
    let out = cagara([std::ffi::OsString::from("check"), dir.0.path().into()]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).is_empty(), "{}", stderr(&out));
}

/// A diagnostic reached through two workspaces is reported once.
///
/// `check .` opens a workspace per file, and a file that imports another sees that
/// file's diagnostics too. So an error in `lib.cagara` arrives once from
/// `main.cagara`'s workspace and again from `lib.cagara`'s own, with the same path,
/// position and message — and the report listed it twice, which makes a build
/// system counting errors count two. The key is the whole rendered diagnostic,
/// because two different problems can share a position: a `select` field with two
/// bad columns reports one error per column.
#[test]
fn check_reports_an_imported_error_once() {
    let dir = TempDir::new("check-import-dedupe");
    dir.write(
        "lib.cagara",
        "t : query { id = int } = table \"s\" \"t\"\nq = t & select { .nope }\n",
    );
    dir.write(
        "main.cagara",
        "import \"lib.cagara\"\nm : query { id = int } = table \"s\" \"t\"\nr = m & select { .id }\n",
    );
    let out = cagara([std::ffi::OsString::from("check"), dir.0.path().into()]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let err = stderr(&out);
    assert_eq!(
        err.matches("no column `nope`").count(),
        1,
        "reported once, not once per workspace: {err}"
    );
    // The same in JSON, which is what a consumer parses.
    let out = cagara([
        std::ffi::OsString::from("check"),
        std::ffi::OsString::from("--json"),
        dir.0.path().into(),
    ]);
    let text = stdout(&out);
    assert_eq!(text.lines().count(), 1, "one JSON object, not two: {text}");
}

/// It checks each file as a *library*, so a directory of table declarations is
/// reportable without one of them being `main`. Exit codes distinguish "found a
/// diagnostic" (1) from "you called me wrong" (2), which is what a hook needs.
#[test]

fn check_reports_a_whole_tree() {
    let dir = TempDir::new("check-tree");
    dir.write(
        "good.cagara",
        "t : query { id = int } = table \"s\" \"t\"\nq = t & select { .id }\n",
    );
    std::fs::create_dir_all(dir.0.path().join("sub")).expect("sub dir");
    dir.write(
        "sub/bad.cagara",
        "t : query { id = int } = table \"s\" \"t\"\nq = t & select { .nope }\n",
    );
    // A dot directory is an artifact or a cache, not part of the tree.
    std::fs::create_dir_all(dir.0.path().join(".cache")).expect("cache dir");
    dir.write(".cache/ignored.cagara", "q = .nope\n");

    let out = cagara([std::ffi::OsString::from("check"), dir.0.path().into()]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let err = stderr(&out);
    // The column is reported at the field that names it, not at the `select`
    // keyword: the stage's span is a place the reader got right.
    assert!(err.contains("bad.cagara:2:18: error:"), "{err}");
    assert!(err.contains("no column `nope`"), "{err}");
    assert!(
        !err.contains("ignored.cagara"),
        "dot dirs are skipped: {err}"
    );

    // JSON: one object per line, with the words a consumer needs.
    let out = cagara([
        std::ffi::OsString::from("check"),
        std::ffi::OsString::from("--json"),
        dir.0.path().into(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    let line = lines[0];
    assert!(line.starts_with('{') && line.ends_with('}'), "{line}");
    assert!(line.contains("\"severity\":\"error\""), "{line}");
    // The kind is the machine-readable identity; the message is wording.
    assert!(line.contains("\"kind\":\"unknown-column\""), "{line}");
    assert!(
        line.contains("\"line\":2") && line.contains("\"column\":18"),
        "{line}"
    );
    assert!(line.contains("no column `nope`"), "{line}");

    // A clean file exits 0 and says nothing.
    let out = cagara([
        std::ffi::OsString::from("check"),
        dir.0.path().join("good.cagara").into_os_string(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).is_empty() && stderr(&out).is_empty());
}

/// `--param NAME=VALUE` supplies a value for a `(param "NAME" : t)` use.
///
/// The type is the source's ascription, so the flag carries only the value; a
/// value that does not fit is reported against the flag, at the use it supplies.
#[test]
fn param_supplies_the_value_a_typed_use_expects() {
    let dir = TempDir::new("param-values");
    let path = dir.write(
        "q.cagara",
        "orders : query { id = int, amount = float, created_at = date } = table \"s\" \"o\"\n\
         main =\n\
         \x20 orders\n\
         \x20 & where (.created_at >= (param \"since\" : date))\n\
         \x20 & where (.amount > (param \"floor_amount\" : float))\n",
    );

    // Without the flags the uses have no values: the run says which one.
    let out = run(&path);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("parameter `since` has no value"), "{err}");
    assert!(err.contains("--param since=VALUE"), "{err}");

    // The value is written as the literal the declared type needs.
    let out = run_with(
        &path,
        &[
            "--param",
            "since=2024-01-01",
            "--param",
            "floor_amount=10.5",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("(created_at >= '2024-01-01')"), "{text}");
    assert!(text.contains("(amount > 10.5)"), "{text}");

    // A value that does not fit is reported against the flag, not as an SQL
    // surprise.
    let out = run_with(
        &path,
        &["--param", "since=2024-01-01", "--param", "floor_amount=ten"],
    );
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("`--param floor_amount=ten`"), "{err}");
    assert!(err.contains("not a `float`"), "{err}");

    // A malformed flag is a usage error, exit 2.
    let out = run_with(&path, &["--param", "since"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("--param name=value"),
        "{}",
        stderr(&out)
    );
    let out = run_with(&path, &["--param", "1x=2"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

/// A `param` whose type the context cannot supply needs the ascription.
///
/// The primitive is `string -> ?a`; the checker leaves `?a` open when nothing
/// constrains it, so the compiler refuses the use rather than guessing a type for
/// a value the host or the flag will supply.
#[test]
fn a_param_needs_a_type_the_compiler_can_see() {
    let dir = TempDir::new("param-untyped");
    let path = dir.write("q.cagara", "p = param \"x\"\nmain = values [{ a = p }]\n");
    let out = run_with(&path, &["--param", "x=5"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("needs a type the compiler can see"),
        "{}",
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("(param \"x\" : t)"),
        "{}",
        stderr(&out)
    );
}

/// One name takes one type: the host supplies one value, so two uses that
/// disagree would be a query no value could satisfy.
#[test]
fn one_param_name_takes_one_type() {
    let dir = TempDir::new("param-types");
    let path = dir.write(
        "q.cagara",
        "t : query { a = int } = table \"p\" \"t\"\n\
         main = t & select { i = (param \"x\" : int), s = (param \"x\" : string) }\n",
    );
    let out = run_with(&path, &["--param", "x=5"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("parameter `x` is used as `int`"), "{err}");
    assert!(err.contains("and as `string`"), "{err}");
}

/// Two values for one `--param` name are a usage error.
#[test]
fn a_repeated_param_is_a_usage_error() {
    let dir = TempDir::new("param-repeat");
    let path = dir.write(
        "q.cagara",
        "t : query { a = int } = table \"s\" \"t\"\n\
         main = t & where (.a > (param \"n\" : int))\n",
    );
    let out = run_with(&path, &["--param", "n=1", "--param", "n=2"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("is given more than once"),
        "{}",
        stderr(&out)
    );
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
}

/// `--bind` emits the target's placeholder instead of the value, and reports the
/// host's side above the statement.
#[test]
fn bind_emits_placeholders_and_lists_the_parameters() {
    let dir = TempDir::new("bind");
    let path = dir.write(
        "q.cagara",
        "t : query { a = int, b = int } = table \"p\" \"t\"\n\
         main =\n\
         \x20 t\n\
         \x20 & where (.a > (param \"min\" : int))\n\
         \x20 & where (.b < (param \"max\" : int))\n\
         \x20 & where (.a != (param \"min\" : int))\n",
    );
    let out = run_with(&path, &["--bind", "--dialect", "postgres"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("-- params: $1 min : int, $2 max : int"),
        "{text}"
    );
    assert!(text.contains("(a > ($1))"), "{text}");
    assert!(text.contains("(b < ($2))"), "{text}");
    // One name used twice is one parameter.
    assert!(text.matches("min").count() >= 1, "{text}");
    assert!(!text.contains("$3"), "one name, one placeholder: {text}");

    // A target with only positional `?` placeholders refuses rather than
    // renumbering silently.
    let out = run_with(&path, &["--bind", "--dialect", "mysql"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("only positional `?` placeholders"),
        "{}",
        stderr(&out)
    );

    // The optimizer may remove or move a placeholder, so the pair is refused.
    let out = run_with(&path, &["--bind", "--optimize", "--dialect", "postgres"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("cannot be combined with `--optimize`"),
        "{}",
        stderr(&out)
    );
}

/// `--bind` carries types literal mode cannot spell: a list is not a value a
/// flag can write, but a host can bind one.
#[test]
fn bind_carries_a_value_a_literal_cannot_spell() {
    let dir = TempDir::new("bind-list");
    let path = dir.write(
        "q.cagara",
        "t : query { a = int } = table \"p\" \"t\"\n\
         main = t & select { a = .a, xs = (param \"xs\" : list int) }\n",
    );
    let out = run_with(&path, &["--param", "xs=1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("cannot take a command-line value"),
        "{}",
        stderr(&out)
    );
    let out = run_with(&path, &["--bind", "--dialect", "postgres"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).contains("$1 AS xs"), "{}", stdout(&out));
}

/// `--types` reports types, so it needs no parameter values.
#[test]
fn types_needs_no_parameter_values() {
    let dir = TempDir::new("types-param");
    let path = dir.write(
        "q.cagara",
        "t : query { a = int } = table \"p\" \"t\"\n\
         main = t & where (.a > (param \"min\" : int))\n",
    );
    let out = run_with(&path, &["--types"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("main : query { a = int }"),
        "{}",
        stdout(&out)
    );
}

/// A partially applied helper used as `main` names the arguments still missing.
///
/// The type of a wide table is hundreds of characters, and three unresolved
/// overloads on top of it; the old message was that whole type and nothing
/// about the mistake. `main = f x` where `f` takes two arguments is "still takes
/// one argument", which is the sentence a reader can act on.
#[test]
fn a_partially_applied_main_names_the_missing_arguments() {
    let dir = TempDir::new("main-partial");
    let one = dir.write("one.cagara", "dates = a => b => 1\nmain = dates 1\n");
    let out = run(&one);
    let err = stderr(&out);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("`main` must be a query"), "{err}");
    assert!(err.contains("still takes 1 argument"), "{err}");
    assert!(err.len() < 400, "the message must stay one sentence: {err}");

    // The plural is not cosmetic: a curried helper can be short by two.
    let two = dir.write("two.cagara", "triple = a => b => c => 1\nmain = triple 1\n");
    let out = run(&two);
    let err = stderr(&out);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("still takes 2 arguments"), "{err}");
}

/// `--param` is not a request to call `main`: a library stays a library.
#[test]
fn param_alone_does_not_turn_a_library_into_a_program() {
    let dir = TempDir::new("param-only");
    let library = dir.write("lib.cagara", "x : int = 42\n");
    let out = run_with(&library, &["--param", "n=1"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));

    let scalar = dir.write("scalar.cagara", "main : int = 42\n");
    let out = run_with(&scalar, &["--param", "n=1"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("`main` must be a query"),
        "{}",
        stderr(&out)
    );
}

/// A BOM is transport metadata, including for a file that declares parameters.
#[test]
fn a_bom_file_compiles_with_parameter_values() {
    let dir = TempDir::new("param-bom");
    let path = dir.write(
        "q.cagara",
        "\u{feff}t : query { a = int } = table \"s\" \"t\"\n\
         main = t & limit (param \"n\" : int)\n",
    );
    let out = run_with(&path, &["--param", "n=2"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).contains("LIMIT 2"), "{}", stdout(&out));
}

/// An unreadable directory fails the walk instead of passing an empty one.
///
/// The `ignore` walk's errors were all discarded, so `cagara check dir/` reported
/// success for a tree it never read — the one answer a pre-commit gate must not
/// give.
#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_not_a_clean_check() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("check-locked");
    let locked = dir.0.path().join("locked");
    std::fs::create_dir_all(&locked).expect("locked dir");
    std::fs::write(locked.join("bad.cagara"), "main = nope\n").expect("write");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    // Running as root can read it regardless; the assertion would be meaningless.
    if std::fs::read_dir(&locked).is_ok() {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        return;
    }
    let out = cagara([std::ffi::OsString::from("check"), locked.clone().into()]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).to_lowercase().contains("permission denied"),
        "{}",
        stderr(&out)
    );
}

/// A closed stdout keeps the exit status the command computed.
///
/// `BrokenPipe` was mapped to success in `main`, so `cagara fmt --check . | head`
/// and `cagara check --json . | grep` exited 0 even when they had found a
/// failure — a CI pipeline reported a clean tree.
#[test]
fn a_broken_pipe_keeps_the_failure_status() {
    use std::process::Stdio;
    let dir = TempDir::new("broken-pipe");
    let path = dir.write("unformatted.cagara", "q   = 1\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args(["fmt", "--check"])
        .arg(&path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    // Close the reader while the child may still be writing.
    drop(child.stdout.take());
    let status = child.wait().expect("wait");
    assert_eq!(
        status.code(),
        Some(1),
        "the unformatted file is still a failure"
    );

    let broken = dir.write("broken.cagara", "main = nope\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args([
            OsStr::new("check"),
            OsStr::new("--json"),
            broken.as_os_str(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    drop(child.stdout.take());
    let status = child.wait().expect("wait");
    assert_eq!(status.code(), Some(1), "the diagnostic is still a failure");
}

/// A failed stderr write is not an internal compiler error.
///
/// `eprintln!` panics on a write error, so a full or closed stderr turned an
/// ordinary diagnostic into exit 101 and a panic message nobody could see.
#[cfg(target_os = "linux")]
#[test]
fn a_full_stderr_does_not_panic() {
    use std::process::Stdio;
    let dir = TempDir::new("dev-full");
    let path = dir.write("broken.cagara", "main = nope\n");
    let full = std::fs::File::create("/dev/full").expect("/dev/full");
    let status = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg(&path)
        .stdout(Stdio::null())
        .stderr(Stdio::from(full))
        .status()
        .expect("run");
    assert_eq!(status.code(), Some(1), "a diagnostic with nowhere to go");
}

/// The editor and the command line report the same thing, in the same place.
///
/// Both read `compile_diagnostics`, but the two paths differ after it: the CLI
/// prints 1-based line and column and the server converts byte offsets to
/// UTF-16 positions. A test where the two agree is the only thing that keeps a
/// column off-by-one or a dropped diagnostic from reaching users twice — once
/// in CI and once under the cursor, saying different things.
#[test]
fn the_editor_and_the_command_line_agree() {
    let dir = TempDir::new("parity");
    // A non-BMP character before the errors makes a byte column and a UTF-16
    // column differ, which is exactly the case the conversion can get wrong.
    let src = "t : query { id = int, name = string } = table \"s\" \"t\"\n\
               o : query { id = int, user_id = int } = table \"s\" \"o\"\n\n\
               -- 🎉🎉\n\
               a = t & select { .nope }\n\
               b = t & select { x = upper .id }\n\
               c = t & select { .id } & where (.id)\n\
               -- A join whose inputs share `id`: a warning, and both paths must\n\
               -- report it with the same severity and position.\n\
               d = t & innerJoin o (.<id == .>user_id)\n";
    let path = dir.write("p.cagara", src);

    // What the command line says.
    let out = cagara([
        std::ffi::OsString::from("check"),
        std::ffi::OsString::from("--json"),
        path.clone().into_os_string(),
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let mut from_cli: Vec<(u32, u32, String, String)> = stdout(&out)
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).expect("one JSON object");
            (
                v["line"].as_u64().expect("line") as u32,
                v["column"].as_u64().expect("column") as u32,
                v["severity"].as_str().expect("severity").to_string(),
                v["message"].as_str().expect("message").to_string(),
            )
        })
        .collect();
    from_cli.sort();

    // What the editor is told.
    let ws = cagara_hir::workspace::Workspace::open(&path);
    let mut from_lsp: Vec<(u32, u32, String, String)> =
        cagara_lsp::analysis::diagnostics_with(&ws, cagara_sql::Dialect::Ansi)
            .into_iter()
            .map(|report| {
                // 0-based line and UTF-16 column, which is what the protocol counts.
                (
                    report.range.start.line + 1,
                    report.range.start.character + 1,
                    report.severity.as_str().to_string(),
                    report.message,
                )
            })
            .collect();
    from_lsp.sort();

    assert_eq!(
        from_lsp, from_cli,
        "the two must report the same diagnostics"
    );
    assert_eq!(from_cli.len(), 3, "{from_cli:?}");
    // Every one is an error: a join whose inputs share a column is no longer a
    // warning, because the column is renamed rather than dropped, so there is
    // nothing to warn about.
    assert!(
        from_cli.iter().all(|(_, _, level, _)| level == "error"),
        "{from_cli:?}"
    );
    // The emoji line is why the columns are converted at all: a byte column
    // would be one higher than a UTF-16 column after `# 🎉🎉`.
    assert!(
        from_cli
            .iter()
            .all(|(line, _, _, _)| (5..=10).contains(line)),
        "{from_cli:?}"
    );
}

/// A join whose inputs share a column renames the right one.
///
/// It used to keep the left column and *drop* the right one, with a warning. That
/// made the right column unreachable — `.<x`/`.>x` name the inputs only inside
/// the predicate — so `.id` silently meant the left one, and the warning did not
/// prevent the wrong answer. `right_id` is the column now, and the query says so.
#[test]
fn a_shared_join_column_is_renamed_and_usable() {
    let dir = TempDir::new("join-rename");
    let path = dir.write(
        "q.cagara",
        "users : query { id = int, name = string } = table \"s\" \"u\"\n\
         orders : query { id = int, user_id = int, amount = float } = table \"s\" \"o\"\n\
         main = users & innerJoin orders (.<id == .>user_id)\n\
           & select { .id, .name, .right_id, .amount }\n",
    );
    let out = cagara([path.into_os_string()]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // No warning: nothing was lost.
    assert!(stderr(&out).is_empty(), "{}", stderr(&out));
    let sql = stdout(&out);
    assert!(sql.contains("t2.id AS right_id"), "{sql}");
    assert!(sql.contains("t1.id"), "{sql}");
}

/// A template's type hole is filled with the type **each use** chose.
///
/// `castAs` writes `$b`, naming the result variable `?b`. Only the use site's
/// expected type decides that variable, and the hole is substituted with the
/// instantiated type's SQL spelling — so two uses at two types emit two
/// different casts. That is what makes a hole a piece of *typing* rather than a
/// name for one fixed spelling.
#[test]
fn a_type_hole_follows_the_type_each_use_chose() {
    let dir = TempDir::new("type-hole");
    let path = dir.write(
        "q.cagara",
        "castAs : expr col ?r ?a -> expr col ?r ?b = sql \"CAST($1 AS $b)\"\n\
         t : query { id = int } = table \"s\" \"t\"\n\
         main : query { id = int, n = int, d = date } = t & select { id = .id, n = castAs .id, d = castAs .id }\n",
    );
    let out = run(&path);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let sql = stdout(&out);
    assert!(sql.contains("CAST(id AS BIGINT)"), "{sql}");
    assert!(sql.contains("CAST(id AS DATE)"), "{sql}");
}

/// A type hole names a *value* variable; a row variable has no SQL spelling.
#[test]
fn a_type_hole_must_name_a_value_variable() {
    let dir = TempDir::new("type-hole-row");
    let path = dir.write(
        "q.cagara",
        "f : expr col ?r int -> expr col ?r int = sql \"CAGARA_X($1, $r)\"\n\
         t : query { id = int } = table \"s\" \"t\"\n\
         main : query { id = int, x = int } = t & select { id = .id, x = f .id }\n",
    );
    let out = run(&path);
    assert_ne!(out.status.code(), Some(0));
    let err = stderr(&out);
    assert!(err.contains("is a row variable"), "{err}");
    assert!(err.contains("must be a value type"), "{err}");
}

/// A type hole that names no variable of the signature is a definition error,
/// and the message lists the variables the signature does have.
#[test]
fn an_unknown_type_hole_names_the_signature_variables() {
    let dir = TempDir::new("type-hole-unknown");
    let path = dir.write(
        "q.cagara",
        "f : expr col ?r int -> expr col ?r int = sql \"CAGARA_X($1, $nope)\"\n\
         t : query { id = int } = table \"s\" \"t\"\n\
         main : query { id = int, x = int } = t & select { id = .id, x = f .id }\n",
    );
    let out = run(&path);
    assert_ne!(out.status.code(), Some(0));
    let err = stderr(&out);
    assert!(err.contains("`$nope` is not a type variable"), "{err}");
    assert!(err.contains("its variables are r"), "{err}");
}

/// A decimal average needs its input scale in the SQL, and gets it from the
/// type through a hole — not from a string the normalizer recognises.
#[test]
fn a_decimal_average_takes_its_scale_from_the_type_hole() {
    let dir = TempDir::new("type-hole-decimal-avg");
    let path = dir.write(
        "q.cagara",
        "t : query { id = int, amount = decimal 12 2 } = table \"s\" \"t\"\n\
         main : query { id = int, a = maybe (decimal 38 2) } = t & agg { id = group .id, a = avg .amount }\n",
    );
    let out = cagara([
        path.into_os_string(),
        OsStr::new("--dialect").into(),
        OsStr::new("postgres").into(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).contains("DECIMAL(38, 2)"), "{}", stdout(&out));
}

/// `nothing` is a **literal of the language**, not a prelude name.
///
/// The normalizer used to recognise NULL by matching a prelude template's text
/// (`sql "NULL"`). A literal is spelled by the grammar, so the value exists with
/// no prelude at all, and the compiler never has to read a library's body to
/// know that a term is NULL.
#[test]
fn nothing_is_a_literal_that_needs_no_prelude() {
    let dir = TempDir::new("nothing-literal");
    let path = dir.write(
        "q.cagara",
        "-- no prelude\nn : expr ?g ?r (maybe int) = nothing\n",
    );
    let out = run(&path);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));

    // And the prelude no longer defines it, so `doc --prelude` does not list it.
    let doc = cagara([OsStr::new("doc"), OsStr::new("--prelude")]);
    assert_eq!(doc.status.code(), Some(0), "{}", stderr(&doc));
    assert!(
        !stdout(&doc).contains("## `nothing`"),
        "`nothing` is a literal, not a prelude definition"
    );
}

/// A definition cannot shadow a literal: `nothing` in a body is the NULL
/// literal, whether or not a definition of that name exists.
#[test]
fn a_literal_name_cannot_be_shadowed_by_a_definition() {
    let dir = TempDir::new("nothing-shadow");
    let path = dir.write(
        "q.cagara",
        "users : query { id = int } = table \"s\" \"users\"\nnothing = 1\nmain = users & select { .id, n = nothing }\n",
    );
    let out = run(&path);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // The projection is SQL NULL, not the definition's `1`.
    assert!(stdout(&out).contains("NULL AS n"), "{}", stdout(&out));
}

#[test]
fn require_present_narrows_a_nullable_column_and_filters_null_rows() {
    let dir = TempDir::new("present");
    let schema = "people : query { email = maybe string, phone = maybe string, id = int } = \
                  table \"app\" \"people\"\n";
    let compile =
        |body: &str| run(&dir.write("main.cagara", &format!("{schema}main = people & {body}\n")));

    let good = compile("requirePresent .email & select { email = upper .email, .phone }");
    assert!(good.status.success(), "{}", stderr(&good));
    let sql = stdout(&good);
    // The column is filtered *and* kept: the predicate is a `WHERE`, not a
    // projection, so the row still has every column it had.
    assert!(sql.contains("email IS NOT NULL"), "{sql}");
    assert!(sql.contains("UPPER(email)"), "{sql}");
    assert!(sql.contains("phone"), "{sql}");

    // Named once and reused — the stage is an ordinary value.
    let reused = run(&dir.write(
        "main.cagara",
        &format!("{schema}keep = requirePresent .email\nmain = people & keep & select {{ .id }}\n"),
    ));
    assert!(reused.status.success(), "{}", stderr(&reused));

    for body in [
        // Not nullable: nothing to refine.
        "requirePresent .id",
        // Not there.
        "requirePresent .missing",
        // Not a direct column reference: the label has no source.
        "requirePresent (upper \"email\")",
        "requirePresent nothing",
        // The refinement is what makes this legal, so without it the same
        // projection is still refused.
        "select { email = upper .email }",
    ] {
        let bad = compile(&format!("{body} & select {{ .id }}"));
        assert_eq!(bad.status.code(), Some(1), "{body}: {}", stderr(&bad));
    }
}

#[test]
fn lookup_join_is_a_left_join_alias_and_composes_with_require_present() {
    let dir = TempDir::new("lookup");
    let src = "customers : query { id = int } = table \"main\" \"customers\"\n\
               orders : query { customer_id = int } = table \"main\" \"orders\"\n\
               summary = orders & agg { customer = group .customer_id, n = count }\n\
               kept = customers & lookupJoin summary (.<id == .>customer)\n\
               matched = kept & requirePresent .n & select { .id, .n }\n\
               all = kept & select { .id, .n }\n";
    let path = dir.write("main.cagara", src);
    // `--only` picks one definition and prints just its SQL: the two queries
    // differ by the null filter, so comparing them means reading them apart.
    let only = |name: &str| {
        let out = cagara([path.as_os_str(), "--only".as_ref(), name.as_ref()]);
        assert!(out.status.success(), "{}", stderr(&out));
        stdout(&out)
    };
    let matched = only("matched");
    assert!(matched.contains("LEFT JOIN"), "{matched}");
    // `lookupJoin` keeps unmatched rows, so the right side is nullable — and
    // `requirePresent` is what drops those rows where the pipeline wants a match.
    assert!(matched.contains("IS NOT NULL"), "{matched}");
    let all = only("all");
    assert!(all.contains("LEFT JOIN"), "{all}");
    assert!(!all.contains("IS NOT NULL"), "{all}");
}

/// An **annotated** alias of a join has to behave like the join it names.
///
/// This is the shape `lookupJoin` is written in — a `joinOverlay ?r (mapValue …)`
/// result type over `leftJoin` — and the annotation used to leave the output row
/// a neutral term, so the stage after it read `query { id = ?a, n = ?b }` and the
/// generated SQL lost its columns.
#[test]
fn an_annotated_join_alias_keeps_its_output_row_usable() {
    let dir = TempDir::new("join-alias");
    let src = "a : query { id = int } = table \"main\" \"a\"\n\
               b : query { k = int, n = int } = table \"main\" \"b\"\n\
               lj : query ?s -> expr col (join ?r ?s) bool -> query ?r \
                    -> query (joinOverlay ?r (mapValue (AsNullable) ?s)) = leftJoin\n\
               q = a & lj b (.<id == .>k) & select { .id, .n }\n";
    let path = dir.write("main.cagara", src);
    let out = cagara([path.as_os_str(), "--only".as_ref(), "q".as_ref()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let sql = stdout(&out);
    assert!(sql.contains("LEFT JOIN"), "{sql}");
    // `select` must have produced real columns from the join's row: an
    // unreduced row would have printed `?a`/`?b` here instead.
    assert!(sql.contains("t1.id"), "{sql}");
    assert!(sql.contains("t2.n"), "{sql}");
}

/// A data reader embeds its file's rows in the SQL, as `values` does.
#[test]
fn a_data_file_is_embedded_in_the_sql() {
    let dir = TempDir::new("data-reader");
    std::fs::create_dir_all(dir.0.path().join("data")).unwrap();
    std::fs::write(
        dir.0.path().join("data/ids.csv"),
        "cino\n170290003760669\n170290003710224\n",
    )
    .unwrap();
    let f = dir.write(
        "q.cagara",
        "ids = values (csv \"data/ids.csv\")\nmain = ids & select { .cino }\n",
    );
    let out = cagara([f.as_os_str()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let sql = stdout(&out);
    assert!(sql.contains("170290003760669"), "{sql}");
    assert!(sql.contains("170290003710224"), "{sql}");
    assert!(sql.contains("AS cino"), "{sql}");
}

/// A file the reader cannot read is a diagnostic at the call, with the path
/// that was actually tried.
#[test]
fn a_missing_data_file_fails_with_the_resolved_path() {
    let dir = TempDir::new("data-missing");
    let f = dir.write(
        "q.cagara",
        "ids = values (csv \"data/nope.csv\")\nmain = ids\n",
    );
    let out = cagara([f.as_os_str()]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let message = stderr(&out);
    assert!(message.contains("cannot read csv data file"), "{message}");
    assert!(message.contains("data/nope.csv"), "{message}");
    assert!(message.contains("resolved to"), "{message}");
}

/// A report's column counts characters, not bytes.
///
/// `Diag::col` is a byte offset because the language server slices the text
/// with it, and `check` used to copy that number into its own output. A line
/// with one multi-byte character before the caret then reported a column one
/// past where `cagara file.cagara` draws its caret — the same diagnostic, two
/// answers, and neither matched `docs/DIAGNOSTICS.md`'s "one-based character
/// column" for the byte one.
#[test]
fn the_check_report_counts_character_columns() {
    let dir = TempDir::new("columns");
    let f = dir.write(
        "q.cagara",
        "users : query { id = int } = table \"s\" \"u\"\n\
         qé = users & where (.nope > 1)\n",
    );
    let out = cagara([OsStr::new("check"), OsStr::new("--json"), f.as_os_str()]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let report = stdout(&out);
    let line = report.lines().next().expect("one report");
    let v: serde_json::Value = serde_json::from_str(line).expect("one JSON object");
    assert_eq!(v["line"], 2, "{line}");
    // `é` is two bytes and one character: the byte column is 22, the character
    // column 21, and 21 is what `cagara file.cagara` reports.
    assert_eq!(v["column"], 21, "{line}");
    assert!(
        v["message"].as_str().unwrap_or("").contains("nope"),
        "{line}"
    );
}

/// `--arg` values become Cagara literals, not raw source text.
///
/// A negative number has to be parenthesized (otherwise `f -1` is `f - 1`);
/// a float spelling Rust accepts but Cagara does not (`1e5`) is canonicalized;
/// a non-finite number and a line break are passed as strings, or refused.
#[test]
fn arg_values_are_written_as_cagara_literals() {
    let dir = TempDir::new("arg-literals");
    let f = dir.write(
        "q.cagara",
        "i : int -> int = x => x\n\
         fl : float -> float = x => x\n\
         s : string -> string = x => x\n",
    );
    for (name, value, shown) in [
        ("i", "-5", "int"),
        ("fl", "1e5", "float"),
        ("fl", "1.", "float"),
        ("s", "NaN", "string"),
        ("s", "inf", "string"),
        ("s", "a\nb", "string"),
        ("s", "--version", "string"),
    ] {
        let out = run_with(&f, &["--only", name, "--arg", value, "--types"]);
        assert!(out.status.success(), "{name} {value:?}: {}", stderr(&out));
        assert!(
            stdout(&out).contains(&format!("{name} : {shown}")),
            "{name} {value:?}: {}",
            stdout(&out)
        );
    }
    // A value carrying a carriage return cannot be spelled in a source string.
    let out = run_with(&f, &["--only", "s", "--arg", "a\rb", "--types"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

/// `--only` names a definition, not an arbitrary expression spliced into the
/// generated wrapper.
#[test]
fn only_accepts_definition_names_only() {
    let dir = TempDir::new("only-expression");
    let f = dir.write("q.cagara", "main = values [{ x = 1 }]\n");
    let out = run_with(&f, &["--only", "values [{ x = 1.0 }]", "--types"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("not a definition name"),
        "{}",
        stderr(&out)
    );
}

/// A float parameter is emitted as a finite, canonical SQL number; NaN and
/// infinity are refused against the flag rather than reaching the statement.
#[test]
fn float_params_are_canonical_and_finite() {
    let dir = TempDir::new("float-param");
    let f = dir.write(
        "q.cagara",
        "t : query { x = float } = table \"s\" \"t\"\n\
         main = t & where (.x < (param \"p\" : float))\n",
    );
    let out = run_with(&f, &["--param", "p=1e5"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("100000.0"), "{}", stdout(&out));

    for bad in ["NaN", "inf", "1e400"] {
        let out = run_with(&f, &["--param", &format!("p={bad}")]);
        assert_eq!(out.status.code(), Some(1), "{bad}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("not a finite `float`"),
            "{bad}: {}",
            stderr(&out)
        );
    }
}

/// The completion subcommand prints a script for the named shell.
#[test]
fn completions_write_a_script() {
    let out = cagara([OsStr::new("completions"), OsStr::new("bash")]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("_cagara"), "{}", stdout(&out));
}
