//! Editor overlays and root lifecycle: buffers override disk, edits update salsa inputs, and the
//! set of roots needing a publish is tracked here.

use super::diag::file_diags;
use super::load::*;
use super::*;
use crate::lower::parse_module;
use crate::resolve::{module_own, module_scope};
use salsa::Setter;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

impl Workspace {
    /// Load an editor buffer into this workspace, reusing everything already
    /// loaded.
    ///
    /// The language server used to rebuild the whole graph for a `didOpen`,
    /// which threw away every memoized parse and check of every other open
    /// document: opening the Nth file cost the checks of all N. Adding the
    /// buffer to the live database is what makes opening a document cost that
    /// document — its own parse, and its imports' first load.
    ///
    /// Returns `false` when the buffer cannot be described by this graph — it
    /// reuses a path already loaded as an import with a different import list, or
    /// it is the missing target of an import some module already declares — in
    /// which case the caller must rebuild. Either way the overlay is recorded
    /// first, so a rebuild reads this buffer rather than the disk.
    pub fn add_buffer(&mut self, path: &Path, text: String) -> bool {
        let path = normalize(path);
        // A BOM is transport metadata; keep it out of every span and excerpt.
        let text = cagara_syntax::strip_bom(&text).to_string();
        self.overlays.insert(path.clone(), text.clone());
        // A data file is not a module: its buffer is the file's content, and
        // the modules whose reader calls name it are what has to be re-parsed.
        if let Some(&file) = self.data_files.get(&path) {
            self.data_disk.insert(path.clone(), None);
            if file.text(&self.db) != &text {
                file.set_text(&mut self.db).to(text);
                let changed: HashSet<PathBuf> = [path].into_iter().collect();
                self.refresh_data_dependents(&changed);
            }
            return true;
        }
        // The graph links imports when a module is *added*: a module that failed to
        // import this path keeps an empty entry and a stale "cannot import"
        // diagnostic forever, because `set_source` changes text and not links.
        // Opening the file is how the user creates the library it names, so this is
        // the moment to relink — and the graph cannot be patched in place, so the
        // caller rebuilds. The overlay is already in place, so the rebuild sees the
        // unsaved buffer too.
        if self.supplies_an_import(&path) {
            return false;
        }
        let m = match self.by_path.get(&path).copied() {
            // Already loaded, as an import of an earlier document: the buffer
            // takes its place, and every root that reaches it is invalidated.
            Some(m) => m,
            None => self.add(path.clone(), text.clone()),
        };
        self.modules[m].disk = None;
        if self.modules[m].text != text && !self.set_source(m, text) {
            return false;
        }
        // A module added here has its parse diagnostics recorded in `file_diags`
        // (and its failed imports in `import_diags`), but `add` does not fold them
        // into `diags` — only the constructors and `set_source` do. A document
        // opened with a syntax error or a missing import therefore published no
        // diagnostics at all until its first keystroke; the editor showed a clean
        // file that `cagara check` rejected.
        self.rebuild_diags();
        // Every root that reads this module needs republishing, not just `m`.
        //
        // A root's diagnostics were computed against a compilation that included
        // the old text, so an editor still shows them until they are replaced —
        // and an error that is *gone* stays on screen forever, which is the
        // "only a restart clears it" report. `invalidate_compile_caches` marks
        // exactly these roots, but only the ones it finds in the compile cache;
        // a root whose compilation was already dropped (by `take_needs_publish`
        // plus a publish, or by an earlier edit in the same burst) is missed, so
        // the sweep is repeated here.
        self.mark_needs_publish_with_dependents(m);
        true
    }
}

impl Workspace {
    /// Whether some loaded module declares an import that resolves to `path` and
    /// was not loaded.
    ///
    /// The test is the module's parsed import list against its recorded `imports`:
    /// a module that failed to read a file has a shorter list, and the missing
    /// entry's resolved path is the one to compare. A module whose imports are all
    /// present is left alone; only the new link needs a rebuild.
    pub(super) fn supplies_an_import(&self, path: &Path) -> bool {
        self.modules.iter().enumerate().any(|(m, md)| {
            let input = self.inputs[m];
            if input.imports(&self.db).len() >= md.module.imports.len() {
                return false;
            }
            let base = md.path.parent().unwrap_or(Path::new("."));
            md.module
                .imports
                .iter()
                .any(|imp| normalize(&base.join(&imp.path)) == path)
        })
    }
}

