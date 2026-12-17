//! Loading modules: the prelude, the root file, imports and data files, and the salsa inputs kept
//! in sync with them.

use super::diag::*;
use super::*;
use crate::db::{DataFile, DataFiles, Database, DefAst, DefInput, ModuleInput, SourceFile};
use crate::lower::{parse_module, DataRef};
use crate::resolve::{module_own, module_scope};
use cagara_syntax::ast::{Def, Import, Module, Span};
use salsa::Setter;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The first line that turns the implicit prelude import off.
///
/// A comment rather than a directive, because there is no pragma syntax to
/// hang it on, and it is matched **exactly** — the whole first line, no
/// leading whitespace, nothing after it but an optional `\r`. Anything looser
/// would let an ordinary comment mentioning the phrase opt a file out by
/// accident, and the failure would be a hundred unknown-name errors rather
/// than a diagnostic about the marker.
pub(super) const NO_PRELUDE: &str = "-- no prelude";

pub(super) fn opts_out_of_prelude(text: &str) -> bool {
    text.lines()
        .next()
        .map(|l| l.trim_end_matches('\r'))
        .is_some_and(|l| l == NO_PRELUDE)
}

pub(super) fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(DiskStamp {
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

/// The source text of one definition.
///
/// A span always lies on the text it was parsed from; the fallback covers a
/// caller that hands over a span from a different text, where no slice is
/// meaningful and an empty one is the honest answer.
pub(super) fn def_text(text: &str, span: Span) -> &str {
    text.get(span.start as usize..span.end as usize)
        .unwrap_or("")
}

pub(super) fn normalize(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// A module's import list, as `(path, alias)` in source order. Two texts
/// agree on their imports when these are equal.
pub(super) fn imports(md: &Module) -> Vec<(String, Option<String>)> {
    md.imports
        .iter()
        .map(|i| (i.path.clone(), i.alias.clone()))
        .collect()
}

impl Workspace {
    pub(super) fn empty() -> Self {
        let db = Database::default();
        let data_input = DataFiles::new(&db, Vec::new(), Vec::new());
        let mut ws = Workspace {
            db,
            files: HashMap::new(),
            modules: Vec::new(),
            root: 0,
            diags: Vec::new(),
            inputs: Vec::new(),
            import_diags: Vec::new(),
            file_diags: Vec::new(),
            by_path: HashMap::new(),
            stack: Vec::new(),
            overlays: HashMap::new(),
            data_files: HashMap::new(),
            data_disk: HashMap::new(),
            data_missing: HashMap::new(),
            data_input,
            data_generation: 0,
            probe: None,
            compile_cache: RefCell::new(HashMap::new()),
            previous_compile_cache: RefCell::new(HashMap::new()),
            needs_publish: HashSet::new(),
        };
        ws.add(PathBuf::from(PRELUDE_PATH), PRELUDE_SRC.to_string());
        ws
    }
}

impl Workspace {
    /// Workspace whose root module is an in-memory source (imports resolve
    /// relative to the current directory).
    pub fn from_source(src: &str) -> Self {
        let mut ws = Self::empty();
        ws.root = ws.add(PathBuf::from("<input>"), src.to_string());
        ws.rebuild_diags();
        ws
    }
}

impl Workspace {
    /// Workspace whose only module is the built-in prelude, which is its root.
    ///
    /// Nothing imports it from here: `empty` loads the prelude first and it is
    /// self-contained, so a tool that documents or audits the prelude itself
    /// (`cagara doc --prelude`) reads it exactly as the compiler does rather
    /// than as a file that happens to be on disk.
    pub fn prelude() -> Self {
        let mut ws = Self::empty();
        ws.rebuild_diags();
        ws
    }
}

impl Workspace {
    pub fn open(path: &Path) -> Self {
        let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        match std::fs::read_to_string(&p) {
            Ok(text) => Self::open_with(&p, text),
            Err(e) => {
                let mut ws = Self::empty();
                // The file could not be read, so there is no line to point
                // at: `line: 0` is "no position", and the message is the whole
                // diagnostic. `1:1` would draw an empty caret under a line
                // that was never loaded.
                ws.import_diags.push(Diag {
                    severity: Severity::Error,
                    kind: DiagKind::Other,
                    path: p.display().to_string(),
                    line: 0,
                    col: 0,
                    message: format!("cannot read file: {e}"),
                    source: String::new(),
                    width: 0,
                    suggestions: Vec::new(),
                });
                ws.rebuild_diags();
                ws
            }
        }
    }
}

impl Workspace {
    /// Workspace whose root is the file `path` with the given (possibly
    /// unsaved) contents; imports resolve relative to `path` and are read
    /// from disk. Used by the language server.
    pub fn open_with(path: &Path, text: String) -> Self {
        let mut overlays = HashMap::new();
        overlays.insert(normalize(path), text.clone());
        Self::open_with_buffers(path, text, &overlays)
    }
}

impl Workspace {
    /// Workspace rooted at `path`, loading every open buffer as an overlay.
    /// Imports use an overlay when one exists and otherwise read from disk.
    /// Buffers not reachable from the root are also loaded so another open
    /// document can become the root without rebuilding the server's state.
    pub fn open_with_buffers(
        path: &Path,
        text: String,
        buffers: &HashMap<PathBuf, String>,
    ) -> Self {
        let root = normalize(path);
        let mut ws = Self::empty();
        ws.overlays = buffers
            .iter()
            .map(|(p, text)| (normalize(p), text.clone()))
            .collect();
        ws.overlays.entry(root.clone()).or_insert(text.clone());
        let root_text = ws.overlays.get(&root).cloned().unwrap_or(text);
        ws.root = ws.add(root.clone(), root_text);
        // Every overlay is loaded, whether or not the root reaches it, so
        // another open document can become the root without rebuilding the
        // server's state. `add` returns the module already loaded for a path, so
        // a buffer pulled in as an import of an earlier one is not loaded a
        // second time.
        let overlays: Vec<(PathBuf, String)> = ws
            .overlays
            .iter()
            .map(|(p, text)| (p.clone(), text.clone()))
            .collect();
        for (p, text) in overlays {
            // A data file open in the editor is not a module: its text was
            // already used by whichever module's reader named it, and parsing
            // `cino,name` as Cagara would publish a syntax error for a file the
            // user is not editing as source.
            if ws.data_files.contains_key(&p) {
                continue;
            }
            ws.add(p, text);
        }
        ws.rebuild_diags();
        ws
    }
}

impl Workspace {
    /// Select a loaded module as the root used by analysis and normalization.
    ///
    /// Switching the root does not invalidate any compilation: no module text
    /// changed, and each root keeps its own cache entry.
    pub fn set_root_path(&mut self, path: &Path) -> bool {
        let path = normalize(path);
        let Some(&root) = self.by_path.get(&path) else {
            return false;
        };
        self.root = root;
        true
    }
}

impl Workspace {
    /// Return the loaded module for a path, if it is present in this graph.
    pub fn module_for_path(&self, path: &Path) -> Option<usize> {
        self.by_path.get(&normalize(path)).copied()
    }
}

impl Workspace {
    /// Bring a module's per-definition inputs up to date with `defs`.
    ///
    /// The input for a definition whose *name* is unchanged is kept and only
    /// its AST is written, so `module_own` and `module_scope` — which read
    /// names — stay memoized across an edit to a body, and every check that
    /// never read the edited definition survives with them. A rename, an
    /// insertion, or a deletion changes the list itself, which invalidates the
    /// module's scope, as it must: names moved.
    ///
    /// A definition whose own text is byte-identical is kept even when
    /// everything above it moved, which is what makes a keystroke cost a
    /// definition instead of a file. It is compared as *text*: two parses of
    /// one unchanged definition differ in every span they contain as soon as
    /// something above them changes length, so comparing the parsed trees said
    /// "this definition changed" for every definition below a keystroke and
    /// re-checked the whole file per character typed near the top. Spans are
    /// not part of what a definition *is*.
    ///
    /// One part of the position *is*: its body's `ExprId`. The parser numbers
    /// expressions in source order across the module, so adding or removing one
    /// shifts every id below it. The checker's typed facts are keyed by those
    /// ids and read the kept AST, while elaboration reads the freshly parsed
    /// module, so keeping a definition whose body no longer starts at the same
    /// id would make the two phases disagree about what `id` names — and report
    /// a compiler fault through no fault of the program.
    ///
    /// A definition kept this way holds the spans of the text it was parsed
    /// from, stale by exactly the distance it moved, and its memoized check
    /// holds them too. `module_check` moves them onto the current text when it
    /// renders them, and the compilation re-anchors the locations of a reused
    /// query (see `incremental`), so the staleness reaches no diagnostic —
    /// only the decision to re-check is spared.
    pub(super) fn sync_defs(
        &mut self,
        previous: &[DefInput],
        sources: &[Box<str>],
        defs: &[Def],
        text: &str,
    ) -> (Vec<DefInput>, Vec<Box<str>>) {
        let mut out = Vec::with_capacity(defs.len());
        let mut snapshot = Vec::with_capacity(defs.len());
        for (i, def) in defs.iter().enumerate() {
            let source = def_text(text, def.span);
            let input = match previous.get(i).copied() {
                Some(old) if *old.name(&self.db) == def.name => {
                    // Kept across a move, rewritten when its own text changed.
                    // `sources[i]` is the text its AST was parsed from, which is
                    // what the comparison has to be against: the AST holds
                    // spans from that text, not from this one.
                    let unchanged = sources.get(i).is_some_and(|was| **was == *source);
                    // Kept only while its `ExprId`s still mean the same nodes.
                    //
                    // The parser numbers expressions in source order across the
                    // whole module, so an edit that adds or removes one shifts
                    // every id below it. The checker's facts are keyed by those
                    // ids and the checker reads this kept AST, while the compiler
                    // reads the freshly parsed module: if the two disagree about
                    // what `id` names, elaboration resolves it to another
                    // definition's node and reports a compiler fault instead of
                    // compiling the program. The body's own id is the anchor —
                    // when anything above the definition changed the expression
                    // count, it moved by exactly that amount.
                    let same_ids = unchanged && old.def(&self.db).0.body.id == def.body.id;
                    if !same_ids {
                        old.set_def(&mut self.db).to(DefAst(def.clone()));
                    }
                    old
                }
                _ => DefInput::new(&self.db, def.name.clone(), DefAst(def.clone())),
            };
            out.push(input);
            snapshot.push(source.into());
        }
        (out, snapshot)
    }
}

impl Workspace {
    /// Load the data files a module's reader calls name.
    ///
    /// Returns whether anything was loaded or failed, which means the parse
    /// that found the calls has to be taken again: it reported every one of
    /// them missing.
    pub(super) fn load_refs(&mut self, refs: &[DataRef]) -> bool {
        let mut changed = false;
        for reader in refs {
            if self.data_files.contains_key(&reader.path)
                || self.data_missing.contains_key(&reader.path)
            {
                continue;
            }
            match self.read_data(&reader.path) {
                Ok((text, stamp)) => {
                    let file = DataFile::new(&self.db, text);
                    self.data_files.insert(reader.path.clone(), file);
                    self.data_disk.insert(reader.path.clone(), stamp);
                    changed = true;
                }
                Err(reason) => {
                    self.data_missing.insert(reader.path.clone(), reason);
                    changed = true;
                }
            }
        }
        if changed {
            self.publish_data_files();
        }
        changed
    }
}

impl Workspace {
    /// Read one data file, preferring an editor's unsaved buffer.
    ///
    /// The returned stamp is `None` for an overlay, which has no disk state a
    /// later `reload_from_disk` could compare — its content is whatever the
    /// editor last sent.
    pub(super) fn read_data(&self, path: &Path) -> Result<(String, Option<DiskStamp>), String> {
        if let Some(text) = self.overlays.get(path) {
            return Ok((text.clone(), None));
        }
        match std::fs::read_to_string(path) {
            Ok(text) => Ok((
                cagara_syntax::strip_bom(&text).to_string(),
                disk_stamp(path),
            )),
            Err(error) => Err(error.to_string()),
        }
    }
}

impl Workspace {
    /// Write the loaded and missing data files into the shared salsa input.
    ///
    /// Equalities are compared before writing so that a load that changed
    /// nothing does not invalidate every parse in the workspace.
    pub(super) fn publish_data_files(&mut self) {
        let mut entries: Vec<(PathBuf, DataFile)> = self
            .data_files
            .iter()
            .map(|(path, file)| (path.clone(), *file))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut missing: Vec<(PathBuf, String)> = self
            .data_missing
            .iter()
            .map(|(path, reason)| (path.clone(), reason.clone()))
            .collect();
        missing.sort_by(|a, b| a.0.cmp(&b.0));
        let mut dirtied = false;
        if self.data_input.entries(&self.db) != &entries {
            self.data_input.set_entries(&mut self.db).to(entries);
            dirtied = true;
        }
        if self.data_input.missing(&self.db) != &missing {
            self.data_input.set_missing(&mut self.db).to(missing);
            dirtied = true;
        }
        if dirtied {
            self.data_generation += 1;
        }
    }
}

impl Workspace {
    /// Re-read the data files that moved, then re-parse the modules that read
    /// them.
    ///
    /// A data file is a source of a compiled query exactly as a `.cagara` file
    /// is, so a save to it has to reach the SQL a build would print. Only the
    /// modules whose reader calls name a changed file are touched: a project
    /// of hundreds of modules pays for the one data file that moved.
    pub(super) fn reload_data_files(&mut self) {
        let mut changed: HashSet<PathBuf> = HashSet::new();
        let stamps: Vec<(PathBuf, Option<DiskStamp>)> = self
            .data_disk
            .iter()
            .map(|(path, stamp)| (path.clone(), *stamp))
            .collect();
        for (path, was) in stamps {
            // `None` is an overlay: its text arrives through `add_buffer`, not
            // from the disk, and comparing it to a `stat` would call it changed
            // on every event forever.
            let Some(was) = was else {
                continue;
            };
            if disk_stamp(&path) == Some(was) {
                continue;
            }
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
                    self.data_disk.remove(&path);
                    self.data_missing.insert(path.clone(), reason);
                    changed.insert(path.clone());
                }
            }
        }
        // A file that did not exist when the module was loaded may exist now —
        // created by a generator, or restored — and the reader that named it
        // must stop being an error.
        let missing: Vec<PathBuf> = self.data_missing.keys().cloned().collect();
        for path in missing {
            if let Ok((text, stamp)) = self.read_data(&path) {
                let file = DataFile::new(&self.db, text);
                self.data_files.insert(path.clone(), file);
                self.data_disk.insert(path.clone(), stamp);
                self.data_missing.remove(&path);
                changed.insert(path);
            }
        }
        if changed.is_empty() {
            return;
        }
        self.publish_data_files();
        self.refresh_data_dependents(&changed);
    }
}

impl Workspace {
    /// Re-parse every module that reads one of `changed`, then rebuild `diags`.
    pub(super) fn refresh_data_dependents(&mut self, changed: &HashSet<PathBuf>) {
        let affected: Vec<usize> = (0..self.modules.len())
            .filter(|&m| {
                let module = &self.modules[m];
                module.data_used.iter().any(|path| changed.contains(path))
                    || module
                        .data_refs
                        .iter()
                        .any(|reader| changed.contains(&reader.path))
            })
            .collect();
        for m in affected {
            self.refresh_module_data(m);
        }
        self.rebuild_diags();
    }
}

impl Workspace {
    /// Re-parse one module after its data changed and replace its definitions.
    ///
    /// Every definition is rebuilt rather than reused: the expanded body is
    /// derived from the data, and `sync_defs` compares source text, which did
    /// not move. The parse is cheap relative to the checks it invalidates, and
    /// a data edit is not a keystroke.
    pub(super) fn refresh_module_data(&mut self, m: usize) {
        let file = *self.inputs[m].file(&self.db);
        let parsed = parse_module(&self.db, file).clone();
        let path = self.modules[m].path.clone();
        let text = self.modules[m].text.clone();
        let (defs, def_sources) = self.sync_defs(&[], &[], &parsed.module.defs, &text);
        self.inputs[m].set_defs(&mut self.db).to(defs.clone());
        let own = self.modules[m].own.clone();
        self.file_diags[m] = file_diags(&path, &text, &parsed, &own);
        let module = &mut self.modules[m];
        module.module = parsed.module;
        module.data_refs = parsed.data_refs;
        module.data_used = parsed.data_used;
        module.defs = defs;
        module.def_sources = def_sources;
        self.invalidate_compile_caches_hard(m);
        self.needs_publish.insert(m);
    }
}

impl Workspace {
    /// Re-read every module that came from disk, keeping the salsa database.
    ///
    /// A save or a watched-file event may have changed a file that is not open
    /// in the editor, so the graph has to be refreshed. Rebuilding it from
    /// scratch (`open_with_buffers`) throws away every memoized parse and check
    /// — and with them the compilation of every open document, which then has
    /// to be redone on the next publish. Re-reading the files and patching the
    /// ones whose text actually differs keeps all of that.
    ///
    /// A file whose `(mtime, length)` is still the one it was read at is not
    /// read again: a save is one watched-file event in a project of hundreds of
    /// files, and re-reading them all to find that nothing changed is work
    /// proportional to the *project* rather than to the event. Only a file that
    /// changed is opened, and it is patched — not rebuilt — so the checks that
    /// did not read it stay memoized.
    ///
    /// Returns `false` when the graph can no longer describe the files (a
    /// module changed its imports, or a file can no longer be read), in which
    /// case the caller must rebuild it.
    pub fn reload_from_disk(&mut self) -> bool {
        let from_disk: Vec<(usize, PathBuf)> = self
            .modules
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.path.to_string_lossy().starts_with('<'))
            .filter(|(_, m)| !self.overlays.contains_key(&m.path))
            .map(|(k, m)| (k, m.path.clone()))
            .collect();
        for (k, path) in from_disk {
            // Equal stamps — including "there was no file and there is still
            // none", for a buffer that was closed without ever being saved —
            // mean there is nothing to read. A file that *was* read and has
            // since gone is not equal, and falls through to the error below,
            // which is a rebuild because the graph no longer describes it.
            let stamp = disk_stamp(&path);
            if stamp == self.modules[k].disk {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    if text != self.modules[k].text && !self.set_source(k, text) {
                        return false;
                    }
                    // Record what was read, not what the module now holds: a
                    // BOM is stripped on the way in, and comparing the stripped
                    // text against the file would call it changed on every
                    // event forever.
                    self.modules[k].disk = stamp;
                }
                Err(_) => return false,
            }
        }
        self.reload_data_files();
        true
    }
}

