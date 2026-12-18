//! `cagara <file.cagara|-> [--dialect NAME] [--only DEF|alias.DEF] [--arg VALUE]…
//! [--param NAME=VALUE]… [--bind] [--pretty] [--optimize] [--types] [--list]
//! [--no-config]`
//! `cagara fmt [--check] <files...|->`
//! `cagara doc <path...|-> [--json] | --prelude | --check`
//! `cagara build [--json] [--out DIR] <path>...`
//! `cagara lsp`
//! `cagara completions <shell>`
//!
//! The command line is parsed by `clap`; help, version and usage errors come
//! from the command definitions below.
//!
//! Prints the SQL for the root file's `main` definition, or with `--only`
//! another definition; `--types` prints inferred types instead. A file without
//! `main` is a library and prints nothing. `cagara fmt` formats files in place.
//! `cagara doc` prints the reference a file carries in its `---` and `--!`
//! comments. `cagara build` prints every root query under a path, for a build
//! system rather than a reader. `cagara lsp` runs the language server over stdio.

mod build;
mod check;
mod doc;
mod fmt;
mod walk;

use cagara_hir::check::SchemeView;
use cagara_hir::{compile_checked_with, TypeCheck, Workspace};
use cagara_sql::Dialect;
use clap::{error::ErrorKind, Args, CommandFactory, Parser, Subcommand};
use clap_complete::{generate, Shell};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const ABOUT: &str = "A small typed query language that compiles to SQL";

const AFTER_HELP: &str = "\
`--param NAME=VALUE` supplies a typed `param` use with a literal value;
`--bind` emits the target's placeholder instead. `--no-config` ignores
`cagara.toml` for this run; without it the nearest file at or above the
working directory supplies the default dialect and the build output directory.";

/// What this binary is, beyond its version: the commit it was built from, the
/// profile, the target and the time. The language server logs it on startup.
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

/// The command line, with the bare-file compile form as the default command.
#[derive(Parser)]
#[command(
    name = "cagara",
    version,
    about = ABOUT,
    after_help = AFTER_HELP,
    args_conflicts_with_subcommands = true,
    subcommand_precedence_over_arg = true,
    propagate_version = true
)]
struct Cli {
    #[command(flatten)]
    compile: CompileArgs,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Format source files in place
    #[command(display_name = "cagara")]
    Fmt(FmtArgs),
    /// Print the documentation source files carry
    #[command(display_name = "cagara")]
    Doc(DocArgs),
    /// Report every source file that does not check
    #[command(display_name = "cagara")]
    Check(CheckArgs),
    /// Emit SQL for every query under a path
    #[command(display_name = "cagara")]
    Build(BuildArgs),
    /// Run the language server over stdio
    #[command(display_name = "cagara")]
    Lsp(LspArgs),
    /// Print a shell completion script
    #[command(display_name = "cagara")]
    Completions(CompletionsArgs),
}

/// The compile command: `cagara <file>`.
#[derive(Args)]
struct CompileArgs {
    /// A Cagara source file, or `-` to read standard input
    #[arg(value_name = "FILE")]
    file: Option<PathBuf>,
    /// Target SQL dialect
    #[arg(
        long,
        value_name = "NAME",
        value_parser = parse_dialect,
        allow_hyphen_values = true
    )]
    dialect: Option<Dialect>,
    /// Compile only this definition (or `alias.name` from an imported module)
    #[arg(
        long,
        value_name = "DEF|alias.DEF",
        value_parser = parse_only,
        allow_hyphen_values = true
    )]
    only: Option<String>,
    /// Pass a literal argument to the selected definition
    #[arg(
        long = "arg",
        value_name = "VALUE",
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    arg_values: Vec<String>,
    /// Pretty-print the SQL
    #[arg(long)]
    pretty: bool,
    /// Run the SQL optimizer after lowering
    #[arg(long)]
    optimize: bool,
    /// Print inferred types instead of SQL
    #[arg(long)]
    types: bool,
    /// Print every query definition, not just the entry point
    #[arg(long)]
    list: bool,
    /// Supply a typed `(param "name" : t)` use with a literal value
    #[arg(
        long = "param",
        value_name = "NAME=VALUE",
        action = clap::ArgAction::Append,
        value_parser = parse_param_arg,
        allow_hyphen_values = true
    )]
    params: Vec<ParamArg>,
    /// Emit the target's placeholders for `param` uses instead of values
    #[arg(long)]
    bind: bool,
    /// Ignore `cagara.toml` for this run
    #[arg(long)]
    no_config: bool,
}