impl Workspace {
    /// Record `m` and every root that reads it as needing a republish.
    ///
    /// The set the language server publishes from: a module's own document, plus
    /// every open document whose compilation reached it. Marking only `m` left an
    /// error visible in a document that no longer had it — the editor keeps a
    /// diagnostic until it is replaced or cleared, so the fix never showed.
    pub fn mark_needs_publish_with_dependents(&mut self, m: usize) {
        self.needs_publish.insert(m);
        // A root is any module an editor could have asked a query about, which this
        // workspace tracks as the modules a `set_root_path` has selected plus the
        // ones with a cached compilation. Taking the union is what makes the sweep
        // independent of which cache happens to be populated.
        // Every loaded module, not just the ones with a cached compilation:
        // `take_needs_publish` empties the set and `forget_root` drops caches, so a
        // root that an editor still has open can be absent from both. Walking the
        // graph is the only way to find it, and the graph is what `reaches` reads.
        let all: Vec<usize> = (0..self.modules.len()).collect();
        for root in all {
            if root != m && self.reaches(root, m) {
                self.needs_publish.insert(root);
            }
        }
    }
}

impl Workspace {
    /// Stop treating `path` as a buffer, and go back to what is on disk.
    ///
    /// Returns `false` when the graph can no longer describe the files (the
    /// file is gone, or what is on disk imports differently), in which case the
    /// caller must rebuild.
    pub fn drop_buffer(&mut self, path: &Path) -> bool {
        let path = normalize(path);
        self.overlays.remove(&path);
        // Closing the tab of a data file goes back to the file on disk, for the
        // same reason a closed `.cagara` document does.
        if self.data_files.contains_key(&path) {
            self.data_disk.remove(&path);
            let mut changed: HashSet<PathBuf> = HashSet::new();
            match self.read_data(&path) {
                Ok((text, stamp)) => {
                    let file = self.data_files[&path];
                    if file.text(&self.db) != &text {
                        file.set_text(&mut self.db).to(text);
                        changed.insert(path.clone());
                    }
                    self.data_disk.insert(path.clone(), stamp);
                }
                Err(reason) => {
                    self.data_files.remove(&path);
                    self.data_missing.insert(path.clone(), reason);
                    changed.insert(path.clone());
                }
            }
            if !changed.is_empty() {
                self.publish_data_files();
                self.refresh_data_dependents(&changed);
            }
            return true;
        }
        let Some(&m) = self.by_path.get(&path) else {
            return true;
        };
        let stamp = disk_stamp(&path);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                if text != self.modules[m].text && !self.set_source(m, text) {
                    return false;
                }
                self.modules[m].disk = stamp;
            }
            // The document was never saved, and it is not an import of
            // anything that is still open: nothing to go back to.
            Err(_) if !self.imported_by_any(m) => return true,
            Err(_) => return false,
        }
        true
    }
}

impl Workspace {
    /// Whether any other module imports `m`.
    pub(super) fn imported_by_any(&self, m: usize) -> bool {
        let input = self.inputs[m];
        self.inputs
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != m)
            .any(|(_, k)| k.imports(&self.db).iter().any(|(_, t)| *t == input))
    }
}

impl Workspace {
    /// Forget everything cached for `root`, an open document that just closed.
    ///
    /// Its compilation is keyed by a root that nothing will ask about again,
    /// and both caches hold one — the current one and the one kept for reuse.
    /// Dropping them is what keeps the server's memory proportional to the
    /// documents that are open rather than to the ones that ever were.
    pub fn forget_root(&mut self, root: usize) {
        self.compile_cache.borrow_mut().remove(&root);
        self.previous_compile_cache.borrow_mut().remove(&root);
        self.needs_publish.remove(&root);
    }
}

impl Workspace {
    /// Take the roots that need republishing, leaving the set empty.
    pub fn take_needs_publish(&mut self) -> Vec<usize> {
        let mut out: Vec<usize> = self.needs_publish.iter().copied().collect();
        out.sort_unstable();
        self.needs_publish.clear();
        out
    }
}

impl Workspace {
    /// Record that `root`'s diagnostics have just been published.
    pub fn published(&mut self, root: usize) {
        self.needs_publish.remove(&root);
    }
}

impl Workspace {
    /// Record that `root`'s diagnostics no longer describe this workspace.
    pub fn mark_needs_publish(&mut self, root: usize) {
        self.needs_publish.insert(root);
    }
}