impl Workspace {
    /// Whether the loaded graph reads `path`: a module, a loaded data file, or
    /// a data file that is currently missing (so creating it matters).
    ///
    /// This is the question a language server asks before reacting to a file
    /// watcher event. Data readers may name any extension and store paths
    /// resolved against the importing module, so the comparison normalizes
    /// both sides rather than guessing from the extension.
    pub fn uses_file(&self, path: &Path) -> bool {
        let path = normalize(path);
        self.by_path.contains_key(&path)
            || self.data_files.keys().any(|p| normalize(p) == path)
            || self.data_missing.keys().any(|p| normalize(p) == path)
    }

    /// Load one file as a module, or return the module already loaded for that
    /// path.
    ///
    /// Loading a path twice used to create two modules for one file. `by_path`
    /// then pointed at the *second*, while the importers that pulled the first
    /// in kept a `ModuleInput` referring to it — so an edit through
    /// `set_source` or `module_for_path` updated a copy nobody was reading, and
    /// the analysis went stale with no error. A path identifies a file, so a
    /// second load is the same module.
    pub(super) fn add(&mut self, path: PathBuf, text: String) -> usize {
        if let Some(&existing) = self.by_path.get(&path) {
            return existing;
        }
        // A BOM is transport metadata; keep it out of every span and excerpt.
        let text = cagara_syntax::strip_bom(&text).to_string();
        self.stack.push(path.clone());
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let file = SourceFile::new(&self.db, text.clone(), base, self.data_input);
        self.files.insert(path.clone(), file);
        let generation = self.data_generation;
        let mut parsed = parse_module(&self.db, file).clone();

        // The prelude is imported implicitly — unless the file opts out with
        // `-- no prelude` on its first line. Opting out removes the *names*
        // only: the grammar is the compiler's, so `1 + 2` still parses and
        // `_+_` is simply a name this module has not defined. That is what
        // makes a user's own prelude possible: turn the implicit one off and
        // import whatever you like.
        let prelude = if self.modules.is_empty() || opts_out_of_prelude(&text) {
            None
        } else {
            Some(self.inputs[0])
        };
        let mut imports = Vec::new();
        for imp in &parsed.module.imports {
            let Some(target) = self.import(&path, &text, imp) else {
                continue;
            };
            imports.push((imp.alias.clone(), self.inputs[target]));
        }

        // The imports' own parsers may have loaded data files, and this file's
        // reader calls may name more. Both are loaded before the parse this
        // module keeps is taken: the AST is data-expanded, so a parse taken
        // before its files exist would say every reader was missing.
        let refs = parsed.data_refs.clone();
        let loaded = self.load_refs(&refs);
        if loaded || self.data_generation != generation {
            parsed = parse_module(&self.db, file).clone();
        }

        self.stack.pop();
        let m = self.modules.len();
        self.by_path.insert(path.clone(), m);
        let (defs, def_sources) = self.sync_defs(&[], &[], &parsed.module.defs, &text);
        let input = ModuleInput::new(
            &self.db,
            m,
            path.clone(),
            file,
            prelude,
            imports,
            defs.clone(),
        );
        let own = module_own(&self.db, input).clone();
        let scope = module_scope(&self.db, input).clone();
        self.file_diags
            .push(file_diags(&path, &text, &parsed, &own));
        let starts = line_starts(&text);
        // A module that came from a buffer has no file to be stale against;
        // one loaded from disk records what it read, so a later save costs a
        // `stat` rather than a read of the whole file.
        let disk = if self.overlays.contains_key(&path) {
            None
        } else {
            disk_stamp(&path)
        };
        self.inputs.push(input);
        self.modules.push(LoadedModule {
            path,
            text,
            module: parsed.module,
            data_refs: parsed.data_refs,
            data_used: parsed.data_used,
            defs,
            def_sources,
            scope,
            own,
            disk,
            line_starts: starts,
        });
        // A new module is a document that has never been published, and it may
        // have replaced one another open document imports.
        self.needs_publish.insert(m);
        m
    }
}

