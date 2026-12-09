//! `cagara build`: every query under a tree, as SQL a build can ship.
//!
//! `cagara q.cagara` answers one question — what does this file's `main` mean —
//! and prints the answer for a human. A build is the batch form of the same
//! question: every root query in every source under the paths given, in one
//! deterministic order, as text a program can write to disk. That is the shape a
//! CI job, a generated `schema/` directory, or a scheduler wants; `main` is a
//! convention for reading one file, and a tree of sources has no single one.
//!
//! Three output shapes, one per consumer:
//!
//! * the default prints one `-- path: name` block per query, the same block
//!   `cagara q.cagara --only name` prints, labelled with the file it came from;
//! * `--json` is **one** document for the whole run, diagnostics included, so a
//!   build system needs no second parser and a failed run still has an answer on
//!   stdout;
//! * `--out DIR` writes one file per definition, named
//!   `<source stem>.<definition>.sql`.
//!
//! The two flags compose: `--json --out DIR` writes the files and prints a
//! manifest that names them.
//!
//! A definition is built when it *is* a query; a scalar helper, a stage, or a
//! table declaration contributes nothing, so a file of declarations is a library
//! and a build over it is silent success. A file that does not check contributes
//! its diagnostics instead, and a diagnostic is an error only when its severity
//! says so — a warning is reported and the build still succeeds.
//!
//! Paths are walked exactly as `cagara check` and `cagara fmt` walk one, so the
//! three commands cannot disagree about what a directory means. `build` reads
//! files only: stdin is one program, not a tree.
//!
//! The run takes its defaults from `cagara.toml` (`config`), so a project states
//! its dialect, its parameters and its output directory once. `--dialect`,
//! `--out` and `--no-config` are the per-run exceptions.

use crate::check::Found;
use crate::{config, display, done, eprint, out, usage, USAGE};
use cagara_hir::{check, compile_checked_with, Workspace};
use cagara_sql::Dialect;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// `cagara build` options, parsed and validated.
struct Options {
    /// The sources the user named: files, or directories to walk.
    paths: Vec<PathBuf>,
    /// The `--dialect` flag, when it was given: the manifest and ANSI fill in
    /// otherwise.
    dialect: Option<Dialect>,
    pretty: bool,
    optimize: bool,
    /// One JSON document on stdout, instead of text blocks.
    json: bool,
    /// Write one `.sql` per definition under this directory.
    out: Option<PathBuf>,
    /// `--param name=value`: values for the sources' `(param "name" : t)` uses.
    param_values: Vec<(String, String)>,
    /// Emit placeholders rather than literals.
    bind: bool,
    /// Ignore `cagara.toml` for this run.
    no_config: bool,
}

/// What parsing the arguments produced.
enum Parsed {
    Options(Options),
    /// `--help`: print the usage text and succeed.
    Help,
    /// A usage error: print the message and the usage text, exit 2.
    Usage(String),
}

/// One built query: what to call it and the statement it lowers to.
struct BuiltQuery {
    name: String,
    /// The statement with its terminating `;`. A file gets one `\n` after it,
    /// which stdout already adds; the JSON carries the statement alone.
    sql: String,
    /// The bind parameters the statement expects, in placeholder order. Empty
    /// in literal mode.
    params: Vec<cagara_sql::BoundParam>,
    /// The path `--out` wrote, as displayed; `None` when no file was written.
    output: Option<String>,
}

