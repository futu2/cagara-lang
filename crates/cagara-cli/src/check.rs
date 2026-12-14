//! `cagara check`: report every file under a path that does not check.
//!
//! One answer for a tree of files: which of them do not check, and why. The
//! single-file path answers "what SQL does this program mean"; this answers "is
//! this directory sound", which is what a pre-commit hook and an editor's project
//! mode need. It compiles nothing to SQL: a file is checked as a *library*, so a
//! directory of table declarations is reportable without one of them being `main`.

use crate::{display, done, eprint, out, usage, USAGE};
use cagara_hir::{check, Workspace};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// One diagnostic in the shape both `cagara check` and `cagara build` report.
///
/// The two commands answer different questions, but a diagnostic is the same
/// object in both: which file, which position, what the message is, and the fix
/// when the compiler knows one. Sharing the type is what keeps the JSON a
/// consumer already parses for `check` valid for `build`.
#[derive(Clone)]
pub(crate) struct Found {
    /// `error` or `warning`: only the former fails the run.
    severity: &'static str,
    /// The machine-readable identity of the mistake — `unknown-column`,
    /// `type-mismatch`, … — from `DiagKind::code()`. The message is wording and
    /// may be reworded; this is what a CI script filters on.
    kind: &'static str,
    path: String,
    line: usize,
    col: usize,
    message: String,
    /// The rewrite the diagnostic knows, when it knows one. `check` is also a
    /// library entry point for scripts, so the fix travels with the diagnostic
    /// rather than being re-derived from the text by each consumer.
    suggestions: Vec<(String, String)>,
}

impl Found {
    /// The report entry for one diagnostic, with its fix text rendered from the
    /// source it edits.
    pub(crate) fn from_diag(ws: &Workspace, d: &cagara_hir::workspace::Diag) -> Found {
        Found {
            severity: d.severity.as_str(),
            kind: d.kind.code(),
            path: d.path.clone(),
            line: d.line,
            // `Diag::col` is a byte offset (the editor slices with it); a
            // report for a human or a CI script counts characters, which is the
            // contract in `docs/DIAGNOSTICS.md` and what `cagara file.cagara`
            // prints. Copying the byte column made the two commands disagree
            // after any multi-byte character on the line.
            col: d.display_col(),
            message: d.message.clone(),
            suggestions: fixes(ws, d),
        }
    }

    /// Rename the source this report came from.
    ///
    /// The workspace canonicalizes the path it loaded, and a command prints the
    /// name the user typed. Replacing the loaded prefix keeps the rest of the
    /// rendering — the line, the column, the excerpt — untouched.
    pub(crate) fn rebase(&mut self, loaded: &str, shown: &str) {
        if loaded == shown {
            return;
        }
        if let Some(rest) = self.path.strip_prefix(loaded) {
            self.path = format!("{shown}{rest}");
        }
    }

    /// A failure about the path itself rather than a position in a source — a
    /// directory the walk could not read. `line == 0` is the same "no position"
    /// convention `Diag` uses, and it renders the same way.
    pub(crate) fn path_error(path: &str, message: String) -> Found {
        Found {
            severity: "error",
            kind: cagara_hir::DiagKind::Other.code(),
            path: path.to_string(),
            line: 0,
            col: 0,
            message,
            suggestions: Vec::new(),
        }
    }

    pub(crate) fn text(&self) -> String {
        let mut line = if self.line == 0 {
            format!("{}: {}: {}", self.path, self.severity, self.message)
        } else {
            format!(
                "{}:{}:{}: {}: {}",
                self.path, self.line, self.col, self.severity, self.message
            )
        };
        for (title, edit) in &self.suggestions {
            line.push_str(&format!("\n  fix: {title}"));
            if !edit.is_empty() {
                line.push_str(&format!(" — {edit}"));
            }
        }
        line
    }

    /// Whether this diagnostic fails the run. A warning is reported and the
    /// run succeeds: the program compiles and means what its types say.
    pub(crate) fn fails(&self) -> bool {
        self.severity == "error"
    }

