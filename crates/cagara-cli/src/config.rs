//! `cagara.toml`: the project defaults a command reads before its flags.
//!
//! A project has two facts a single source file cannot carry: which target the
//! tree is for, and the values its definitions leave to the caller. Passing them
//! on every invocation (`--dialect postgres --param rows_n=5`) makes a Makefile
//! the only record of them; the manifest puts them where a reader of the
//! repository finds them.
//!
//! The file is small on purpose. It holds the three things a flag would otherwise
//! repeat — a default dialect, project parameters, and the directory `cagara
//! build` writes to — and nothing the sources already say. A flag still wins over
//! the file, and `--no-config` ignores the file for one run.
//!
//! ```toml
//! [defaults]
//! dialect = "postgres"
//!
//! [params]
//! rows_n = 5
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
//! A parameter is a **definition**, exactly as `--param` writes one: the file may
//! declare it with a default (`rows_n : int = 5`) and the manifest supplies the
//! value while keeping the declared type, or the manifest supplies the whole
//! definition. A name the file defines some other way is replaced by the
//! parameter, which is the behaviour `--param` already has.
//!
//! Nothing here is read by `cagara fmt` (formatting does not need definitions) or
//! by the language server (it reads the workspace, not the command line). That is
//! a boundary, not an oversight: an editor session has no run to take a dialect
//! from.

use serde::Deserialize;
use std::collections::BTreeMap;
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
    params: BTreeMap<String, toml::Value>,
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
    /// Every parameter as `(name, "name = literal")`, in name order. The text is
    /// the form [`crate::open_with_injection`] reads, which is also the form
    /// `--param` writes, so the two merge without a second representation.
    pub(crate) params: Vec<(String, String)>,
    /// `[build] out`, already resolved against the manifest's directory.
    pub(crate) build_out: Option<PathBuf>,
    /// The file that was read, for a message that has to name it.
    pub(crate) path: Option<PathBuf>,
}

impl Loaded {
    /// The parameters as one block of definitions, ready to append to a source.
    pub(crate) fn params_text(&self) -> String {
        self.params
            .iter()
            .map(|(_, definition)| definition.as_str())
            .collect()
    }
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
            params: Vec::new(),
            build_out: None,
            path: None,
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
    let params = config
        .params
        .iter()
        .map(|(name, value)| {
            let literal =
                literal(value).map_err(|e| format!("{}: `params.{name}` {e}", path.display()))?;
            Ok((name.clone(), format!("{name} = {literal}\n")))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let base = path.parent().map_or_else(|| cwd.clone(), Path::to_path_buf);
    Ok(Loaded {
        dialect,
        params,
        build_out: config.build.out.as_ref().map(|out| base.join(out)),
        path: Some(path),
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
    for (name, value) in &config.params {
        if !crate::is_identifier(name) {
            return Err(format!(
                "{}: `params.{name}` is not a definition name",
                path.display()
            ));
        }
        literal(value).map_err(|e| format!("{}: `params.{name}` {e}", path.display()))?;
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

/// The Cagara literal a TOML scalar denotes.
///
/// A string is always quoted, because that is what a TOML string is; a number
/// and a boolean keep their type. A float keeps its `.0`, so `rows = 1.0` does
/// not come back as the integer `1`.
fn literal(value: &toml::Value) -> Result<String, String> {
    match value {
        toml::Value::String(s) if s.contains('\r') => {
            Err("contains a carriage return, which a Cagara string literal cannot spell".into())
        }
        toml::Value::String(s) => Ok(quote(s)),
        toml::Value::Integer(i) => Ok(i.to_string()),
        toml::Value::Float(f) if f.is_finite() => Ok(if f.fract() == 0.0 {
            format!("{f:.1}")
        } else {
            f.to_string()
        }),
        toml::Value::Float(f) => Err(format!("is not a Cagara number: `{f}`")),
        toml::Value::Boolean(b) => Ok(b.to_string()),
        toml::Value::Datetime(_) => {
            Err("is a datetime; write a string and let the signature widen it".into())
        }
        other => Err(format!(
            "must be a string, number or boolean, not {}",
            match other {
                toml::Value::Array(_) => "an array",
                toml::Value::Table(_) => "a table",
                _ => "that value",
            }
        )),
    }
}

/// A string as a Cagara literal. The four escapes the language defines are the
/// four a literal may contain; anything else is kept as written.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn value(text: &str) -> toml::Value {
        text.parse().expect("a TOML value")
    }

    /// A float stays a float: `1` would be read back as an `int`.
    #[test]
    fn a_whole_float_keeps_its_decimal_point() {
        assert_eq!(literal(&value("1.0")).unwrap(), "1.0");
        assert_eq!(literal(&value("1.5")).unwrap(), "1.5");
        assert_eq!(literal(&value("1")).unwrap(), "1");
    }

    /// A string is a string, even when it looks like a number: the file said
    /// `"5"`, and silently compiling `5` would change the type the run sees.
    #[test]
    fn a_string_is_quoted_even_when_it_looks_numeric() {
        assert_eq!(literal(&value("\"5\"")).unwrap(), "\"5\"");
        assert_eq!(literal(&value("true")).unwrap(), "true");
        assert_eq!(literal(&value("\"a\\nb\"")).unwrap(), "\"a\\nb\"");
    }

    #[test]
    fn an_array_is_not_a_parameter() {
        let e = literal(&value("[1, 2]")).unwrap_err();
        assert!(e.contains("not an array"), "{e}");
    }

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
