//! `cagara.toml`: the project defaults a command reads before its flags.
//!
//! A project has facts a single source file cannot carry: which target the tree
//! is for, and where its build's artifacts go. Passing them on every invocation
//! (`--dialect postgres --out build/sql`) makes a Makefile the only record of
//! them; the manifest puts them where a reader of the repository finds them.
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
//! The name is `cagara.toml`, looked for in the working directory and then in
//! each directory above it. The search starts at the working directory rather
//! than at each source because one run has one dialect: a tree whose files live
//! in several directories still builds to one target. A relative `[build] out` is
//! resolved against the manifest's own directory, so a command run deeper in the
//! tree writes to the same place.
//!
//! Nothing here is read by `cagara fmt` or by the language server (it reads the
//! workspace, not the command line). That is a boundary, not an oversight: a
//! formatting pass has no run to take a dialect from.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The file a project states its defaults in.
pub(crate) const FILE_NAME: &str = "cagara.toml";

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
pub(crate) struct Loaded {
    /// The dialect the file names, already validated.
    pub(crate) dialect: Option<cagara_sql::Dialect>,
    /// `[build] out`, already resolved against the manifest's directory.
    pub(crate) build_out: Option<PathBuf>,
}

/// Read the manifest a run should use, or the empty one when there is none.
///
/// A file that exists and does not parse is an error, not a silent fallback:
/// the user wrote it, and a wrong dialect is a wrong compile.
pub(crate) fn load(no_config: bool) -> Result<Loaded, String> {
    let cwd =
        std::env::current_dir().map_err(|e| format!("cannot read the working directory: {e}"))?;
    let path = if no_config { None } else { find(&cwd) };
    let Some(path) = path else {
        return Ok(Loaded {
            dialect: None,
            build_out: None,
        });
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let config: Config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    validate(&config, &path)?;
    let dialect = config
        .defaults
        .dialect
        .as_deref()
        .and_then(cagara_sql::dialect);
    let base = path.parent().map_or_else(|| cwd.clone(), Path::to_path_buf);
    Ok(Loaded {
        dialect,
        build_out: config.build.out.as_ref().map(|out| base.join(out)),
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
        if cagara_sql::dialect(name).is_none() {
            return Err(format!(
                "{}: unknown dialect `{name}`; the targets are {}",
                path.display(),
                cagara_sql::DIALECT_NAMES.join(", ")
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
    fn the_manifest_is_found_above_the_working_directory() {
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
}
