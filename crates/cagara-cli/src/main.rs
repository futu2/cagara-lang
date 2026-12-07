//! `cagara <file.cagara|-> [--dialect NAME] [--only DEF|alias.DEF] [--arg VALUE]…
//! [--param NAME[=VALUE]]… [--pretty] [--optimize] [--types] [--list] [--no-config]`
//! `cagara fmt [--check] <files...|->`
//! `cagara doc <path...|-> [--json] | --prelude | --check`
//! `cagara build [--json] [--out DIR] <path>...`
//! `cagara lsp`
//!
//! Prints the SQL for the root file's `main` definition, or with `--only`
//! another definition; `--types` prints inferred types instead. A file without
//! `main` is a library and prints nothing. `cagara fmt` formats files in place.
//! `cagara doc` prints the reference a file carries in its `---` and `--!`
//! comments. `cagara build` prints every root query under a path, for a build
//! system rather than a reader. `cagara lsp` runs the language server over stdio.

mod build;
mod check;
mod config;
mod doc;
mod fmt;
mod walk;

use cagara_hir::check::SchemeView;
use cagara_hir::{compile_checked, TypeCheck, Workspace};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The version this binary was built from, which is the workspace version.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The name `--version` reports for the binary.
const NAME: &str = "cagara";

/// What this binary is, beyond its version: the commit it was built from, the
/// profile, the target and the time.
///
/// `--version` stays a bare version line, because that is the one thing scripts
/// parse and the reference documents. This is for the language server's first
/// log line instead, which is where a stale compiler has to be recognisable —
/// a binary that has been staged or copied cannot be told from a current one by
/// its path or its timestamp.
const BUILD: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("CAGARA_BUILD_COMMIT"),
    ", ",
    env!("CAGARA_BUILD_PROFILE"),
    ", ",
    env!("CAGARA_BUILD_TARGET"),
    ", built ",
    env!("CAGARA_BUILD_DATE"),
    ")"
);

const USAGE: &str =
    "usage: cagara <file.cagara|-> [--dialect NAME] [--only DEF|alias.DEF] [--arg VALUE]…
                                   [--param NAME[=VALUE]|NAME:TYPE=VALUE]… [--pretty] [--optimize]
                                   [--types] [--list]
       cagara fmt [--check] <files...>   format files in place (`-` for stdin to stdout)
       cagara doc <path...|-> [--json]   the reference a file carries in `---` comments
       cagara doc --prelude              the built-in prelude, documented
       cagara doc <path...> --check      list definitions with no doc comment (warns only)
       cagara check [--json] <path>...    report every file under `path` that does not check
       cagara build [--json] [--out DIR] [--dialect NAME] [--pretty] [--optimize] <path>...
                                         every root query under `path`, as SQL or JSON
       cagara lsp    run the language server over stdio
       cagara --version

       `--no-config` (on `cagara`, `doc`, `check` and `build`) ignores `cagara.toml`
       for this run; without it the nearest file at or above the working
       directory supplies the default dialect, the project parameters and the
       build output directory.";

/// The path a source read from stdin is reported as, so a diagnostic still
/// names a file. A real file of that name is not consulted: `open_source`
/// takes the text directly.
pub(crate) const STDIN_PATH: &str = "<stdin>";

/// The definition a file is compiled for, unless `--only` names another.
///
/// `main` is the entry point by convention, and the only definition whose SQL
/// is printed by default. A file that does not define one prints nothing.
const ENTRY_POINT: &str = "main";

/// The definition `--arg` builds: the selected definition applied to literals.
const ARG_ENTRY: &str = "__cagara_args";

/// Write a line to stderr without panicking when the stream is closed or full.
///
/// `eprintln!` panics on a write error, so `cagara q.cagara 2>/dev/full` and
/// `cagara q.cagara 2>&1 | head -0` both reported an internal compiler error
/// (exit 101) for a condition the exit status already covers. A diagnostic
/// nobody can receive is not a bug in the compiler.
macro_rules! eprint {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}
pub(crate) use eprint;