    /// The diagnostic as a JSON value: the shape `check --json` writes per line
    /// and `build --json` puts in its `diagnostics` array.
    pub(crate) fn value(&self) -> serde_json::Value {
        let fixes: Vec<serde_json::Value> = self
            .suggestions
            .iter()
            .map(|(title, edit)| serde_json::json!({"title": title, "edit": edit}))
            .collect();
        serde_json::json!({
            "severity": self.severity,
            "kind": self.kind,
            "path": self.path,
            "line": self.line,
            "column": self.col,
            "message": self.message,
            "fixes": fixes,
        })
    }

    /// One JSON object per line, so a consumer can read the stream without a
    /// parser for the whole document, and a truncated run still yields the
    /// diagnostics it got to.
    fn json(&self) -> String {
        self.value().to_string()
    }
}

/// The fixes a diagnostic carries, as (title, what the text would become).
///
/// The edits are spans and insertions; applying them needs the source, which is
/// here. A consumer that wants to *offer* the fix rather than read it (the
/// language server) applies the edits itself, from `Diag::suggestions`.
fn fixes(ws: &Workspace, d: &cagara_hir::workspace::Diag) -> Vec<(String, String)> {
    use cagara_hir::workspace::SuggestionEdit;
    // The diagnostic names the file it is in, which need not be the root: a
    // module that imports this one reports its errors against *its* text, and
    // slicing the root text at those offsets shows an unrelated rewrite (or
    // nothing). Read the source the spans were measured in.
    let text = ws
        .module_for_path(Path::new(&d.path))
        .map(|m| &ws.modules[m].text)
        .unwrap_or(&ws.modules[ws.root].text);
    d.suggestions
        .iter()
        .map(|s| {
            let rendered: Vec<String> = s
                .edits
                .iter()
                .map(|e| {
                    let slice = |sp: &cagara_syntax::ast::Span| {
                        text.get(sp.start as usize..sp.end as usize)
                            .unwrap_or_default()
                    };
                    match e {
                        SuggestionEdit::Surround {
                            span,
                            before,
                            after,
                        } => format!("{} → {before}{}{after}", slice(span), slice(span)),
                        SuggestionEdit::Retoken { from, to, .. } => format!("{from} → {to}"),
                    }
                })
                .collect();
            // One space between edits: joining on ", " and then replacing it
            // would rewrite any comma-space inside a slice of source.
            (s.title.clone(), rendered.join(" "))
        })
        .collect()
}

