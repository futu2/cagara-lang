//! `cagara.toml`: the project defaults a command reads before its flags.
//!
//! A project has facts a single source file cannot carry: which target the tree
//! is for, and where its build's artifacts go. Passing them on every invocation
//! (`--dialect postgres --out build/sql`) makes a Makefile the only record of
//! them; the manifest puts them where a reader of the repository finds it.
//!
//! The file is small on purpose. It holds the two things a flag would otherwise
//! repeat — a default dialect and the directory `cagara build` writes to — and
//! nothing the sources already say. A parameter is **not** here: a
//! `(param "name" : t)` is declared and typed at its use, and its value is
//! supplied per run with `--param`, so no project-wide value can disagree with
//! the type the source stated. A flag still wins over the file, and
//! `--no-config` ignores the file for one run.
//!
//! ```toml
//! [defaults]
//! dialect = "postgres"
//!
//! [build]
//! out = "build/sql"
//! ```
//!
//! The name is `cagara.toml`, looked for in the starting directory and then in
//! each directory above it. The CLI starts at the working directory rather than
//! at each source because one run has one dialect: a tree whose files live in
//! several directories still builds to one target. A relative `[build] out` is
//! resolved against the manifest's own directory, so a command run deeper in the
//! tree writes to the same place.
//!
//! The language server reads the same manifest when the editor did not name a
//! dialect, so a project's `dialect` is one fact rather than two: the CLI and
//! the editor's diagnostics compile for the same target. `cagara fmt` still does
//! not read it — a formatting pass has no run to take a dialect from.
//!
//! This crate owns the discovery, the parse, and the validation so those answers
//! cannot drift between the two callers. It is not part of the compiler: nothing
//! below `cagara-cli`/`cagara-lsp` depends on it.

use cagara_dialect::Dialect;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The file a project states its defaults in.
pub const FILE_NAME: &str = "cagara.toml";