/// One source file the run looked at.
struct Built {
    /// The source as the user's path names it, which is what reports show.
    path: String,
    /// The queries the file defines, in source order.
    queries: Vec<BuiltQuery>,
    /// Everything the compiler said about it: warnings and errors, at whatever
    /// stage produced them.
    diagnostics: Vec<Found>,
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> io::Result<ExitCode> {
    let opts = match parse(args) {
        Parsed::Options(opts) => opts,
        Parsed::Help => return out(USAGE).map(|()| ExitCode::SUCCESS),
        Parsed::Usage(message) => return Ok(usage(&message)),
    };
    // The project's defaults sit between a flag and the built-in default.
    let config = match config::load(opts.no_config) {
        Ok(config) => config,
        Err(e) => {
            eprint!("{e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let dialect = opts.dialect.or(config.dialect).unwrap_or(Dialect::Ansi);
    let out_dir = opts.out.clone().or(config.build_out);
    // A path means the sources under it, exactly as `cagara check` and `cagara
    // fmt` read one. Two paths that name the same file — `src` and `src/q.cagara`
    // — are one build of that file, not two.
    let mut files: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut failed = false;
    let mut path_errors: Vec<Found> = Vec::new();
    for path in &opts.paths {
        match crate::walk::sources_under(path) {
            Ok(found) if found.is_empty() => {
                eprint!("{}: no `.cagara` files under it", path.display());
            }
            Ok(found) => {
                for file in found {
                    let key = std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
                    if seen.insert(key) {
                        files.push(file);
                    }
                }
            }
            Err(e) => {
                // The walk did not see the tree the user named. That is a failure
                // of the whole run, but the other paths are still worth building,
                // and a JSON run still has to account for it — so it is a report
                // like any other, with no position.
                failed = true;
                path_errors.push(Found::path_error(
                    &path.display().to_string(),
                    e.to_string(),
                ));
            }
        }
    }

    let mut built: Vec<Built> = files
        .iter()
        .map(|file| build_file(file, &file.display().to_string(), &opts, dialect))
        .collect();

    // One diagnostic, once: a file that imports another sees that file's errors
    // too, so the same report arrives from both workspaces. The key is the whole
    // rendered object, because two different problems can share a position.
    let mut diagnostics: Vec<Found> = path_errors;
    let mut seen_reports: HashSet<String> = HashSet::new();
    for source in &built {
        for found in &source.diagnostics {
            if seen_reports.insert(found.value().to_string()) {
                failed |= found.fails();
                diagnostics.push(found.clone());
            }
        }
    }

    if let Some(dir) = &out_dir {
        failed |= write_artifacts(&mut built, dir)?;
    }

    if opts.json {
        out(&json_document(&built, dialect, &diagnostics))?;
    } else {
        if out_dir.is_none() {
            let mut printed = false;
            for source in &built {
                for query in &source.queries {
                    if printed {
                        out("")?;
                    }
                    let mut block = format!("-- {}: {}\n", source.path, query.name);
                    if !query.params.is_empty() {
                        let list = query
                            .params
                            .iter()
                            .map(|p| format!("{} {} : {}", p.placeholder, p.name, p.ty))
                            .collect::<Vec<_>>()
                            .join(", ");
                        block.push_str(&format!("-- params: {list}\n"));
                    }
                    block.push_str(&query.sql);
                    out(&block)?;
                    printed = true;
                }
            }
        }
        // In JSON mode the diagnostics are in the document, where a machine
        // reads them; printing them again on stderr would be the same answer in
        // two formats.
        for found in &diagnostics {
            eprint!("{}", found.text());
        }
    }
    Ok(done(failed))
}

/// Build every query of one source.
///
/// The diagnostics are returned rather than printed so the caller can dedupe a
/// report that arrives from two files' workspaces, and so a JSON run can put
/// them in the document.
fn build_file(file: &Path, shown: &str, opts: &Options, dialect: Dialect) -> Built {
    let ws = Workspace::open(file);
    let loaded = ws.modules[ws.root].path.display().to_string();
    let mut diagnostics = Vec::new();
    if !ws.diags.is_empty() {
        for d in &ws.diags {
            push_diag(&ws, &mut diagnostics, d, &loaded, shown);
        }
        return Built {
            path: shown.to_string(),
            queries: Vec::new(),
            diagnostics,
        };
    }
    let tc = check(&ws);
    for e in tc.errors() {
        push_diag(&ws, &mut diagnostics, &e.diag, &loaded, shown);
    }
    for w in tc.warnings() {
        push_diag(&ws, &mut diagnostics, &w.diag, &loaded, shown);
    }
    let options = cagara_sql::Options {
        dialect,
        pretty: opts.pretty,
        optimize: opts.optimize,
    };
    let values: Vec<(&str, &str)> = opts
        .param_values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let mut queries = Vec::new();
    for query in &compile_checked_with(&ws, &tc, &values, opts.bind).queries {
        match &query.result {
            Ok(rel) => match cagara_sql::compile_with_params(rel, options) {
                Ok((sql, params)) => queries.push(BuiltQuery {
                    name: query.name.clone(),
                    sql: format!("{sql};"),
                    params,
                    output: None,
                }),
                Err((loc, message)) => {
                    let d = crate::lowering_diag(&ws, &query.name, loc, message);
                    push_diag(&ws, &mut diagnostics, &d, &loaded, shown);
                }
            },
            Err(d) => push_diag(&ws, &mut diagnostics, d, &loaded, shown),
        }
    }
    Built {
        path: shown.to_string(),
        queries,
        diagnostics,
    }
}

/// Record one diagnostic as the command reports it: at the path the user typed,
/// not the canonical one the workspace loaded.
fn push_diag(
    ws: &Workspace,
    found: &mut Vec<Found>,
    d: &cagara_hir::workspace::Diag,
    loaded: &str,
    shown: &str,
) {
    let mut f = Found::from_diag(ws, d);
    f.rebase(loaded, shown);
    found.push(f);
}

/// Write one file per query and record where each went.
///
/// The name is `<source stem>.<definition>.sql`, so `examples/report.cagara`'s
/// `revenue` is `report.revenue.sql`. A stem collision is a hard error rather
/// than a last-writer-wins overwrite: two sources called `report.cagara` in
/// different directories are two different reports, and picking one silently is
/// the kind of answer a build must not give. Returns whether the run failed.
fn write_artifacts(built: &mut [Built], dir: &Path) -> io::Result<bool> {
    // Every planned file name, with the source that wants it, in walk order.
    let mut plan: Vec<(String, usize, usize)> = Vec::new();
    // Ordered by name so two runs report collisions in the same order.
    let mut claims: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (fi, source) in built.iter().enumerate() {
        for (qi, query) in source.queries.iter().enumerate() {
            let name = artifact_name(&source.path, &query.name);
            claims
                .entry(name.clone())
                .or_default()
                .push(source.path.clone());
            plan.push((name, fi, qi));
        }
    }
    let mut failed = false;
    let mut collided: HashSet<String> = HashSet::new();
    for (name, sources) in &claims {
        if sources.len() < 2 {
            continue;
        }
        failed = true;
        collided.insert(name.clone());
        eprint!(
            "error: `{name}` is wanted by {}; build them separately or rename one source",
            sources.join(", ")
        );
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(io::Error::new(e.kind(), format!("{}: {e}", dir.display())));
    }
    for (name, fi, qi) in plan {
        if collided.contains(&name) {
            continue;
        }
        let path = dir.join(&name);
        // A bind artifact carries the host's parameter list in a comment: the
        // placeholders are in the SQL, and the file is meant to be run.
        let query = &built[fi].queries[qi];
        let mut text = String::new();
        if !query.params.is_empty() {
            let list = query
                .params
                .iter()
                .map(|p| format!("{} {} : {}", p.placeholder, p.name, p.ty))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("-- params: {list}\n"));
        }
        text.push_str(&query.sql);
        text.push('\n');
        match std::fs::write(&path, text) {
            Ok(()) => built[fi].queries[qi].output = Some(path.display().to_string()),
            Err(e) => {
                eprint!("{}: {e}", path.display());
                failed = true;
            }
        }
    }
    Ok(failed)
}

/// The file name `--out` gives one definition: `<source stem>.<name>.sql`.
fn artifact_name(source: &str, definition: &str) -> String {
    let stem = Path::new(source)
        .file_stem()
        .map_or_else(|| source.to_string(), |s| s.to_string_lossy().into_owned());
    format!("{stem}.{definition}.sql")
}

/// The whole run as one document.
///
/// Only files that produced a query appear: a library is not an artifact, and a
/// tree of them would make the document mostly empty entries. The diagnostics
/// are top-level because they are not per-file — a file that failed to parse has
/// no queries and is named by its diagnostics — and they are the same objects
/// `check --json` writes, one per line.
fn json_document(built: &[Built], dialect: Dialect, diagnostics: &[Found]) -> String {
    let files: Vec<serde_json::Value> = built
        .iter()
        .filter(|source| !source.queries.is_empty())
        .map(|source| {
            serde_json::json!({
                "path": source.path,
                "queries": source
                    .queries
                    .iter()
                    .map(|query| {
                        serde_json::json!({
                            "name": query.name,
                            "sql": query.sql,
                            "out": query.output,
                            "params": query
                                .params
                                .iter()
                                .map(|p| serde_json::json!({
                                    "name": p.name,
                                    "type": p.ty.to_string(),
                                    "placeholder": p.placeholder,
                                }))
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let diagnostics: Vec<serde_json::Value> = diagnostics.iter().map(Found::value).collect();
    serde_json::to_string_pretty(&serde_json::json!({
        // The document's shape is a contract: a build system parses this
        // instead of running a second parser over the SQL. Bump the number when
        // a field is removed or its meaning changes; adding a field keeps it.
        "version": 1,
        "dialect": cagara_sql::dialect::name(dialect),
        "files": files,
        "diagnostics": diagnostics,
    }))
    .expect("a JSON value always serializes")
}

fn parse(args: impl Iterator<Item = OsString>) -> Parsed {
    let mut dialect_name: Option<String> = None;
    let mut pretty = false;
    let mut optimize = false;
    let mut json = false;
    let mut out = None;
    let mut no_config = false;
    let mut param_values: Vec<(String, String)> = Vec::new();
    let mut bind = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut args = args;
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--json") => json = true,
            Some("--pretty") => pretty = true,
            Some("--optimize") => optimize = true,
            Some("--dialect") => match args.next() {
                Some(value) => match value.into_string() {
                    Ok(value) => dialect_name = Some(value),
                    Err(value) => {
                        return Parsed::Usage(format!(
                            "`--dialect` is not valid UTF-8: `{}`",
                            display(&value)
                        ))
                    }
                },
                None => return Parsed::Usage("`--dialect` needs a value".into()),
            },
            Some("--no-config") => no_config = true,
            Some("--param") => match args.next() {
                Some(value) => match value.into_string() {
                    Ok(value) => match crate::parse_param(&value) {
                        Ok((name, _)) if param_values.iter().any(|(n, _)| *n == name) => {
                            return Parsed::Usage(format!(
                                "`--param {name}` is given more than once; a parameter takes \
                                 one value"
                            ))
                        }
                        Ok((name, value)) => param_values.push((name, value)),
                        Err(e) => return Parsed::Usage(e),
                    },
                    Err(value) => {
                        return Parsed::Usage(format!(
                            "`--param` is not valid UTF-8: `{}`",
                            display(&value)
                        ))
                    }
                },
                None => return Parsed::Usage("`--param` needs name=value".into()),
            },
            Some("--bind") => bind = true,
            Some("--out") => match args.next() {
                Some(value) => out = Some(PathBuf::from(value)),
                None => return Parsed::Usage("`--out` needs a directory".into()),
            },
            Some("-h") | Some("--help") => return Parsed::Help,
            Some("-") => {
                return Parsed::Usage(
                    "`cagara build` reads files and directories, not stdin (build one file with \
                     `cagara -`)"
                        .into(),
                )
            }
            _ if a.to_string_lossy().starts_with('-') => {
                return Parsed::Usage(format!(
                    "unexpected argument `{}` for `cagara build`",
                    display(&a)
                ))
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    let dialect = match &dialect_name {
        Some(name) => match cagara_sql::dialect(name) {
            Some(dialect) => Some(dialect),
            None => {
                return Parsed::Usage(format!(
                    "unknown dialect `{name}`; the targets are {}",
                    cagara_sql::DIALECT_NAMES.join(", ")
                ))
            }
        },
        None => None,
    };
    if paths.is_empty() {
        return Parsed::Usage("`cagara build` needs a file or a directory".into());
    }
    Parsed::Options(Options {
        paths,
        dialect,
        pretty,
        optimize,
        json,
        out,
        param_values,
        bind,
        no_config,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// The artifact name is a pure function of the two names a user sees, so a
    /// test can pin it without a directory.
    #[test]
    fn an_artifact_is_named_by_source_stem_and_definition() {
        assert_eq!(
            artifact_name("examples/report.cagara", "revenue"),
            "report.revenue.sql"
        );
        assert_eq!(artifact_name("q.cagara", "main"), "q.main.sql");
    }
}
