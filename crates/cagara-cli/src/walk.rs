//! Finding the sources a command was pointed at.
//!
//! One walk, so `cagara check` and `cagara fmt` cannot disagree about what a
//! directory means.

use ignore::WalkBuilder;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Every `*.cagara` file under `path`, in a stable order. A file path is itself.
///
/// Shared by `cagara check` and `cagara fmt`, which have the same problem: a user
/// points at a tree, and the tool has to find the sources in it exactly once. `fmt`
/// used to read its argument directly, so `cagara fmt examples/` failed with
/// `Is a directory` while `cagara check examples/` worked — a difference with no
/// reason behind it.
///
/// The walk is `ignore`'s, so the repository's `.gitignore` is the list of what is
/// not source: `cagara check .` no longer reads `target/` or `node_modules/`, and
/// a project that ignores a generated directory gets the same answer without the
/// tool knowing the name. It also follows a symlink while detecting a loop, so
/// `ln -s . self` is visited once instead of forty times. The canonical-path set
/// below still dedupes a file reached by two sibling links, which `ignore` does
/// not promise.
pub(crate) fn sources_under(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if !path.is_dir() {
        out.push(path.to_path_buf());
        return Ok(out);
    }
    // Each *file* once, however many paths reach it. The key is the canonical
    // path, and the path *kept* is the first one the sorted walk reached, so what
    // is printed is a path the user typed or one under it.
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let walk = WalkBuilder::new(path)
        // `ignore`'s hidden rule skips dot *files* too, and a `.cagara` a user
        // wrote on purpose is a source. The rule here is the older one: a dot
        // *directory* is an artifact or an editor cache, a dot file is not.
        .hidden(false)
        .filter_entry(|entry| {
            !(entry.path().is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with('.')))
        })
        .git_ignore(true)
        // A global gitignore is the user's machine, not this project; consulting
        // it would make the same tree check differently on two machines.
        .git_global(false)
        .git_exclude(true)
        .parents(true)
        .follow_links(true)
        .sort_by_file_name(|a, b| a.cmp(b))
        .build();
    for entry in walk {
        let entry = match entry {
            // A symlink loop is reported as an error entry rather than walked. The
            // tree is still worth checking, so it is skipped, not fatal. The same
            // goes for a dangling link: it names no source, and a checked tree may
            // legitimately contain one.
            Err(e) if !e.is_io() => continue,
            Err(e)
                if e.io_error()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue
            }
            // Anything else means the walk did not see the tree the user named —
            // a directory it may not read, most of all. Skipping those made
            // `cagara check dir/` exit 0 for a tree it never looked at, which is
            // the one answer a gate must not give.
            Err(e) => return Err(std::io::Error::other(e.to_string())),
            Ok(entry) => entry,
        };
        let file = entry.path();
        if file.extension() != Some(OsStr::new("cagara")) || !file.is_file() {
            continue;
        }
        let key = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        if seen_files.insert(key) {
            out.push(entry.into_path());
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::sources_under;

    /// A gitignored directory is not walked.
    ///
    /// This is what keeps `cagara check .` from reading `target/` and
    /// `node_modules/`: the repository already says those are not sources.
    #[test]
    fn a_gitignored_directory_is_not_walked() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join(".git")).expect(".git");
        std::fs::write(dir.path().join(".gitignore"), "build/\n").expect(".gitignore");
        std::fs::create_dir(dir.path().join("build")).expect("build dir");
        std::fs::write(dir.path().join("build/generated.cagara"), "q = .nope\n")
            .expect("generated");
        std::fs::write(dir.path().join("main.cagara"), "q = 1\n").expect("main");

        let found = sources_under(dir.path()).expect("walk");
        assert_eq!(found, vec![dir.path().join("main.cagara")]);
    }
}