/// The manifest as it is written.
///
/// Unknown keys are refused: a misspelled `[defualts]` that was ignored would
/// leave the run compiling for ANSI while the file says PostgreSQL, which is the
/// one mistake a compiler should never make quietly.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    defaults: Defaults,
    #[serde(default)]
    build: Build,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Defaults {
    /// The target a run compiles for when `--dialect` is absent. A name the
    /// backend does not know is an error here, not a fallback to ANSI.
    dialect: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Build {
    /// The directory `cagara build --out` writes to when the flag is absent.
    out: Option<String>,
}

/// The configuration a run uses, reduced to the facts a command asks for.
#[derive(Debug, Default)]
pub struct Loaded {
    /// The manifest that was read, when there was one.
    pub path: Option<PathBuf>,
    /// The dialect the file names, already validated.
    pub dialect: Option<Dialect>,
    /// `[build] out`, already resolved against the manifest's directory.
    pub build_out: Option<PathBuf>,
}

/// Read the manifest a run should use, starting at the working directory.
pub fn load(no_config: bool) -> Result<Loaded, String> {
    let cwd =
        std::env::current_dir().map_err(|e| format!("cannot read the working directory: {e}"))?;
    load_from(&cwd, no_config)
}

/// Read the manifest a run should use, starting at `start` and walking up.
///
/// `start` is a directory, not a file: the search is the same one a tool run in
/// that directory would do, which is what makes the language server's answer
/// agree with the CLI's when both start in the project root.
///
/// A file that exists and does not parse is an error, not a silent fallback:
/// the user wrote it, and a wrong dialect is a wrong compile.
pub fn load_from(start: &Path, no_config: bool) -> Result<Loaded, String> {
    let path = if no_config { None } else { find(start) };
    let Some(path) = path else {
        return Ok(Loaded::default());
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let config: Config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    validate(&config, &path)?;
    let dialect = config
        .defaults
        .dialect
        .as_deref()
        .and_then(cagara_dialect::dialect);
    let base = path
        .parent()
        .map_or_else(|| start.to_path_buf(), Path::to_path_buf);
    let build_out = config.build.out.as_ref().map(|out| base.join(out));
    Ok(Loaded {
        path: Some(path),
        dialect,
        build_out,
    })
}

/// The nearest `cagara.toml` at or above `start`.
fn find(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|dir| dir.join(FILE_NAME))
        .find(|candidate| candidate.is_file())
}

/// Refuse a manifest whose values a run could not honour.
fn validate(config: &Config, path: &Path) -> Result<(), String> {
    if let Some(name) = &config.defaults.dialect {
        if cagara_dialect::dialect(name).is_none() {
            return Err(format!(
                "{}: unknown dialect `{name}`; the targets are {}",
                path.display(),
                cagara_dialect::DIALECT_NAMES.join(", ")
            ));
        }
    }
    if let Some(out) = &config.build.out {
        if out.is_empty() {
            return Err(format!(
                "{}: `build.out` is empty; name a directory or drop the key",
                path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// The search starts at the named directory and goes up, not down.
    #[test]
    fn the_manifest_is_found_above_the_starting_directory() {
        let dir = tempfile::tempdir().expect("temp dir");
        let nested = dir.path().join("a/b");
        std::fs::create_dir_all(&nested).expect("nested");
        let manifest = dir.path().join(FILE_NAME);
        std::fs::write(&manifest, "[defaults]\ndialect = \"postgres\"\n").expect("manifest");
        assert_eq!(find(&nested).as_deref(), Some(manifest.as_path()));
    }

    #[test]
    fn no_manifest_finds_none() {
        let dir = tempfile::tempdir().expect("temp dir");
        // The temp directory's ancestors are the system's, and none of them is a
        // project: a machine with a stray `cagara.toml` in `/` would make this
        // test meaningless, so the assertion is the count relative to the tree.
        let found = find(dir.path());
        assert!(found.is_none() || !found.unwrap().starts_with(dir.path()));
    }

    #[test]
    fn a_manifest_is_reduced_to_the_facts_a_run_asks_for() {
        let dir = tempfile::tempdir().expect("temp dir");
        let manifest = dir.path().join(FILE_NAME);
        std::fs::write(
            &manifest,
            "[defaults]\ndialect = \"duckdb\"\n[build]\nout = \"sql\"\n",
        )
        .expect("manifest");
        let loaded = load_from(dir.path(), false).expect("the manifest parses");
        assert_eq!(loaded.dialect, Some(Dialect::DuckDb));
        assert_eq!(loaded.path.as_deref(), Some(manifest.as_path()));
        // `out` is relative to the manifest's own directory, not the process's.
        assert_eq!(loaded.build_out, Some(dir.path().join("sql")));
    }

    /// `--no-config` is one run without the file, not an error about it.
    #[test]
    fn no_config_ignores_a_broken_manifest() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join(FILE_NAME), "not toml").expect("manifest");
        let loaded = load_from(dir.path(), true).expect("ignored");
        assert!(loaded.path.is_none());
        assert!(loaded.dialect.is_none());
    }

    /// The same validation the CLI performs runs here, so the language server
    /// cannot accept a target the CLI refuses.
    #[test]
    fn an_unknown_dialect_is_an_error_and_not_a_fallback() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join(FILE_NAME),
            "[defaults]\ndialect = \"postgress\"\n",
        )
        .expect("manifest");
        let error = load_from(dir.path(), false).expect_err("unknown dialect");
        assert!(error.contains("unknown dialect `postgress`"), "{error}");
        assert!(
            error.contains("postgres"),
            "the targets are listed: {error}"
        );
    }

    /// A misspelled section is refused rather than silently ignored.
    #[test]
    fn an_unknown_key_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join(FILE_NAME),
            "[defualts]\ndialect = \"postgres\"\n",
        )
        .expect("manifest");
        let error = load_from(dir.path(), false).expect_err("unknown section");
        assert!(
            error.contains("defualts") || error.contains("unknown field"),
            "{error}"
        );
    }
}