impl Workspace {
    pub(super) fn import(&mut self, from: &Path, text: &str, imp: &Import) -> Option<usize> {
        let base = from.parent().unwrap_or(Path::new("."));
        let raw = base.join(&imp.path);
        let target = normalize(&raw);
        if let Some(&i) = self.by_path.get(&target) {
            return Some(i);
        }
        let offset = imp.span.start as usize;
        if self.stack.contains(&target) {
            let msg = format!("import cycle: `{}` is already being loaded", imp.path);
            self.import_diags
                .push(make_diag(from, text, offset, msg, DiagKind::Other));
            return None;
        }
        match self
            .overlays
            .get(&target)
            .cloned()
            .map(Ok)
            .unwrap_or_else(|| std::fs::read_to_string(&target))
        {
            Ok(t) => Some(self.add(target, t)),
            Err(e) => {
                // An import is resolved against the *importing file's* directory,
                // so a path that looks right from the current directory can miss.
                // Naming the path that was actually tried is what distinguishes
                // "the file is not there" from "the base directory is not what
                // you think it is" — the message alone said the first, and the
                // reader concluded the second.
                let tried = if target == Path::new(&imp.path) {
                    String::new()
                } else {
                    format!(" (resolved to `{}`)", target.display())
                };
                let msg = format!("cannot import `{}`{tried}: {e}", imp.path);
                self.import_diags
                    .push(make_diag(from, text, offset, msg, DiagKind::Other));
                None
            }
        }
    }
}