impl Workspace {
    /// The text of every loaded module, by path: what a rebuild has to compare
    /// itself against to know which documents it changed.
    pub fn texts_by_path(&self) -> HashMap<PathBuf, String> {
        self.modules
            .iter()
            .map(|m| (m.path.clone(), m.text.clone()))
            .collect()
    }
}

impl Workspace {
    /// Which modules `from` can see: itself, its prelude, its imports, and
    /// theirs, transitively. Indexed like `modules`.
    ///
    /// Checking reads this: a root's diagnostics can only depend on the
    /// modules it reaches, and an editor with forty documents open has forty
    /// module graphs loaded, of which one root needs one of them.
    pub fn modules_reachable_from(&self, from: usize) -> Vec<bool> {
        let mut seen = vec![false; self.inputs.len()];
        let mut stack = vec![from];
        while let Some(k) = stack.pop() {
            if std::mem::replace(&mut seen[k], true) {
                continue;
            }
            let input = self.inputs[k];
            if let Some(prelude) = input.prelude(&self.db) {
                stack.push(*prelude.index(&self.db));
            }
            for (_, imported) in input.imports(&self.db).iter() {
                stack.push(*imported.index(&self.db));
            }
        }
        seen
    }
}

impl Workspace {
    /// Replace the text of loaded module `m`. Parsing, name resolution, and
    /// type checking are salsa queries, so only what depends on the file is
    /// recomputed. Returns `false` if its imports changed; the workspace
    /// must then be reloaded, since loading files is outside salsa.
    ///
    /// This is the only way to edit a loaded file. Salsa's `SourceFile` and
    /// `modules[m].text` are updated together here and nowhere else, so a
    /// span from a query always indexes the text the diagnostics are
    /// rendered against (see `db.rs`).
    pub fn set_source(&mut self, m: usize, text: String) -> bool {
        // A BOM is transport metadata; keep it out of every span and excerpt.
        let text = cagara_syntax::strip_bom(&text).to_string();
        // Write the candidate text and read the parse back, rather than parsing
        // it here and parsing it again inside salsa: one parse per keystroke.
        // A rejected edit (one that changes the imports) puts the old text
        // back, so the caller never observes the candidate.
        let file = *self.inputs[m].file(&self.db);
        let previous = self.modules[m].text.clone();
        file.set_text(&mut self.db).to(text.clone());
        let mut parsed = parse_module(&self.db, file).clone();
        if imports(&parsed.module) != imports(&self.modules[m].module) {
            file.set_text(&mut self.db).to(previous);
            return false;
        }
        // An edit may name a data file for the first time. Load it before the
        // parse this module keeps is taken, as `add` does.
        let generation = self.data_generation;
        let refs = parsed.data_refs.clone();
        let loaded = self.load_refs(&refs);
        if loaded || self.data_generation != generation {
            parsed = parse_module(&self.db, file).clone();
        }
        // Only roots that can see `m` need recompiling; a document in a file
        // that shares no module with this one keeps its cached compilation.
        self.invalidate_compile_caches(m);
        // The file's text is already written above, and the queries read it
        // from there; `modules[m].text` is updated in the same breath (below)
        // or the two phases would analyze different programs.
        let input = self.inputs[m];
        let previous_defs = self.modules[m].defs.clone();
        let previous_sources = self.modules[m].def_sources.clone();
        let (defs, def_sources) = self.sync_defs(
            &previous_defs,
            &previous_sources,
            &parsed.module.defs,
            &text,
        );
        if defs != previous_defs {
            input.set_defs(&mut self.db).to(defs.clone());
        }
        let path = self.modules[m].path.clone();
        // Exports of `m` feed the scopes of its importers: refresh all
        // modules (the queries recompute only what changed, and immutable
        // maps are shared without copying unrelated catalogs).
        for k in 0..self.modules.len() {
            let input = self.inputs[k];
            self.modules[k].own = module_own(&self.db, input).clone();
            self.modules[k].scope = module_scope(&self.db, input).clone();
        }
        self.file_diags[m] = file_diags(&path, &text, &parsed, &self.modules[m].own);
        let starts = line_starts(&text);
        let md = &mut self.modules[m];
        md.text = text;
        md.module = parsed.module;
        md.data_refs = parsed.data_refs;
        md.data_used = parsed.data_used;
        md.defs = defs;
        md.def_sources = def_sources;
        md.line_starts = starts;
        self.rebuild_diags();
        true
    }
}