/// One `--param name=value` flag, already split and validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParamArg {
    pub(crate) name: String,
    pub(crate) value: String,
}

#[derive(Args)]
pub(crate) struct FmtArgs {
    /// Report files that are not formatted instead of rewriting them
    #[arg(long)]
    pub(crate) check: bool,
    /// Files or directories to format (`-` reads standard input)
    #[arg(value_name = "FILE", required = true)]
    pub(crate) files: Vec<PathBuf>,
}

#[derive(Args)]
pub(crate) struct DocArgs {
    /// Document the built-in prelude
    #[arg(long)]
    pub(crate) prelude: bool,
    /// Report definitions with no doc comment (warns only)
    #[arg(long)]
    pub(crate) check: bool,
    /// Print JSON instead of Markdown
    #[arg(long)]
    pub(crate) json: bool,
    /// Ignore `cagara.toml` for this run
    #[arg(long)]
    pub(crate) no_config: bool,
    /// Files or directories to document (`-` reads standard input)
    #[arg(value_name = "PATH")]
    pub(crate) paths: Vec<PathBuf>,
}

#[derive(Args)]
pub(crate) struct CheckArgs {
    /// Print the report as one JSON document
    #[arg(long)]
    pub(crate) json: bool,
    /// Ignore `cagara.toml` for this run
    #[arg(long)]
    pub(crate) no_config: bool,
    /// Files or directories to check (default: the working directory)
    #[arg(value_name = "PATH")]
    pub(crate) paths: Vec<PathBuf>,
}

#[derive(Args)]
pub(crate) struct BuildArgs {
    /// Print the report as one JSON document
    #[arg(long)]
    pub(crate) json: bool,
    /// Directory to write one `.sql` file per definition into
    #[arg(long, value_name = "DIR")]
    pub(crate) out: Option<PathBuf>,
    /// Target SQL dialect
    #[arg(
        long,
        value_name = "NAME",
        value_parser = parse_dialect,
        allow_hyphen_values = true
    )]
    pub(crate) dialect: Option<Dialect>,
    /// Supply a typed `(param "name" : t)` use with a literal value
    #[arg(
        long = "param",
        value_name = "NAME=VALUE",
        action = clap::ArgAction::Append,
        value_parser = parse_param_arg,
        allow_hyphen_values = true
    )]
    pub(crate) params: Vec<ParamArg>,
    /// Emit the target's placeholders for `param` uses instead of values
    #[arg(long)]
    pub(crate) bind: bool,
    /// Pretty-print each statement
    #[arg(long)]
    pub(crate) pretty: bool,
    /// Run the SQL optimizer after lowering
    #[arg(long)]
    pub(crate) optimize: bool,
    /// Ignore `cagara.toml` for this run
    #[arg(long)]
    pub(crate) no_config: bool,
    /// Files or directories to build
    #[arg(value_name = "PATH", required = true)]
    pub(crate) paths: Vec<PathBuf>,
}

#[derive(Args)]
pub(crate) struct LspArgs {
    /// Use stdio (the only transport)
    #[arg(long)]
    pub(crate) stdio: bool,
}

#[derive(Args)]
pub(crate) struct CompletionsArgs {
    /// Shell to generate completions for
    #[arg(value_name = "SHELL", value_enum)]
    pub(crate) shell: Shell,
}

fn parse_dialect(name: &str) -> Result<Dialect, String> {
    cagara_sql::dialect(name).ok_or_else(|| {
        format!(
            "unknown dialect `{name}`; the targets are {}",
            cagara_sql::DIALECT_NAMES.join(", ")
        )
    })
}