fn main() -> ExitCode {
    match main_inner() {
        Ok(code) => code,
        // A closed reader (`cagara file.cagara | head`) ends the output, not
        // the exit status.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprint!("cagara: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main_inner() -> std::io::Result<ExitCode> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // `--version` is answered before the subcommand dispatch, so it works
    // whatever else was passed: `cagara fmt --version` is still a version
    // question. It is the only information flag, so `-V` means it too.
    if args.iter().any(|a| is_version_flag(a)) {
        return out(&format!("{NAME} {VERSION}")).map(|()| ExitCode::SUCCESS);
    }
    let mut rest = args.into_iter();
    let first = rest.next();
    if first.as_deref() == Some(OsStr::new("fmt")) {
        return fmt::run(rest);
    }
    if first.as_deref() == Some(OsStr::new("doc")) {
        return doc::run(rest);
    }
    if first.as_deref() == Some(OsStr::new("check")) {
        return check::run(rest);
    }
    if first.as_deref() == Some(OsStr::new("build")) {
        return build::run(rest);
    }
    if first.as_deref() == Some(OsStr::new("lsp")) {
        let rest: Vec<OsString> = rest.collect();
        if rest
            .iter()
            .any(|a| a == OsStr::new("-h") || a == OsStr::new("--help"))
        {
            return out(USAGE).map(|()| ExitCode::SUCCESS);
        }
        // Editors may pass `--stdio`; stdio is the only transport.
        if let Some(a) = rest.iter().find(|a| *a != OsStr::new("--stdio")) {
            return Ok(usage(&format!(
                "unexpected argument `{}` for `cagara lsp`",
                display(a)
            )));
        }
        return match cagara_lsp::run(BUILD) {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(e) => {
                eprint!("cagara lsp: {e}");
                Ok(ExitCode::FAILURE)
            }
        };
    }
    compile(first.into_iter().chain(rest))
}

/// Whether `a` asks for the version (`--version` / `-V`).
fn is_version_flag(a: &OsStr) -> bool {
    a == OsStr::new("--version") || a == OsStr::new("-V")
}

/// `cagara FILE` options, parsed and validated.
struct Options {
    file: PathBuf,
    /// The target to compile for; `--dialect`, the manifest, then ANSI, in that
    /// order. `dialect_given` is what tells the last two apart.
    dialect: cagara_sql::Dialect,
    dialect_given: bool,
    only: Option<String>,
    pretty: bool,
    types: bool,
    optimize: bool,
    /// Print every root query, not only the entry point.
    list: bool,
    /// Literal arguments for the selected definition, applied in order.
    values: Vec<String>,
    /// `--param name=value` (or `name:type=value`): definitions the file leaves
    /// to its caller. Written into the file as ordinary definitions, so a
    /// parameter is a name like any other.
    params: Vec<String>,
    /// The names the flags above assign, so a manifest parameter of the same
    /// name does not also write one.
    param_names: HashSet<String>,
    /// The name to label the output with when `--arg` built a call: the
    /// definition the user asked for, not the wrapper.
    label: Option<String>,
    /// Ignore `cagara.toml` for this run.
    no_config: bool,
    /// The injected definitions that can fail on their own, as `(name, how to
    /// name it in a message)`: `--param` flags and manifest parameters.
    injected: Vec<(String, String)>,
}

/// What parsing `cagara FILE`'s arguments produced.
///
/// Parsing does not print: `compile` owns the output so an I/O error (a closed
/// reader) is handled the same way as everywhere else.
enum Parsed {
    Options(Options),
    /// `--help`: print the usage text and succeed.
    Help,
    /// A usage error: print the message and the usage text, exit 2.
    Usage(String),
}

fn parse_args(mut args: impl Iterator<Item = OsString>) -> Parsed {
    let mut file: Option<PathBuf> = None;
    let mut dialect_name = String::from("ansi");
    let mut dialect_given = false;
    let mut no_config = false;
    let mut only: Option<String> = None;
    let mut pretty = false;
    let mut types = false;
    let mut optimize = false;
    let mut list = false;
    let mut values: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    let mut param_names: HashSet<String> = HashSet::new();

    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--dialect") => match args.next() {
                Some(d) => match d.into_string() {
                    Ok(d) => {
                        dialect_name = d;
                        dialect_given = true;
                    }
                    Err(d) => {
                        return Parsed::Usage(format!(
                            "`--dialect` is not valid UTF-8: `{}`",
                            display(&d)
                        ))
                    }
                },
                None => return Parsed::Usage("--dialect needs a value".into()),
            },
            Some("--only") => match args.next() {
                Some(d) => match d.into_string() {
                    Ok(d) => only = Some(d),
                    Err(d) => {
                        return Parsed::Usage(format!(
                            "`--only` is not valid UTF-8: `{}`",
                            display(&d)
                        ))
                    }
                },
                None => return Parsed::Usage("--only needs a definition name".into()),
            },
            Some("--arg") => match args.next() {
                Some(d) => match d.into_string() {
                    Ok(d) => values.push(d),
                    Err(d) => {
                        return Parsed::Usage(format!(
                            "`--arg` is not valid UTF-8: `{}`",
                            display(&d)
                        ))
                    }
                },
                None => return Parsed::Usage("--arg needs a value".into()),
            },
            Some("--param") => match args.next() {
                Some(d) => match d.into_string() {
                    Ok(d) => match parse_param(&d) {
                        // One value per name. Two edits for the same definition were
                        // collected in one list and applied to each other's stale
                        // offsets: the run either panicked (`range end index out of
                        // range`) or, worse, silently emitted a wrong value —
                        // `--param n=12345 --param n=2` became `LIMIT 245`. Refusing
                        // the repeat is the only answer that cannot be a wrong query.
                        Ok((name, _, _)) if !param_names.insert(name.clone()) => {
                            return Parsed::Usage(format!(
                                "`--param {name}` is given more than once; a parameter takes \
                                 one value"
                            ))
                        }
                        Ok(_) => params.push(d),
                        Err(e) => return Parsed::Usage(e),
                    },
                    Err(d) => {
                        return Parsed::Usage(format!(
                            "`--param` is not valid UTF-8: `{}`",
                            display(&d)
                        ))
                    }
                },
                None => return Parsed::Usage("--param needs name=value".into()),
            },
            Some("--no-config") => no_config = true,
            Some("--list") => list = true,
            Some("--pretty") => pretty = true,
            Some("--types") => types = true,
            Some("--optimize") => optimize = true,
            Some("-h") | Some("--help") => return Parsed::Help,
            _ if file.is_none() && !a.to_string_lossy().starts_with("--") => {
                file = Some(PathBuf::from(a))
            }
            _ => return Parsed::Usage(format!("unexpected argument `{}`", display(&a))),
        }
    }
    let Some(file) = file else {
        return Parsed::Usage("missing input file".into());
    };
    // `-` is stdin, spelled as a path the rest of the shell understands: a
    // pipeline (`git show x:q.cagara | cagara -`) and an editor filter both
    // need it, and so does `fmt`, which already documents it.
    let file = if file == Path::new("-") {
        PathBuf::from(STDIN_PATH)
    } else {
        file
    };
    let Some(dialect) = cagara_sql::dialect(&dialect_name) else {
        return Parsed::Usage(format!(
            "unknown dialect `{dialect_name}`; the targets are {}",
            cagara_sql::DIALECT_NAMES.join(", ")
        ));
    };
    Parsed::Options(Options {
        file,
        dialect,
        dialect_given,
        only,
        pretty,
        types,
        optimize,
        list,
        values,
        params,
        param_names,
        label: None,
        no_config,
        injected: Vec::new(),
    })
}