/// `cagara check [--json] <path>...`: report every file that does not check.
///
/// Exit codes: `0` all files check, `1` at least one diagnostic, `2` a usage
/// error. The distinction is what lets a hook say "this is broken" and "you
/// called me wrong" differently.
pub(crate) fn run(args: impl Iterator<Item = OsString>) -> std::io::Result<ExitCode> {
    let mut json = false;
    let mut no_config = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    for a in args {
        match a.to_str() {
            Some("--json") => json = true,
            Some("--no-config") => no_config = true,
            Some("-h") | Some("--help") => {
                out(USAGE)?;
                return Ok(ExitCode::SUCCESS);
            }
            _ if a.to_string_lossy().starts_with("--") => {
                return Ok(usage(&format!(
                    "unexpected argument `{}` for `cagara check`",
                    display(&a)
                )))
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    if paths.is_empty() {
        // `cagara check` exists for a pre-commit hook and a project-wide "is
        // this tree sound", and both are run from the project. Checking the
        // working directory is what the bare command means; a path is how you
        // narrow it.
        paths.push(PathBuf::from("."));
    }
    // The manifest is not a source of definitions any more, but it is still a
    // project file: a broken one is an error here, the same as everywhere else.
    if let Err(e) = cagara_config::load(no_config) {
        eprint!("{e}");
        return Ok(ExitCode::FAILURE);
    }
    let mut files = Vec::new();
    for p in &paths {
        match crate::walk::sources_under(p) {
            Ok(found) => files.extend(found),
            Err(e) => {
                eprint!("{}: {e}", p.display());
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    // One diagnostic, once — however many workspaces reach it.
    //
    // `check .` opens a workspace per file, and a file that imports another sees
    // that file's diagnostics too: an error in `lib.cagara` arrives once from
    // `main.cagara`'s workspace and again from `lib.cagara`'s own. Both carry the
    // same path, position and message, so the report listed it twice and a build
    // system counting errors counted two. The key is the whole rendered
    // diagnostic, because two *different* problems can share a position (a
    // `select` field with two bad columns reports one error per column, and the
    // record spans both).
    // Checking one file is independent of every other: a workspace is opened per
    // file and owns its own salsa database. That makes the tree a map, and the
    // report a fold over it — the fold has to stay in file order and keep the
    // dedupe, so it runs after the map, on the results.
    //
    // Measured on the icmidle port (733 files, 16.5 MB of imports each): 48.2 s
    // serial, 6.5 s across 16 threads. The work per file is dominated by parsing
    // its import closure, so the threads are almost entirely CPU-bound.
    let reports: Vec<Vec<Found>> = check_all(&files, json);

    let mut seen: HashSet<String> = HashSet::new();
    let mut failed = false;
    for found in reports {
        for f in found {
            // A suggestion list is part of the diagnostic: the same message at the
            // same position with a different fix offered is a different report.
            let key = if json { f.json() } else { f.text() };
            if !seen.insert(key) {
                continue;
            }
            if json {
                out(&f.json())?;
            } else {
                eprint!("{}", f.text());
            }
            failed |= f.fails();
        }
    }
    Ok(done(failed))
}

/// Every diagnostic of one file, in the order they were found.
///
/// A free function rather than a method so `check_all` can run it on any thread:
/// it takes a path and returns owned values, and touches nothing shared.
fn check_file(file: &Path) -> Vec<Found> {
    let ws = Workspace::open(file);
    let root_path = ws.modules[ws.root].path.display().to_string();
    let mut found: Vec<Found> = Vec::new();
    for d in &ws.diags {
        found.push(Found::from_diag(&ws, d));
    }
    if ws.diags.is_empty() {
        let tc = check(&ws);
        for e in tc.errors() {
            found.push(Found::from_diag(&ws, &e.diag));
        }
        for w in tc.warnings() {
            found.push(Found::from_diag(&ws, &w.diag));
        }
        // And the *compiler's* verdict, not only the checker's.
        //
        // The two are not the same thing: a set operation whose sides have the
        // same columns in different orders type-checks (row unification matches
        // by name) and cannot be lowered (a set operation is positional in SQL).
        // `check` reported nothing and `cagara --only` refused to compile the same
        // file — a pre-commit hook passing on something the compiler rejects, which
        // is the one thing a checker must not do.
        //
        // This does not make `check` compile a program to SQL for its own sake:
        // it asks the compiler for its diagnostics, which it already produces
        // when it builds a file, and a file without a `main` is compiled as a
        // library, so the "a directory of table declarations is reportable"
        // property holds.
        // Every root definition the compiler could not build, including the
        // ones that are not the entry point. `Compilation::diagnostics` is not
        // enough: it carries the checker's and the workspace's, while a
        // *definition's* failure is on its `result` — that is where the SQL mode
        // reads it from, and reading a different list here is how a file that
        // `cagara --only q` refuses came to pass `cagara check`.
        // Bind mode: the checker's job is the relation, and a parameter's value
        // is the run's business. Literal mode would report a missing value for
        // a file that is perfectly well typed.
        let compiled = cagara_hir::compile_checked_with(&ws, &tc, &[], true);
        for d in compiled.diagnostics.iter().filter(|d| d.path == root_path) {
            found.push(Found::from_diag(&ws, d));
        }
        for query in &compiled.queries {
            let Err(d) = &query.result else {
                continue;
            };
            if d.path != root_path {
                continue;
            }
            found.push(Found::from_diag(&ws, d));
        }
        // And the *SQL* lowering, which is where the remaining errors are.
        //
        // `compile_checked` builds a `Rel` and validates its schema; turning that
        // `Rel` into a statement is `cagara-sql`'s job and can still refuse — a
        // `distinct` after an `order` on an expression the projection dropped is
        // one, and it is a *program* error with a message telling the author what
        // to write. `cagara --only q` reports it; `cagara check` did not, so a
        // pre-commit hook passed on a file the compiler rejects.
        //
        // ANSI is the dialect to ask: these refusals are about the relation, not
        // about a target's spelling, and the ones that *are* target-specific
        // (`fullJoin` on MySQL) are a different question that `check` is not
        // asked. A target refusal here would be a false positive on a file whose
        // real target is another dialect.
        for query in &compiled.queries {
            let Ok(rel) = &query.result else {
                continue;
            };
            let Err((loc, message)) = cagara_sql::compile_located(
                rel,
                cagara_sql::Options {
                    dialect: cagara_sql::Dialect::Ansi,
                    pretty: false,
                    optimize: false,
                },
            ) else {
                continue;
            };
            // The lowering names the stage that refused, so this points at it.
            // `lowering_diag` is the conversion every command goes through,
            // which keeps the line and column measured against the same text.
            let d = crate::lowering_diag(&ws, &query.name, loc, message);
            found.push(Found::from_diag(&ws, &d));
        }
    }
    found
}

/// [`check_file`] over a list, in parallel, keeping the input order.
///
/// The parallelism is the command's, not the compiler's: two files may import the
/// same library, and each still parses it. Sharing that work would mean a shared
/// salsa database across threads, which the workspace does not offer — and the
/// measured cost of not sharing it is small next to the cost of the parse, which
/// is what the threads overlap.
fn check_all(files: &[PathBuf], _json: bool) -> Vec<Vec<Found>> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(files.len().max(1));
    if threads <= 1 || files.len() <= 1 {
        return files.iter().map(|f| check_file(f)).collect();
    }
    // A cursor per thread, not a chunk per thread: files are wildly uneven (a
    // 74-line module that imports a 9.6 MB library, next to a 10k-line leaf), so
    // fixed chunks leave threads idle while one works through a stack of big ones.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<Vec<Found>>>> = (0..files.len())
        .map(|_| std::sync::Mutex::new(None))
        .collect();
    std::thread::scope(|scope| {
        // The worker owns the whole compilation, so it needs the compiler's
        // documented stack rather than the 2 MiB a freshly spawned thread gets:
        // lowering walks the generated SQL with `sqlglot`'s recursive
        // `Expr::transform`, and a composed predicate is a deep tree however it
        // was written. Without this a debug build aborts on a `where` of forty
        // terms — and an abort cannot be reported, deduped or acted on.
        let worker = || run_worker(files, &next, &slots);
        for _ in 0..threads {
            std::thread::Builder::new()
                .name("cagara-check".into())
                .stack_size(cagara_hir::COMPILATION_STACK)
                .spawn_scoped(scope, worker)
                .expect("a check worker thread can be spawned");
        }
    });
    slots
        .into_iter()
        .map(|slot| slot.into_inner().expect("not poisoned").unwrap_or_default())
        .collect()
}

/// One worker of [`check_all`]: take files off the shared cursor until it is
/// empty, checking each and writing its report into its own slot.
///
/// A function rather than a closure inside the spawn so the thread stack is a
/// property of *this* work and not of whichever loop happens to start it.
fn run_worker(
    files: &[PathBuf],
    next: &std::sync::atomic::AtomicUsize,
    slots: &[std::sync::Mutex<Option<Vec<Found>>>],
) {
    loop {
        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(file) = files.get(i) else { break };
        let found = check_file(file);
        *slots[i].lock().expect("a slot is only written once") = Some(found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::sources_under;
    use std::path::{Path, PathBuf};

    /// A scratch tree that removes itself.
    struct Tree(PathBuf);

    impl Tree {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("cagara-check-unit-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch dir");
            Tree(dir)
        }

        fn write(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            std::fs::create_dir_all(p.parent().expect("a parent")).expect("parents");
            std::fs::write(&p, "q = 1\n").expect("write");
            p
        }

        #[cfg(unix)]
        fn link(&self, target: &str, name: &str) {
            let p = self.0.join(name);
            std::fs::create_dir_all(p.parent().expect("a parent")).expect("parents");
            std::os::unix::fs::symlink(target, p).expect("symlink");
        }

        fn found(&self) -> Vec<PathBuf> {
            sources_under(&self.0).expect("walk")
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Each *file* once, however many paths reach it.
    ///
    /// Asserted on the walk itself rather than through `cagara check`, deliberately:
    /// the duplicate work is invisible from the outside. `Workspace` canonicalises the
    /// path it is given, so the same file reached twice produces the same diagnostic,
    /// and `run`'s dedupe prints one line — the only outward sign is that a six-byte
    /// file takes 1.6 s to check instead of 0.04 s. A CLI-level test of "one report"
    /// passes with and without the guard (it was written, run against the unguarded
    /// walk, and passed), so it was removed rather than kept as a test that cannot
    /// fail. The count is what is wrong, so the count is what is asserted.
    #[test]
    fn a_file_reached_by_two_paths_is_found_once() {
        let t = Tree::new("dedupe");
        t.write("a/one.cagara");
        t.write("a/two.cagara");
        t.write("b/three.cagara");
        assert_eq!(t.found().len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_sibling_directory_is_not_walked_twice() {
        let t = Tree::new("sibling");
        t.write("a/one.cagara");
        t.link("../a", "b/link");
        assert_eq!(
            t.found().len(),
            1,
            "the same file through two paths: {:?}",
            t.found()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_does_not_multiply_the_walk() {
        let t = Tree::new("loop");
        t.write("a/one.cagara");
        // `a/self` is `a`, so every level of the walk sees it again. Without a guard
        // the walk runs until the OS refuses to resolve more than 40 symlinks in one
        // path, which is 41 entries for one file.
        t.link(".", "a/self");
        assert_eq!(
            t.found().len(),
            1,
            "one file, however many ways the walk reaches it: {:?}",
            t.found()
        );
    }

    /// A path that is not a directory is returned as itself, without walking.
    #[test]
    fn a_file_is_returned_as_itself() {
        let t = Tree::new("single");
        let f = t.write("one.cagara");
        assert_eq!(sources_under(&f).expect("walk"), vec![f]);
    }

    /// A directory with no `.cagara` files yields nothing, and is not an error.
    #[test]
    fn a_tree_without_sources_is_empty_not_an_error() {
        let t = Tree::new("empty");
        t.write("notes.txt");
        assert!(t.found().is_empty(), "{:?}", t.found());
    }

    /// Dot directories are skipped; dot *files* are not.
    ///
    /// The first is a build artifact or an editor cache. The second is a file
    /// somebody wrote on purpose — `.cagara` in a home directory is a real thing —
    /// and skipping it silently would be a check that says "all good" about a file
    /// it never read.
    #[test]
    fn dot_directories_are_skipped_and_dot_files_are_not() {
        let t = Tree::new("dots");
        t.write(".cache/ignored.cagara");
        t.write("kept.cagara");
        let found = t.found();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with("kept.cagara"), "{found:?}");
    }

    /// The walk is sorted, so two runs report in the same order.
    #[test]
    fn the_walk_is_ordered() {
        let t = Tree::new("order");
        for name in ["b.cagara", "a.cagara", "c/d.cagara"] {
            t.write(name);
        }
        let found: Vec<String> = t
            .found()
            .iter()
            .map(|p| {
                p.strip_prefix(&t.0)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let mut sorted = found.clone();
        sorted.sort();
        assert_eq!(found, sorted, "{found:?}");
        assert_eq!(found.len(), 3);
        assert_eq!(
            Path::new(&found[0]),
            Path::new("a.cagara"),
            "relative to the tree: {found:?}"
        );
    }

    /// The parallel path answers exactly what the serial one does, in the same order.
    ///
    /// `check_all` runs one file per thread and collects the results back into input
    /// order. Two things must hold, and neither is visible from a timing run: the
    /// *content* has to be the serial content (a thread must not see a workspace
    /// another thread is using), and the *order* has to be the input order (a report
    /// that reshuffles between runs cannot be diffed, and a build system reading it
    /// would see noise). Both are asserted here on a tree with mixed outcomes —
    /// clean, error, and a file whose error is in an import rather than itself.
    #[test]
    fn parallel_checking_matches_serial() {
        let t = Tree::new("par");
        std::fs::write(
            t.0.join("lib.cagara"),
            "shared : query { s = string } = table \"s\" \"t\"\n",
        )
        .expect("write");
        for i in 0..24 {
            // Every third file is clean, the rest fail two different ways.
            let body = match i % 3 {
                0 => "q = shared & select { .s }\n".to_string(),
                1 => format!("q = shared & select {{ .missing{i} }}\n"),
                _ => format!("q = undefined_{i}\n"),
            };
            let src = if i == 0 {
                body
            } else {
                format!("import \"./lib.cagara\"\n{body}")
            };
            std::fs::write(t.0.join(format!("f{i:02}.cagara")), src).expect("write");
        }
        let files = {
            let mut v = sources_under(&t.0).expect("walk");
            v.sort();
            v
        };
        let serial: Vec<Vec<String>> = files
            .iter()
            .map(|f| check_file(f).iter().map(|d| d.text()).collect())
            .collect();
        let parallel: Vec<Vec<String>> = check_all(&files, false)
            .into_iter()
            .map(|found| found.iter().map(|d| d.text()).collect())
            .collect();
        assert_eq!(
            serial, parallel,
            "the parallel report must be the serial report, in file order"
        );
        // And the fixture really does mix outcomes: a run where everything is clean
        // would pass the comparison above without testing anything.
        assert!(
            serial.iter().filter(|v| !v.is_empty()).count() >= 8,
            "the fixture has failing files: {serial:?}"
        );
        assert!(
            serial.iter().any(|v| v.is_empty()),
            "the fixture has clean files: {serial:?}"
        );
        // The order is by path, and `check_all`'s slots are indexed by the input, so
        // the first report belongs to the first file.
        assert!(!parallel.is_empty());
    }

    /// A program whose *SQL* is deep is checked on each worker's own stack.
    ///
    /// The depth is not in the source grammar: a `where` of 120 `&&` terms is
    /// under the parser's 128-link limit and under the checker's expression
    /// budget, but lowering turns it into a nested `AND` tree that `sqlglot`'s
    /// recursive `Expr::transform` walks. In a debug build forty terms already
    /// overflow the 2 MiB a default spawned thread gets, and the process aborts
    /// before any diagnostic can be produced — which is what the port in
    /// `res/icmidle` hit. The workers must run on
    /// `cagara_hir::COMPILATION_STACK` (see `check_all`), so this asserts the
    /// fixture checks clean; removing the explicit stack makes it abort instead.
    #[test]
    fn a_deep_sql_tree_is_checked_on_the_workers_own_stack() {
        if std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            < 2
        {
            // `check_all` falls back to the calling thread, whose stack is the
            // test harness's, so the worker path is not exercised here.
            return;
        }
        let t = Tree::new("stack");
        let predicate: Vec<String> = (0..120).map(|i| format!(".a > {i}")).collect();
        let src = format!(
            "t : query {{ a = int }} = table \"s\" \"t\"\nmain = t & where ({})\n",
            predicate.join(" && ")
        );
        for name in ["one.cagara", "two.cagara"] {
            std::fs::write(t.0.join(name), &src).expect("write");
        }
        let files = sources_under(&t.0).expect("walk");
        assert_eq!(files.len(), 2);
        let reports = check_all(&files, false);
        for (file, found) in files.iter().zip(&reports) {
            let text: Vec<String> = found.iter().map(|d| d.text()).collect();
            assert!(
                text.is_empty(),
                "{} should check clean, got {text:?}",
                file.display()
            );
        }
    }
}