/// Validate `--only`: a definition name, optionally `alias.name`.
fn parse_only(only: &str) -> Result<String, String> {
    let segments: Vec<&str> = only.split('.').collect();
    if segments.len() > 2 || segments.iter().any(|s| !is_name_segment(s)) {
        return Err(format!(
            "`{only}` is not a definition name: write `DEF` or `alias.DEF`"
        ));
    }
    Ok(only.to_string())
}

fn is_name_segment(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

fn parse_param_arg(flag: &str) -> Result<ParamArg, String> {
    let (name, value) = parse_param(flag)?;
    Ok(ParamArg { name, value })
}

/// Refuse a `--param` name given twice; one name takes one value.
pub(crate) fn params_unique(params: &[ParamArg]) -> Result<Vec<(&str, &str)>, String> {
    let mut out: Vec<(&str, &str)> = Vec::with_capacity(params.len());
    for param in params {
        if out.iter().any(|(name, _)| *name == param.name) {
            return Err(format!(
                "`--param {}` is given more than once; a parameter takes one value",
                param.name
            ));
        }
        out.push((param.name.as_str(), param.value.as_str()));
    }
    Ok(out)
}

fn main() -> ExitCode {
    // A WASI guest starts with `/` as its working directory: preview1 has no
    // way to tell it where the host process was started. The VS Code extension
    // runs the wasm build on behalf of a file in a workspace, so its launcher
    // names that directory here. Without this every relative source path and
    // the search for `cagara.toml` would start at `/`.
    #[cfg(target_os = "wasi")]
    if let Ok(cwd) = std::env::var("CAGARA_WASM_CWD") {
        let _ = std::env::set_current_dir(cwd);
    }
    // Every command runs on a thread with the compiler's documented stack
    // (`cagara_hir::COMPILATION_STACK`), because the work is recursive in the
    // program rather than in a depth counter: checking a chain of definitions,
    // reducing them, and walking the generated SQL with `sqlglot`'s recursive
    // `Expr::transform`. A spawned thread's default is 2 MiB, which a debug build
    // overflows on a `where` of forty terms — and a stack overflow aborts the
    // process instead of producing a diagnostic. Wrapping the whole command means
    // the single-file path, `build`, `doc` and `lsp` all get the same budget as
    // `check`'s workers instead of whatever the platform's main stack happens to
    // be.
    let spawned = std::thread::Builder::new()
        .name("cagara".into())
        .stack_size(cagara_hir::COMPILATION_STACK)
        .spawn(main_inner);
    match spawned {
        Ok(handle) => match handle.join() {
            Ok(result) => finish(result),
            // A panic keeps its exit status and its hook's message: this thread
            // is not the place to swallow one.
            Err(payload) => std::panic::resume_unwind(payload),
        },
        // The thread could not be created at all. Running on the current stack is
        // better than refusing a command that would otherwise work; the budget
        // above is a guarantee where the OS allows one, not a precondition.
        Err(_) => finish(main_inner()),
    }
}

/// The exit status of a finished command, from its `io::Result<ExitCode>`.
fn finish(result: std::io::Result<ExitCode>) -> ExitCode {
    match result {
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
    let cli = match Cli::try_parse_from(std::env::args_os()) {
        Ok(cli) => cli,
        Err(err) => return print_clap_error(err),
    };
    match cli.command {
        Some(Cmd::Fmt(args)) => fmt::run(args),
        Some(Cmd::Doc(args)) => doc::run(args),
        Some(Cmd::Check(args)) => check::run(args),
        Some(Cmd::Build(args)) => build::run(args),
        Some(Cmd::Lsp(args)) => {
            let _ = args.stdio;
            match cagara_lsp::run(BUILD) {
                Ok(()) => Ok(ExitCode::SUCCESS),
                Err(e) => {
                    eprint!("cagara lsp: {e}");
                    Ok(ExitCode::FAILURE)
                }
            }
        }
        Some(Cmd::Completions(args)) => completions(args.shell),
        None => compile_command(cli.compile),
    }
}

/// Print a clap error or help/version text with the command's exit code.
///
/// Help and version are successful output on stdout; a usage error is exit 2
/// on stderr.
fn print_clap_error(err: clap::Error) -> std::io::Result<ExitCode> {
    let code = if err.use_stderr() {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    };
    match err.print() {
        Ok(()) => Ok(code),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(code),
        Err(e) => Err(e),
    }
}

/// A validation error found after parsing: same shape and status as a clap
/// usage error, with the command's usage line.
pub(crate) fn usage_error(message: impl Into<String>) -> std::io::Result<ExitCode> {
    let err = Cli::command().error(ErrorKind::ValueValidation, message.into());
    print_clap_error(err)
}

fn completions(shell: Shell) -> std::io::Result<ExitCode> {
    let mut out = Vec::new();
    let mut cmd = Cli::command();
    generate(shell, &mut cmd, "cagara", &mut out);
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&out) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(ExitCode::SUCCESS),
        Err(e) => Err(e),
    }
}