fn compile(args: impl Iterator<Item = OsString>) -> std::io::Result<ExitCode> {
    let opts = match parse_args(args) {
        Parsed::Options(opts) => opts,
        Parsed::Help => {
            out(USAGE)?;
            return Ok(ExitCode::SUCCESS);
        }
        Parsed::Usage(message) => return Ok(usage(&message)),
    };

    let mut opts = opts;
    // The project's defaults sit between a flag and the built-in default: an
    // explicit `--dialect` wins, then `cagara.toml`, then ANSI. A manifest that
    // cannot be read or does not parse fails the run rather than falling back,
    // because the fallback would compile for a target the file did not name.
    let config = match config::load(opts.no_config) {
        Ok(config) => config,
        Err(e) => {
            eprint!("{e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    if !opts.dialect_given {
        if let Some(dialect) = config.dialect {
            opts.dialect = dialect;
        }
    }
    // Two requests need a definition that is not in the file: arguments for a
    // definition (`--arg`), and a definition in an imported module
    // (`--only alias.name`). Both are one more line at the end of the file —
    // `__cagara_args = <qualified name> <literal> …` — which needs no compiler
    // support: it is compiled like any other definition, so a bad argument or
    // an unknown name is reported by the ordinary checker.
    let qualified = opts.only.clone().unwrap_or_else(|| ENTRY_POINT.to_string());
    // Project parameters first, then the flags: a `--param` of the same name
    // replaces the manifest's, because the command line is the narrower request.
    let mut params = String::new();
    for (name, definition) in &config.params {
        if !opts.param_names.contains(name) {
            params.push_str(definition);
            opts.injected.push((
                name.clone(),
                format!(
                    "{path}: `params.{name}`",
                    path = config.path.as_ref().map_or_else(
                        || crate::config::FILE_NAME.to_string(),
                        |p| p.display().to_string()
                    )
                ),
            ));
        }
    }
    for flag in &opts.params {
        match param_definition(flag) {
            Ok(def) => {
                params.push_str(&def);
            }
            // `parse_param` already validated the shape when the flag was read.
            Err(e) => return Ok(usage(&e)),
        }
        if let Ok((name, _, _)) = parse_param(flag) {
            opts.injected.push((name, format!("`--param {flag}`")));
        }
    }
    // Only `--arg` and a dotted `--only` need the wrapper: they name a *call*
    // that is not written anywhere. `--param` alone supplies definitions the file
    // already reads, so appending them is enough and the selected definition stays
    // the file's own `main`. Making the wrapper unconditional turned a library
    // with an unused parameter into "unknown name `main`" and made a scalar `main`
    // pass because the wrapper hid the entry-point check.
    let needs_wrapper = !opts.values.is_empty() || qualified.contains('.');
    if !params.is_empty() || needs_wrapper {
        let body = needs_wrapper.then(|| call_with_literals(&qualified, &opts.values));
        if needs_wrapper {
            opts.only = Some(ARG_ENTRY.to_string());
            opts.label = Some(qualified);
        }
        let ws = match open_with_injection(&opts.file, body.as_deref(), &params) {
            Ok(ws) => ws,
            Err(e) => {
                eprint!("{}: {e}", source_name(&opts.file));
                return Ok(ExitCode::FAILURE);
            }
        };
        return run(&ws, &opts);
    }
    let ws = match open_source(&opts.file) {
        Ok(ws) => ws,
        Err(e) => {
            eprint!("{}: {e}", source_name(&opts.file));
            return Ok(ExitCode::FAILURE);
        }
    };
    run(&ws, &opts)
}

/// Check and report a loaded workspace. Shared by the plain path and the
/// `--arg` path, so the two cannot drift.
fn run(ws: &Workspace, opts: &Options) -> std::io::Result<ExitCode> {
    // Diagnostics are rendered against the path the user typed, not the canonical
    // one the workspace loaded under. The SQL report already did this; the syntax,
    // warning and `--types` paths did not, so the same file was named two ways
    // depending on what was wrong with it (and a symlink was reported as its
    // target). One `render` here keeps every diagnostic on the same name.
    let shown = opts.file.display().to_string();
    let loaded = ws.modules[ws.root].path.display().to_string();
    let render = |d: &cagara_hir::workspace::Diag| rebase_path(d, &loaded, &shown);
    if !ws.diags.is_empty() {
        for d in &ws.diags {
            eprint!("{}", render(d));
        }
        return Ok(ExitCode::FAILURE);
    }

    // Errors in imported modules are always reported; root errors are
    // reported per definition below (so `--only` applies to them).
    let tc = cagara_hir::check(ws);
    let mut failed = false;
    // Warnings first, so a file that has both reads top-down: they do not fail
    // the run, and their position in the output is the only thing that says so.
    for w in tc.warnings() {
        eprint!("{}", render(&w.diag));
    }
    for e in tc.errors().iter().filter(|e| e.module != ws.root) {
        eprint!("{}", render(&e.diag));
        failed = true;
    }
    // A parameter that does not check is the *caller's* problem, not the file's:
    // the definition it came from is not in the file, so its line number would
    // point past the end of what the user wrote. The message names where it came
    // from — the flag, or the manifest key.
    for (name, source) in &opts.injected {
        let Some(i) = ws.modules[ws.root]
            .module
            .defs
            .iter()
            .position(|d| &d.name == name)
        else {
            continue;
        };
        if let Some(e) = tc.error_for(ws.root, i) {
            eprint!("error: {source}: {}", e.message);
            failed = true;
        }
    }

    if opts.types {
        report_types(ws, &tc, opts, failed)
    } else {
        report_sql(ws, &tc, opts, failed)
    }
}

/// Open `path` as a workspace, reading stdin when it is [`STDIN_PATH`].
///
/// `Workspace::open` reads from disk, so stdin is read here and handed to
/// `open_with` — which keeps imports resolving relative to the current
/// directory, exactly as `from_source` does.
pub(crate) fn open_source(path: &Path) -> std::io::Result<Workspace> {
    if path != Path::new(STDIN_PATH) {
        return Ok(Workspace::open(path));
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(Workspace::open_with(path, text))
}

/// The name a source is reported under: the path the user typed, or `<stdin>`.
fn source_name(path: &Path) -> String {
    if path == Path::new(STDIN_PATH) {
        STDIN_PATH.to_string()
    } else {
        path.display().to_string()
    }
}

/// Open `path` with extra definitions: the `--param` values, and the wrapper
/// that applies a definition to `--arg` values when there is one.
///
/// Each value is written as the literal it looks like — a number, a `true`/
/// `false`, otherwise a quoted string — because a definition's parameters are
/// ordinary values and the checker decides what fits (`date` accepts a string
/// literal, `string` accepts a string).
pub(crate) fn open_with_injection(
    path: &Path,
    body: Option<&str>,
    params: &str,
) -> std::io::Result<Workspace> {
    let mut text = String::new();
    if path == Path::new(STDIN_PATH) {
        std::io::stdin().read_to_string(&mut text)?;
    } else {
        text = std::fs::read_to_string(path)?;
    }
    // A BOM is transport metadata everywhere else in the tool (the workspace strips
    // it on load, `fmt` formats the body and puts it back), but `declared_span`
    // parses this text directly. Left in place, a declared parameter was not found
    // and the flag appended a second definition — "defined more than once" for a
    // file that declares it once.
    text = cagara_syntax::strip_bom(&text).to_string();
    // A `--param` naming a definition the *file* declares overrides that
    // definition's value, keeping its type.
    //
    // A parameter is a definition the file leaves to its caller, and the natural
    // way to write one is in the file with a default — `limit_n : int = 5` — so
    // `cagara q.cagara` works and `--param limit_n=2` changes it. Prepending the
    // flag's definition instead collided with the file's own: `limit_n` would be
    // defined twice, which is an overloading error, so a file could either declare
    // its parameters or be overridden, never both.
    //
    // The replacement is textual and uses the definition's own body span, so the
    // signature — and the doc comment above it — stay exactly as written. A wrong
    // type is still the file's error, because the type is still the file's.
    //
    // Replacements are collected first and applied *from the end*, because a value
    // of a different length moves every offset after it: applying them front to back
    // made `--param limit_n=2 --param off_n=1` emit `LIMIT 1 OFFSET 1`, the first
    // value written into the second's span.
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut appended = String::new();
    for def in param_definitions(params) {
        match declared_span(&text, &def.name) {
            Some((start, end)) => edits.push((start, end, def.value)),
            None => {
                // Not declared: the flag supplies the whole definition, type and all.
                appended.push_str(&match def.ty {
                    Some(ty) => format!("{} : {ty} = {}\n", def.name, def.value),
                    None => format!("{} = {}\n", def.name, def.value),
                });
            }
        }
    }
    edits.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    for (start, end, value) in edits {
        text.replace_range(start..end, &value);
    }
    // Parameters first: the wrapper calls a definition, and that definition may
    // read one. Cagara resolves forward references, so the order is for reading.
    text.push_str(&appended);
    if let Some(body) = body {
        text.push_str(&format!("\n{ARG_ENTRY} = {body}\n"));
    }
    Ok(Workspace::open_with(path, text))
}

/// One `--param` flag, as the pieces the wrapper needs.
struct ParamDef {
    name: String,
    value: String,
    /// The type the flag spelled, if it spelled one. The file's own declaration is
    /// what supplies it otherwise, which is the case an override is about.
    ty: Option<String>,
}

/// The value a `--param` flag supplies, and the name it supplies it for.
fn param_definitions(params: &str) -> Vec<ParamDef> {
    params
        .lines()
        .filter_map(|line| {
            let line = line.trim_end();
            if line.is_empty() {
                return None;
            }
            let (lhs, value) = line.split_once(" = ")?;
            let (name, ty) = match lhs.split_once(" : ") {
                Some((n, t)) => (n.to_string(), Some(t.to_string())),
                None => (lhs.to_string(), None),
            };
            Some(ParamDef {
                name,
                value: value.to_string(),
                ty,
            })
        })
        .collect()
}

/// The byte range of a definition's *body* in `text`, when the file declares it.
///
/// Read from the parsed file rather than by searching the text: the body's span is
/// the one the parser recorded, so a name mentioned inside a string or a comment
/// cannot be mistaken for the definition.
fn declared_span(text: &str, name: &str) -> Option<(usize, usize)> {
    // The span of the definition whose name is `name`, in the root file only: a
    // parameter declared in an imported module is that module's business.
    let (file, _errors) = cagara_syntax::ast::lower_source(text);
    file.defs
        .iter()
        .find(|d| d.name == name)
        .map(|d| (d.body.span.start as usize, d.body.span.end as usize))
        .filter(|(start, end)| *start < text.len() && *end <= text.len() && start < end)
}

/// What a `--param` flag writes: `name = value`, or `name : type = value`.
///
/// A parameter is a **definition the file leaves to its caller**. That keeps
/// the language as it is — no new syntax, no new kind — while making the value
/// part of the compilation: it is checked against every use, and a wrong type
/// is a type error rather than a runtime surprise. `--param d:date=2024-01-01`
/// carries a signature when the literal alone would be too vague (a string
/// literal widens to `date`, but nothing widens to `decimal(18,2)`).
fn param_definition(flag: &str) -> Result<String, String> {
    let (name, ty, value) = parse_param(flag)?;
    Ok(match ty {
        Some(ty) => format!("{name} : {ty} = {value}\n"),
        None => format!("{name} = {value}\n"),
    })
}

/// Whether `s` is a definition name: an ASCII letter or `_`, then letters,
/// digits and `_`. The same rule `--param` and `cagara.toml` use, so a name one
/// accepts cannot be one the other refuses.
pub(crate) fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `name=value` or `name:type=value`, as the flag spells it.
///
/// The value is written the way `--arg` writes one: as the literal it looks
/// like. Validated here so a typo is a usage error at the flag rather than a
/// syntax error in a file the user did not write.
fn parse_param(flag: &str) -> Result<(String, Option<String>, String), String> {
    let Some((lhs, value)) = flag.split_once('=') else {
        return Err(format!(
            "`--param {flag}` needs a value: write `--param name=value`"
        ));
    };
    let (name, ty) = match lhs.split_once(':') {
        Some((n, t)) => (n.to_string(), Some(t.to_string())),
        None => (lhs.to_string(), None),
    };
    if !is_identifier(&name) {
        return Err(format!(
            "`--param` needs a definition name, and `{name}` is not one"
        ));
    }
    if let Some(t) = &ty {
        if t.is_empty() {
            return Err("`--param name:type=value` needs a type".into());
        }
    }
    Ok((name, ty, literal(value)))
}

/// A value written as the literal it looks like: a number, `true`/`false`, or a
/// quoted string (which widens to `date`/`timestamp` where the signature says
/// so).
fn literal(v: &str) -> String {
    let numeric = v.parse::<i64>().is_ok() || v.parse::<f64>().is_ok();
    if numeric || v == "true" || v == "false" {
        return v.to_string();
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '\\' | '"' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The call `--arg` writes: `definition value value …`, each value as the
/// literal it looks like.
fn call_with_literals(selected: &str, values: &[String]) -> String {
    let mut call = String::from(selected);
    for v in values {
        call.push(' ');
        let numeric = v.parse::<i64>().is_ok() || v.parse::<f64>().is_ok();
        if numeric || v == "true" || v == "false" {
            call.push_str(v);
        } else {
            call.push('"');
            for c in v.chars() {
                match c {
                    '\\' | '"' => {
                        call.push('\\');
                        call.push(c);
                    }
                    _ => call.push(c),
                }
            }
            call.push('"');
        }
    }
    call
}

/// The printed type of `main` when it exists, is well typed, and is not a
/// query. `None` means there is nothing to report: no `main`, a query, or a
/// definition whose own diagnostic already explains the problem.
fn main_that_is_not_a_query(ws: &Workspace, tc: &TypeCheck) -> Option<String> {
    let (def, _) = ws.modules[ws.root]
        .module
        .defs
        .iter()
        .enumerate()
        .find(|(_, d)| d.name == ENTRY_POINT)?;
    if tc.error_for(ws.root, def).is_some() {
        return None;
    }
    match tc.scheme_view(ws.root, def)? {
        SchemeView::Query { .. } => None,
        _ => Some(tc.type_of(ws.root, def).unwrap_or("?").to_string()),
    }
}

/// `--types`: the inferred type of every selected root definition.
fn report_types(
    ws: &Workspace,
    tc: &cagara_hir::TypeCheck,
    opts: &Options,
    mut failed: bool,
) -> std::io::Result<ExitCode> {
    // `--types` is a *report*, not a validation shortcut: a program that types
    // but cannot be erased is still broken, and printing its types with exit 0
    // said otherwise. The erasure pass is where a construct the checker allows
    // and the normalizer refuses is caught — `unnest` over a row that already has
    // `value` is one — so it runs here and its diagnostics are reported.
    //
    // The types are printed either way: they are correct, and a reader fixing the
    // erasure error still wants to see them.
    let shown = opts.file.display().to_string();
    let loaded = ws.modules[ws.root].path.display().to_string();
    let render = |d: &cagara_hir::workspace::Diag| rebase_path(d, &loaded, &shown);
    // One diagnostic, once, in the order the definitions appear. A `HashSet` of
    // rendered messages made the order depend on the hasher, so two identical runs
    // could print the same findings in different orders; it also printed an error
    // the checker had already reported. The vector keeps first-seen order and the
    // set answers "was it already said", which are the two questions.
    let mut seen: HashSet<String> = HashSet::new();
    let mut selected = false;
    for (i, d) in ws.modules[ws.root].module.defs.iter().enumerate() {
        if opts.only.as_deref().is_some_and(|o| o != d.name) {
            continue;
        }
        selected = true;
        match (tc.error_for(ws.root, i), tc.type_of(ws.root, i)) {
            (Some(e), _) => {
                let e = render(e);
                seen.insert(e.clone());
                eprint!("{e}");
                failed = true;
            }
            (None, Some(t)) => {
                let name = opts.label.clone().unwrap_or_else(|| d.name.clone());
                out(&format!("{name} : {t}"))?
            }
            (None, None) => {
                let name = opts.label.clone().unwrap_or_else(|| d.name.clone());
                out(&format!("{name} : ?"))?
            }
        }
    }
    for e in compile_checked(ws, tc)
        .queries
        .iter()
        .filter_map(|q| q.result.as_ref().err().map(&render))
        .filter(|e| seen.insert(e.clone()))
    {
        eprint!("{e}");
        failed = true;
    }
    if opts.only.is_some() && !selected {
        eprint!(
            "no definition named `{}`",
            opts.only.as_deref().unwrap_or_default()
        );
        failed = true;
    }
    Ok(done(failed))
}

/// The default mode: the SQL for a file's entry point, which is the definition
/// named `main`.
///
/// A file is a *program*, not a bag of queries: it defines helpers, and `main`
/// says which one is the answer. Printing every root definition meant a module
/// of table declarations — `lib/icbase` is 737 of them — dumped its whole
/// schema as SQL, and a file that was being read for its one entry point
/// buried it among the helpers.
///
/// So a file with no `main` prints nothing, and that is a normal outcome
/// rather than an error: a library is a file with no entry point. It is still
/// loaded, checked and reported on, so a mistake in it is not hidden by its
/// silence. `--only` names a different definition, for reading one helper.
fn report_sql(
    ws: &Workspace,
    tc: &cagara_hir::TypeCheck,
    opts: &Options,
    mut failed: bool,
) -> std::io::Result<ExitCode> {
    let mut printed = false;
    // The entry point, unless `--only` named another definition.
    let wanted = opts.only.as_deref().unwrap_or(ENTRY_POINT);
    // One failing helper is reported both as itself and through every query
    // that uses it, so the same diagnostic can arrive more than once. Print
    // each distinct one once, in the order it first appears.
    let mut seen: HashSet<String> = HashSet::new();
    let compiled = compile_checked(ws, tc);
    // Diagnostics are rendered against the path the user named, not the
    // canonical one the workspace loaded under: a run from the file's own
    // directory would otherwise print the whole absolute path back at someone
    // who typed `cagara q.cagara`.
    let shown = opts.file.display().to_string();
    let load_path = ws.modules[ws.root].path.display().to_string();
    let display = |d: &cagara_hir::workspace::Diag| rebase_path(d, &load_path, &shown);
    // The entry point is a query, not a scalar. Without this check a scalar
    // `main` compiled cleanly and printed nothing, which looks like success.
    // `--only` is an explicit request for another definition, so it can still
    // inspect a scalar helper in such a file.
    if opts.only.is_none() && !opts.list {
        if let Some(ty) = main_that_is_not_a_query(ws, tc) {
            eprint!(
                "{shown}: error: `main` must be a query, found `{ty}`; a file without a query \
                 entry point should omit `main` to be a library"
            );
            failed = true;
        }
    }
    // Every root definition that failed is reported, whether or not it is the
    // one being printed. A file is checked as a whole even when one definition
    // is the answer: a broken helper is a broken program, and reporting only
    // what was printed would let a library fail in silence — which is exactly
    // what printing nothing must not come to mean.
    for query in &compiled.queries {
        if let Err(d) = &query.result {
            let e = if query.name == wanted {
                display(d)
            } else {
                format!("{}: error in `{}`: {}", shown, query.name, display(d))
            };
            failed = true;
            if seen.insert(e.clone()) {
                eprint!("{e}");
            }
        }
    }
    for query in compiled.queries {
        let name = query.name;
        if !opts.list && name != wanted {
            continue;
        }
        // Already reported above, in the same words.
        let Ok(rel) = query.result else {
            continue;
        };
        match cagara_sql::compile_located(
            &rel,
            cagara_sql::Options {
                dialect: opts.dialect,
                pretty: opts.pretty,
                optimize: opts.optimize,
            },
        )
        .map_err(|(loc, m)| {
            // A lowering refusal names the stage that caused it, when the IR still
            // remembers where that was. `lowering_diag` is the same conversion the
            // checker's diagnostics go through, so the line and column are measured
            // against the same text — and a `Loc` in an imported module resolves
            // against that module's file, not this one.
            let d = lowering_diag(ws, &name, loc, m);
            rebase_path(&d, &ws.modules[ws.root].path.display().to_string(), &shown)
        }) {
            Ok(sql) => {
                // One statement per run: `main`, or the one `--only` named.
                // Nothing separates it from anything, because there is nothing
                // else — the blank line this used to print between queries has
                // no second query to sit between.
                if printed {
                    out("")?;
                }
                let label = opts.label.clone().unwrap_or_else(|| name.clone());
                out(&format!("-- {label}\n{sql};"))?;
                printed = true;
            }
            Err(e) => {
                failed = true;
                if seen.insert(e.clone()) {
                    eprint!("{e}");
                }
            }
        }
    }
    // `--only name` on a definition that is *not* a query: the manual says
    // "another definition of any type", so a scalar is a legitimate request and
    // the answer is its type. `x : int = 42` has no SQL to print, and refusing
    // the request contradicted the one place the behaviour is documented.
    if let (Some(o), false, false) = (&opts.only, printed, failed) {
        if let Some((i, d)) = ws.modules[ws.root]
            .module
            .defs
            .iter()
            .enumerate()
            .find(|(_, d)| &d.name == o)
        {
            if let Some(t) = tc.type_of(ws.root, i) {
                // A definition with arguments is not printable this way; the
                // query path below says so with the arity in the message.
                if !t.contains("->") {
                    let label = opts.label.clone().unwrap_or_else(|| d.name.clone());
                    out(&format!("{label} : {t}"))?;
                    printed = true;
                }
            }
        }
    }
    if let (Some(o), false, false) = (&opts.only, printed, failed) {
        if o == ARG_ENTRY {
            // The wrapper exists but is not a query: either the definition
            // takes arguments that were not supplied, or it is a helper.
            let name = opts.label.clone().unwrap_or_else(|| o.clone());
            let arity = ws.modules[ws.root]
                .module
                .defs
                .iter()
                .enumerate()
                .find(|(_, d)| d.name == ARG_ENTRY)
                .and_then(|(i, _)| tc.type_of(ws.root, i))
                .map(|t| t.matches("->").count())
                .unwrap_or(0);
            if arity > 0 {
                eprint!(
                    "`{name}` is a function of {arity} argument(s), so it is not a query: pass \
                     them with `--arg VALUE` (repeatable)"
                );
            } else {
                eprint!("`{name}` is not a query");
            }
        } else {
            eprint!("no query definition named `{o}`");
        }
        failed = true;
    }
    Ok(done(failed))
}

fn usage(msg: &str) -> ExitCode {
    eprint!("error: {msg}\n{USAGE}");
    ExitCode::from(2)
}

/// A diagnostic rendered against the path the user typed.
///
/// The workspace canonicalizes paths when it loads them, so a diagnostic
/// carries the absolute one. Replacing the loaded prefix with the name as
/// typed keeps the rest of the rendering (`:line:col`, excerpt) untouched.
fn rebase_path(d: &cagara_hir::workspace::Diag, loaded: &str, shown: &str) -> String {
    let rendered = d.to_string();
    if loaded == shown || loaded.is_empty() {
        return rendered;
    }
    match rendered.strip_prefix(loaded) {
        Some(rest) => format!("{shown}{rest}"),
        None => rendered,
    }
}

/// The diagnostic for a lowering refusal, positioned where the stage that caused
/// it was written.
///
/// `cagara`, `cagara check` and `cagara build` all report refusals from
/// `cagara_sql`, and the position comes from the `Rel::At` the lowering had
/// descended to — nothing the caller knows. It is built here once so the three
/// cannot point at different lines, and so the "no position" fallback stays the
/// one `Diag` with `line == 0` renders as `path: error: message`.
pub(crate) fn lowering_diag(
    ws: &Workspace,
    query: &str,
    location: Option<cagara_hir::ir::Loc>,
    message: String,
) -> cagara_hir::workspace::Diag {
    let message = format!("error in `{query}`: {message}");
    match location {
        Some(l) => ws.diag_span(
            l.module,
            l.span,
            message,
            cagara_hir::workspace::DiagKind::Lowering,
        ),
        None => cagara_hir::workspace::Diag {
            severity: cagara_hir::workspace::Severity::Error,
            kind: cagara_hir::workspace::DiagKind::Lowering,
            path: ws.modules[ws.root].path.display().to_string(),
            line: 0,
            col: 0,
            message,
            source: String::new(),
            width: 0,
            suggestions: Vec::new(),
        },
    }
}

fn display(s: &OsStr) -> String {
    s.to_string_lossy().into_owned()
}

/// One line to stdout. Errors — a closed reader (`| head`) included —
/// propagate to `main`, which turns `BrokenPipe` into a clean exit.
pub(crate) fn out(s: &str) -> std::io::Result<()> {
    // A closed reader (`cagara check . | head`) ends the output, not the verdict.
    // Propagating `BrokenPipe` to `main` turned every command into exit 0 — a
    // formatter or checker piped into `head`/`grep` reported a clean run even
    // though it had already found a failure. The write is dropped and the command
    // finishes, so the exit code still answers the question that was asked.
    if STDOUT_CLOSED.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let mut o = std::io::stdout().lock();
    let mut write = || -> std::io::Result<()> {
        o.write_all(s.as_bytes())?;
        o.write_all(b"\n")
    };
    match write() {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            STDOUT_CLOSED.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        }
        other => other,
    }
}

/// Set once a write to stdout saw `EPIPE`; later writes are skipped rather than
/// retried, and the command's own result decides the exit status.
static STDOUT_CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn done(failed: bool) -> ExitCode {
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