/// `cagara FILE` options after the CLI and project defaults are resolved.
struct Options {
    file: PathBuf,
    dialect: Dialect,
    only: Option<String>,
    pretty: bool,
    types: bool,
    optimize: bool,
    /// Print every root query, not only the entry point.
    list: bool,
    /// Literal arguments for the selected definition, applied in order.
    values: Vec<String>,
    /// `--param name=value`: the values the file's `(param "name" : t)` uses
    /// take. The type is the source's, so the flag carries only a name and a
    /// value.
    param_values: Vec<(String, String)>,
    /// Emit `param` uses as the target's placeholders instead of literals.
    bind: bool,
    /// The name to label the output with when `--arg` built a call: the
    /// definition the user asked for, not the wrapper.
    label: Option<String>,
}

fn compile_command(args: CompileArgs) -> std::io::Result<ExitCode> {
    let Some(file) = args.file else {
        return usage_error("missing input file");
    };
    // `-` is stdin, spelled as a path the workspace understands.
    let file = if file == Path::new("-") {
        PathBuf::from(STDIN_PATH)
    } else {
        file
    };
    let param_pairs = match params_unique(&args.params) {
        Ok(pairs) => pairs,
        Err(message) => return usage_error(message),
    };
    // The project's defaults sit between a flag and the built-in default: an
    // explicit `--dialect` wins, then `cagara.toml`, then ANSI. A manifest that
    // cannot be read or does not parse fails the run rather than falling back,
    // because the fallback would compile for a target the file did not name.
    let config = match cagara_config::load(args.no_config) {
        Ok(config) => config,
        Err(e) => {
            eprint!("{e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let dialect = args.dialect.or(config.dialect).unwrap_or(Dialect::Ansi);
    let param_values: Vec<(String, String)> = param_pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    let mut opts = Options {
        file,
        dialect,
        only: args.only,
        pretty: args.pretty,
        types: args.types,
        optimize: args.optimize,
        list: args.list,
        values: args.arg_values,
        param_values,
        bind: args.bind,
        label: None,
    };
    // Two requests need a definition that is not in the file: arguments for a
    // definition (`--arg`), and a definition in an imported module
    // (`--only alias.name`). Both are one more line at the end of the file —
    // `__cagara_args = <qualified name> <literal> …` — which needs no compiler
    // support: it is compiled like any other definition, so a bad argument or
    // an unknown name is reported by the ordinary checker.
    let qualified = opts.only.clone().unwrap_or_else(|| ENTRY_POINT.to_string());
    let needs_wrapper = !opts.values.is_empty() || qualified.contains('.');
    if needs_wrapper {
        let body = match call_with_literals(&qualified, &opts.values) {
            Ok(body) => body,
            Err(message) => return usage_error(message),
        };
        opts.only = Some(ARG_ENTRY.to_string());
        opts.label = Some(qualified);
        let ws = match open_with_body(&opts.file, &body) {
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

/// Open `path` with one extra definition: the wrapper `--arg` and a dotted
/// `--only` need.
///
/// A `--param` value is **not** written into the file: `(param "name" : t)` is a
/// use the compiler resolves against the run's values, so a value cannot collide
/// with, or silently redefine, a definition the file already has.
pub(crate) fn open_with_body(path: &Path, body: &str) -> std::io::Result<Workspace> {
    let mut text = String::new();
    if path == Path::new(STDIN_PATH) {
        std::io::stdin().read_to_string(&mut text)?;
    } else {
        text = std::fs::read_to_string(path)?;
    }
    // A BOM is transport metadata: the workspace strips it when it loads a file,
    // but this path builds the text itself and hands it to `open_with`.
    let mut text = cagara_syntax::strip_bom(&text).to_string();
    text.push_str(&format!("\n{ARG_ENTRY} = {body}\n"));
    Ok(Workspace::open_with(path, text))
}

/// Whether `s` is a definition name: an ASCII letter or `_`, then letters,
/// digits and `_`. The same rule a `param` name's spelling uses in the checker,
/// so a name `--param` accepts cannot be one the source cannot declare.
fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The `-- params: …` comment for a bind-mode statement, or nothing.
///
/// A host needs to know which value each placeholder takes, and the line is a
/// comment so the output stays one runnable statement. Printed by `cagara` and
/// written above a `cagara build` artifact, so the shape is written once.
pub(crate) fn params_comment(params: &[cagara_sql::BoundParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let list = params
        .iter()
        .map(|p| format!("{} {} : {}", p.placeholder, p.name, p.ty))
        .collect::<Vec<_>>()
        .join(", ");
    format!("-- params: {list}\n")
}

/// `--param name=value`: the value supplied for one `(param "name" : t)` use.
///
/// The type is the source's, not the flag's — a `param` declares it at the use —
/// so the flag carries only a name and a value. The value stays text: the
/// compiler converts it at the type the use gave it, which is where a value that
/// does not fit is reported, against the flag that supplied it.
pub(crate) fn parse_param(flag: &str) -> Result<(String, String), String> {
    let Some((name, value)) = flag.split_once('=') else {
        return Err(format!(
            "`--param {flag}` needs a value: write `--param name=value`"
        ));
    };
    if !is_identifier(name) {
        return Err(format!(
            "`--param` needs a parameter name, and `{name}` is not one"
        ));
    }
    Ok((name.to_string(), value.to_string()))
}

/// The call `--arg` writes: `definition value value …`.
///
/// Every argument is written as a Cagara literal, never as raw user text.
/// Numeric-looking values are canonicalized through their parsed value and
/// parenthesized, because `f -1` reads as `f - 1` and `1e5` is not a float
/// token in this language (its float needs a decimal point). Non-finite
/// numbers are strings here: SQL has no literal for them, and the `--param`
/// path reports them against the use's type instead.
fn call_with_literals(selected: &str, values: &[String]) -> Result<String, String> {
    let mut call = String::from(selected);
    for value in values {
        call.push(' ');
        if value == "true" || value == "false" {
            call.push_str(value);
            continue;
        }
        if let Ok(n) = value.parse::<i64>() {
            call.push_str(&format!("({n})"));
            continue;
        }
        if let Ok(f) = value.parse::<f64>() {
            if f.is_finite() {
                call.push_str(&format!("({})", float_literal(f)));
                continue;
            }
        }
        call.push('"');
        for c in value.chars() {
            match c {
                '\\' => call.push_str("\\\\"),
                '"' => call.push_str("\\\""),
                '\n' => call.push_str("\\n"),
                '\t' => call.push_str("\\t"),
                '\r' => {
                    return Err(
                        "`--arg` cannot carry a carriage return: Cagara's string literals end at \
                         a line break"
                            .into(),
                    )
                }
                other => call.push(other),
            }
        }
        call.push('"');
    }
    Ok(call)
}

/// The shortest text that round-trips a finite `f64`, shaped like Cagara's
/// float token: an exponent gets a decimal point before it (`1.0e300`).
fn float_literal(value: f64) -> String {
    let text = format!("{value:?}");
    match text.find(['e', 'E']) {
        Some(index) if !text[..index].contains('.') => {
            format!("{}.0{}", &text[..index], &text[index..])
        }
        _ => text,
    }
}

/// Why a `main` the file declares is not a query.
enum EntryPointFailure {
    /// `main` is a function that still takes arguments. That is the shape of a
    /// partially applied query helper (`main = f x` where `f` takes two), and
    /// the useful words are the ones that name the missing arguments — the
    /// whole arrow of a wide row is not.
    Function { arity: usize },
    /// `main` is another value; its printed type, kept short.
    Value(String),
}

/// The printed type of `main` when it exists, is well typed, and is not a
/// query. `None` means there is nothing to report: no `main`, a query, or a
/// definition whose own diagnostic already explains the problem.
fn main_that_is_not_a_query(ws: &Workspace, tc: &TypeCheck) -> Option<EntryPointFailure> {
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
        _ => match tc.function_arity(ws.root, def) {
            Some(arity) => Some(EntryPointFailure::Function { arity }),
            None => Some(EntryPointFailure::Value(short_type(
                tc.type_of(ws.root, def).unwrap_or("?"),
            ))),
        },
    }
}

/// A type small enough to put in one sentence.
///
/// A wide row is the common reason this message used to be unreadable: the
/// type of a table is hundreds of characters, and the sentence around it was
/// one line. The message is about the *shape* of the entry point, not about its
/// columns, so cut it rather than print a screen of them.
fn short_type(ty: &str) -> String {
    const LIMIT: usize = 180;
    if ty.chars().count() <= LIMIT {
        return ty.to_string();
    }
    let cut: String = ty.chars().take(LIMIT).collect();
    format!("{cut}…")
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
    // The erasure check runs in bind mode: it is the same pipeline, and it
    // needs no values, so `--types` answers for a file whose parameters are left
    // to the run.
    for e in compile_checked_with(ws, tc, &[], true)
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
    let values: Vec<(&str, &str)> = opts
        .param_values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let compiled = compile_checked_with(ws, tc, &values, opts.bind);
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
        if let Some(failure) = main_that_is_not_a_query(ws, tc) {
            match failure {
                EntryPointFailure::Function { arity } => eprint!(
                    "{shown}: error: `main` must be a query, but this is a function that still \
                     takes {arity} argument{}: apply it fully (`main = …`), or omit `main` if \
                     the file is a library",
                    if arity == 1 { "" } else { "s" }
                ),
                EntryPointFailure::Value(ty) => eprint!(
                    "{shown}: error: `main` must be a query, found `{ty}`; a file without a query \
                     entry point should omit `main` to be a library"
                ),
            }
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
        match cagara_sql::compile_with_params(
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
            Ok((sql, params)) => {
                // One statement per run: `main`, or the one `--only` named.
                // Nothing separates it from anything, because there is nothing
                // else — the blank line this used to print between queries has
                // no second query to sit between.
                if printed {
                    out("")?;
                }
                let label = opts.label.clone().unwrap_or_else(|| name.clone());
                // Bind mode reports the host's side of the contract above the
                // statement: the placeholders are already in the SQL, and a
                // reader needs to know which value each one takes. The line is a
                // comment, so the output is still one runnable statement.
                let mut block = format!("-- {label}\n");
                block.push_str(&params_comment(&params));
                block.push_str(&format!("{sql};"));
                out(&block)?;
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
        } else if ws.modules[ws.root].module.defs.iter().any(|d| &d.name == o) {
            eprint!("`{o}` is not a query; only query definitions compile");
        } else {
            eprint!("no query definition named `{o}`");
        }
        failed = true;
    }
    Ok(done(failed))
}

/// The text with the workspace's loaded path replaced by the name typed.
///
/// The workspace canonicalizes a path when it loads it, so a diagnostic (and
/// its rendering) carries the absolute one. Replacing the loaded prefix keeps
/// the rest — `:line:col`, the excerpt — untouched. `check` and `build` apply
/// the same replacement to a `Found`, so the rule is written once.
pub(crate) fn rebase_text(text: &str, loaded: &str, shown: &str) -> String {
    if loaded == shown || loaded.is_empty() {
        return text.to_string();
    }
    match text.strip_prefix(loaded) {
        Some(rest) => format!("{shown}{rest}"),
        None => text.to_string(),
    }
}

/// A diagnostic rendered against the path the user typed.
fn rebase_path(d: &cagara_hir::workspace::Diag, loaded: &str, shown: &str) -> String {
    rebase_text(&d.to_string(), loaded, shown)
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
