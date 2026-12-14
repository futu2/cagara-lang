//! Module loading: the embedded prelude, the root file, and its imports.
//! Parsing goes through the salsa `parse_module` query.

use crate::compile::Compilation;
use crate::db::{DataFile, DataFiles, Database, DefAst, DefInput, ModuleInput, SourceFile};
use crate::incremental::CachedCompilation;
use crate::lower::{parse_module, DataRef, ParsedModule};
use crate::resolve::{module_own, module_scope};
use cagara_syntax::ast::{Def, Import, Module, Span, TypeExpr};
use salsa::Setter;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use unicode_width::UnicodeWidthChar;

/// The prelude, as the checker sees it: one module, whatever the files.
///
/// The text and its file order live in `cagara_syntax::PRELUDE_SRC`, which is
/// also what the formatter and the tests read, so there is one list of prelude
/// files rather than one per crate.
pub const PRELUDE_SRC: &str = cagara_syntax::PRELUDE_SRC;
pub(crate) const PRELUDE_PATH: &str = "<prelude>";

/// Where the speculative probe module of [`Workspace::probe_fields`] is filed.
/// It is never rendered, saved, or looked up by path.
const PROBE_PATH: &str = "<probe>";

/// The one reusable module input a workspace keeps for column probes.
struct ProbeSlot {
    file: SourceFile,
    input: ModuleInput,
    /// The probe text's definitions, kept so that the next probe reuses the
    /// inputs of every definition the marker is not in.
    defs: Vec<DefInput>,
    /// The text each of those inputs was parsed from (see `LoadedModule`).
    def_sources: Vec<Box<str>>,
    /// The data generation the kept definitions were parsed against. A data
    /// edit changes an expanded body without changing the probe's text, so the
    /// reused inputs would otherwise keep the old rows.
    generation: u64,
}

/// The first line that turns the implicit prelude import off.
///
/// A comment rather than a directive, because there is no pragma syntax to
/// hang it on, and it is matched **exactly** — the whole first line, no
/// leading whitespace, nothing after it but an optional `\r`. Anything looser
/// would let an ordinary comment mentioning the phrase opt a file out by
/// accident, and the failure would be a hundred unknown-name errors rather
/// than a diagnostic about the marker.
const NO_PRELUDE: &str = "-- no prelude";

fn opts_out_of_prelude(text: &str) -> bool {
    text.lines()
        .next()
        .map(|l| l.trim_end_matches('\r'))
        .is_some_and(|l| l == NO_PRELUDE)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Binding {
    /// (module index, definition index)
    Def(usize, usize),
    /// A name defined more than once with signatures; the type checker picks
    /// one candidate per use. (module index, definition indices)
    Overloads(usize, Vec<usize>),
    Module(usize),
}

/// What a file looked like when it was last read: its modification time and
/// its length, in one `stat`.
///
/// Nanosecond modification times are what every filesystem this runs on
/// reports, and a write of the same length a moment later still moves it; the
/// length covers the file that was replaced by one of another size within a
/// single timestamp tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DiskStamp {
    modified: std::time::SystemTime,
    len: u64,
}

fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(DiskStamp {
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

pub struct LoadedModule {
    pub path: PathBuf,
    pub text: String,
    pub module: Module,
    /// Every data reader call in the module, in source order. The paths are
    /// resolved against this file's directory; a call whose file is not loaded
    /// is retried when one appears.
    data_refs: Vec<DataRef>,
    /// The data files whose rows were read into this parse. A change to one of
    /// them re-parses this module, even though its own text did not change.
    data_used: Vec<PathBuf>,
    /// This module's definitions as salsa inputs, in source order. Reused
    /// across edits so a body change leaves every other definition — and every
    /// check that read only those — memoized (see `Workspace::sync_defs`).
    defs: Vec<DefInput>,
    /// The text each entry of `defs` was parsed from, in the same order.
    ///
    /// A definition's input keeps the spans of the text it was parsed from
    /// while it is unchanged, so its own source text is the only thing that can
    /// say whether a later parse of the file still describes it. Comparing the
    /// parsed trees instead cannot answer that: every span in an unchanged
    /// definition moves when something above it changes length.
    def_sources: Vec<Box<str>>,
    pub scope: Arc<HashMap<String, Binding>>,
    /// This module's own definitions (what `import` and `alias.name` see).
    pub own: Arc<HashMap<String, Binding>>,
    /// What the file looked like when `text` was read from it, if it was.
    ///
    /// A save or a watched-file event has to notice a file that changed on
    /// disk, and re-reading every loaded module to compare its text is the
    /// wrong way to notice nothing changed: an editor whose document imports a
    /// catalogue of a hundred megabytes read all of it back on every save.
    /// The pair (mtime, length) answers "is this still the file we read?" with
    /// one `stat`, and only a changed file is read. `None` for a module whose
    /// text came from a buffer rather than from disk, and for one that has no
    /// file at all (the prelude).
    disk: Option<DiskStamp>,
    /// Byte offsets where each line of `text` starts. Built once per module so
    /// rendering a diagnostic is O(log lines) instead of rescanning the whole
    /// prefix, which made a file with many diagnostics quadratic.
    line_starts: Vec<usize>,
}

/// How serious a diagnostic is.
///
/// Only two levels, because a third would be a code that can be ignored
/// differently from another, and the language does not have that notion. A
/// warning is something the program *means* — the query compiles and returns
/// what its types say — but that the reader probably wants to know about;
/// nothing in the build treats it as a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Severity {
    /// The build fails.
    #[default]
    Error,
    /// The build succeeds; the diagnostic is reported anyway.
    Warning,
}

impl Severity {
    /// The word used in the printed form and in `check --json`.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// One rewrite a diagnostic offers.
///
/// The checker knows which span is wrong and what should be written there; the
/// editor holds the characters at that span. So an edit is *data* — a span plus
/// what to do with it — and the language server turns it into the text edit the
/// client applies. `Retoken` is the one that needs the text: it rewrites each
/// occurrence of a token inside a span (`.<id` inside a join predicate).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SuggestionEdit {
    /// Write `before` at the span's start and `after` at its end: `(` … `)`.
    Surround {
        span: Span,
        before: String,
        after: String,
    },
    /// Replace every occurrence of `from` inside the span with `to`.
    Retoken {
        span: Span,
        from: String,
        to: String,
    },
}

/// A fix the reader can apply in one action.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Suggestion {
    pub title: String,
    pub edits: Vec<SuggestionEdit>,
}

impl Suggestion {
    pub fn new(title: impl Into<String>, edits: Vec<SuggestionEdit>) -> Self {
        Suggestion {
            title: title.into(),
            edits,
        }
    }
}

/// What kind of mistake a diagnostic is: its machine-readable identity.
///
/// The *message* is the language's wording and is meant to change as the wording
/// improves. A client that filters, links or counts on a diagnostic needs an identity
/// that does not move when a sentence is reworded, so the kind is carried on the
/// diagnostic rather than inferred by matching the message text.
///
/// That inference is what this replaced: the language server derived its `code` by
/// searching the message for substrings (`"type mismatch"` → `type-mismatch`), which
/// made an edit to the wording a silent change to machine-readable behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiagKind {
    /// A column the row does not have.
    UnknownColumn,
    /// A name or a type the language does not have.
    UnknownName,
    /// Two types that do not unify.
    TypeMismatch,
    /// An overload set with no fitting candidate, or a use that fits several.
    Overload,
    /// An expression where a condition (`bool`) was needed.
    NotACondition,
    /// An aggregate or a window function where one cannot go.
    AggregatePlacement,
    /// A join-side column (`.<x`, `.>x`) where it means nothing.
    JoinSide,
    /// A token the grammar does not accept.
    Syntax,
    /// A definition that refers to itself.
    Recursion,
    /// A construct the target cannot express: the SQL lowering's refusals, and
    /// the ones that are about the target's dialect rather than the program.
    Lowering,
    /// A **documented limit** of the implementation was reached: the program is
    /// well formed and the compiler is not broken, it simply cannot build
    /// something this deep or this large.
    ///
    /// Its own kind rather than [`DiagKind::Other`], because the two ask a reader
    /// for opposite things. Every other kind names a mistake in the *program*,
    /// and the fix is an edit; this one names the edge of what the compiler
    /// covers, and the fix is to write the query differently or to raise the
    /// limit. A client that groups failures for a human needs to tell those apart,
    /// and so does a CI job deciding whether to file a bug.
    Limit,
    /// A failure that is none of the above. The catch-all, so that a kind is
    /// always known and a caller never has to guess.
    #[default]
    Other,
}

impl DiagKind {
    /// The stable slug a client sees.
    ///
    /// These strings are the ones the language server published before the kind
    /// existed (derived by matching the message text), so a client that filters
    /// on them keeps working.
    pub fn code(self) -> &'static str {
        match self {
            DiagKind::UnknownColumn => "unknown-column",
            DiagKind::UnknownName => "unknown-name",
            DiagKind::TypeMismatch => "type-mismatch",
            DiagKind::Overload => "overload",
            DiagKind::NotACondition => "not-a-condition",
            DiagKind::AggregatePlacement => "aggregate-placement",
            DiagKind::JoinSide => "join-side",
            DiagKind::Syntax => "syntax",
            DiagKind::Recursion => "recursion",
            DiagKind::Lowering => "lowering",
            DiagKind::Limit => "limit",
            DiagKind::Other => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Diag {
    /// Whether this fails the build or only informs it.
    pub severity: Severity,
    /// What kind of mistake this is: the machine-readable identity, which the
    /// message (its wording) is not.
    pub kind: DiagKind,
    pub path: String,
    pub line: usize,
    /// One-based **byte** offset in `source`. The language server slices with
    /// it; `Display` converts it to a character column for humans.
    pub col: usize,
    pub message: String,
    /// The source line, for the excerpt (empty if unknown).
    pub source: String,
    /// Characters to underline, starting at the column shown in the display.
    pub width: usize,
    /// Fixes this diagnostic offers, in the order they should be shown. Empty
    /// for most: a fix exists only where the fix is mechanical.
    pub suggestions: Vec<Suggestion>,
}

/// The widest source excerpt a diagnostic prints.
///
/// A pathological line (a generated query with thousands of nested calls) used
/// to print in full; one diagnostic could then be hundreds of kilobytes and
/// bury the message in a terminal or CI log.
const MAX_EXCERPT: usize = 160;

impl Diag {
    /// The 1-based character column shown to a person.
    ///
    /// `col` itself is a byte offset: the language server slices the source at
    /// it, so it has to stay one. Rendering converts it, or a line with `é` in
    /// it reports a column three bytes too far right.
    /// The one-based **character** column a reader sees.
    ///
    /// [`Diag::col`] is a byte offset into `source` — the language server slices
    /// the text with it, and a `String` cannot be sliced at a character index.
    /// Two surfaces print a column: the human rendering (this method) and
    /// `check`'s report. Both must count characters, because a byte column
    /// moves when a line contains a multi-byte character before the caret.
    pub fn display_col(&self) -> usize {
        if self.col == 0 {
            return 0;
        }
        self.source
            .get(..self.col.saturating_sub(1))
            .map_or(self.col, |prefix| prefix.chars().count() + 1)
    }

    /// The excerpt, the caret's character offset in it, and how many carets to
    /// draw. The excerpt is clipped around the caret with ellipses.
    fn excerpt(&self) -> (String, usize, usize) {
        let chars: Vec<char> = self.source.chars().collect();
        let col = self.display_col().saturating_sub(1).min(chars.len());
        let width = self.width.max(1);

        // The underline is drawn under *columns*, not characters: a CJK glyph
        // is two columns wide, and counting characters put the carets one
        // place to the left of the text they name.
        let columns = |from: usize, to: usize| -> usize {
            chars[from..to].iter().map(|c| c.width().unwrap_or(0)).sum()
        };
        let underlined = columns(col, (col + width).min(chars.len())).max(1);

        if chars.len() <= MAX_EXCERPT {
            return (self.source.clone(), columns(0, col), underlined);
        }

        let half = MAX_EXCERPT / 2;
        let mut start = col.saturating_sub(half);
        let end = (start + MAX_EXCERPT).min(chars.len());
        if end == chars.len() {
            start = end.saturating_sub(MAX_EXCERPT);
        }

        let mut text = String::new();
        let mut pad = 0;
        if start > 0 {
            text.push('…');
            pad += 1;
        }
        pad += columns(start, col);
        text.extend(&chars[start..end]);
        if end < chars.len() {
            text.push('…');
        }
        let visible = columns(col, (col + width).min(end)).max(1);
        (text, pad, visible)
    }
}

impl fmt::Display for Diag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `line == 0` means "no position": the path is known but there is no
        // line to point at (a file that does not exist, say).
        let level = self.severity.as_str();
        if self.line == 0 {
            return write!(f, "{}: {level}: {}", self.path, self.message);
        }
        write!(
            f,
            "{}:{}:{}: {level}: {}",
            self.path,
            self.line,
            self.display_col(),
            self.message
        )?;
        if !self.source.is_empty() {
            let n = self.line.to_string();
            let (excerpt, pad, width) = self.excerpt();
            let gutter = " ".repeat(n.len());
            write!(
                f,
                "\n {n} | {excerpt}\n {gutter} | {}{}",
                " ".repeat(pad),
                "^".repeat(width)
            )?;
        }
        Ok(())
    }
}

pub struct Workspace {
    pub db: Database,
    pub files: HashMap<PathBuf, SourceFile>,
    pub modules: Vec<LoadedModule>,
    pub root: usize,
    pub diags: Vec<Diag>,
    /// Salsa input of each module (same indices as `modules`).
    pub inputs: Vec<ModuleInput>,
    /// Import errors, and each module's own diagnostics (syntax, overloads);
    /// `diags` is their concatenation, rebuilt after an edit.
    import_diags: Vec<Diag>,
    file_diags: Vec<Vec<Diag>>,
    by_path: HashMap<PathBuf, usize>,
    stack: Vec<PathBuf>,
    /// Unsaved contents supplied by an editor. These take precedence over
    /// files on disk while imports are loaded.
    overlays: HashMap<PathBuf, String>,
    /// Loaded data files by resolved path.
    data_files: HashMap<PathBuf, DataFile>,
    /// What each data file looked like when it was read, keyed like
    /// `data_files`. `None` for a file that came from an editor overlay, which
    /// has no disk state to compare against.
    data_disk: HashMap<PathBuf, Option<DiskStamp>>,
    /// The data files that could not be read, with the reason, keyed by
    /// resolved path. A later reload (or a save that creates the file) retries
    /// these, the way a created library satisfies a failed import.
    data_missing: HashMap<PathBuf, String>,
    /// The shared salsa input every `SourceFile` points at.
    data_input: DataFiles,
    /// Bumped whenever the data input is written, so a parse taken before a
    /// load is known to be stale and is re-taken.
    data_generation: u64,
    /// One throwaway module input, reused for speculative column probes (see
    /// [`Workspace::probe_fields`]).
    probe: Option<ProbeSlot>,
    /// Immutable compilation results, keyed by root module.
    ///
    /// Keyed by root rather than held in one slot because an editor asks for
    /// the diagnostics of every open document in turn, switching the root
    /// each time: a single slot threw away the compilation of the document
    /// that was just published, so publishing N open documents cost N full
    /// compilations whenever any of them had been edited. A root keeps its
    /// entry until a module it (transitively) imports changes.
    compile_cache: RefCell<HashMap<usize, CachedCompilation>>,
    /// The last compilation of each root remains available after an accepted
    /// edit so the compiler can reuse definitions whose source and checked
    /// dependencies are unchanged.
    previous_compile_cache: RefCell<HashMap<usize, CachedCompilation>>,
    /// Roots whose published diagnostics no longer describe the workspace.
    ///
    /// An edit invalidates the compilations of the roots that reach the edited
    /// module (`invalidate_compile_caches`), and those roots are exactly the
    /// documents whose diagnostics changed. Remembering them here is what lets
    /// an editor republish those documents instead of every open document: a
    /// save used to recompile each of N open files to discover that N-1 of
    /// them said the same thing as before. The set holds module indices, so a
    /// rebuilt workspace starts empty.
    needs_publish: HashSet<usize>,
}

impl Workspace {
    fn empty() -> Self {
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

    /// Workspace whose root module is an in-memory source (imports resolve
    /// relative to the current directory).
    pub fn from_source(src: &str) -> Self {
        let mut ws = Self::empty();
        ws.root = ws.add(PathBuf::from("<input>"), src.to_string());
        ws.rebuild_diags();
        ws
    }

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

    /// Workspace whose root is the file `path` with the given (possibly
    /// unsaved) contents; imports resolve relative to `path` and are read
    /// from disk. Used by the language server.
    pub fn open_with(path: &Path, text: String) -> Self {
        let mut overlays = HashMap::new();
        overlays.insert(normalize(path), text.clone());
        Self::open_with_buffers(path, text, &overlays)
    }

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

    /// Return the loaded module for a path, if it is present in this graph.
    pub fn module_for_path(&self, path: &Path) -> Option<usize> {
        self.by_path.get(&normalize(path)).copied()
    }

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
    fn sync_defs(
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

    /// Load the data files a module's reader calls name.
    ///
    /// Returns whether anything was loaded or failed, which means the parse
    /// that found the calls has to be taken again: it reported every one of
    /// them missing.
    fn load_refs(&mut self, refs: &[DataRef]) -> bool {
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

    /// Read one data file, preferring an editor's unsaved buffer.
    ///
    /// The returned stamp is `None` for an overlay, which has no disk state a
    /// later `reload_from_disk` could compare — its content is whatever the
    /// editor last sent.
    fn read_data(&self, path: &Path) -> Result<(String, Option<DiskStamp>), String> {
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

    /// Write the loaded and missing data files into the shared salsa input.
    ///
    /// Equalities are compared before writing so that a load that changed
    /// nothing does not invalidate every parse in the workspace.
    fn publish_data_files(&mut self) {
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

    /// Re-read the data files that moved, then re-parse the modules that read
    /// them.
    ///
    /// A data file is a source of a compiled query exactly as a `.cagara` file
    /// is, so a save to it has to reach the SQL a build would print. Only the
    /// modules whose reader calls name a changed file are touched: a project
    /// of hundreds of modules pays for the one data file that moved.
    fn reload_data_files(&mut self) {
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

    /// Re-parse every module that reads one of `changed`, then rebuild `diags`.
    fn refresh_data_dependents(&mut self, changed: &HashSet<PathBuf>) {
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

    /// Re-parse one module after its data changed and replace its definitions.
    ///
    /// Every definition is rebuilt rather than reused: the expanded body is
    /// derived from the data, and `sync_defs` compares source text, which did
    /// not move. The parse is cheap relative to the checks it invalidates, and
    /// a data edit is not a keystroke.
    fn refresh_module_data(&mut self, m: usize) {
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

    /// Drop every compilation that can see `m`, keeping nothing for reuse.
    ///
    /// A data edit changes an expanded body without changing the definition's
    /// source text, and the reuse proof (`DefinitionFacts`) is built from that
    /// text and the checker's facts — neither of which sees a literal. Reuse
    /// would therefore hand back the old rows. A data edit is rare and a full
    /// rebuild of the roots that read the file is the honest price.
    fn invalidate_compile_caches_hard(&mut self, m: usize) {
        let stale: Vec<usize> = (0..self.modules.len())
            .filter(|&root| self.reaches(root, m))
            .collect();
        let mut cache = self.compile_cache.borrow_mut();
        let mut previous = self.previous_compile_cache.borrow_mut();
        for root in stale {
            cache.remove(&root);
            previous.remove(&root);
            self.needs_publish.insert(root);
        }
    }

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

    /// Whether some loaded module declares an import that resolves to `path` and
    /// was not loaded.
    ///
    /// The test is the module's parsed import list against its recorded `imports`:
    /// a module that failed to read a file has a shorter list, and the missing
    /// entry's resolved path is the one to compare. A module whose imports are all
    /// present is left alone; only the new link needs a rebuild.
    fn supplies_an_import(&self, path: &Path) -> bool {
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

    /// Whether any other module imports `m`.
    fn imported_by_any(&self, m: usize) -> bool {
        let input = self.inputs[m];
        self.inputs
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != m)
            .any(|(_, k)| k.imports(&self.db).iter().any(|(_, t)| *t == input))
    }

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

    /// Take the roots that need republishing, leaving the set empty.
    pub fn take_needs_publish(&mut self) -> Vec<usize> {
        let mut out: Vec<usize> = self.needs_publish.iter().copied().collect();
        out.sort_unstable();
        self.needs_publish.clear();
        out
    }

    /// Record that `root`'s diagnostics have just been published.
    pub fn published(&mut self, root: usize) {
        self.needs_publish.remove(&root);
    }

    /// Record that `root`'s diagnostics no longer describe this workspace.
    pub fn mark_needs_publish(&mut self, root: usize) {
        self.needs_publish.insert(root);
    }

    /// The text of every loaded module, by path: what a rebuild has to compare
    /// itself against to know which documents it changed.
    pub fn texts_by_path(&self) -> HashMap<PathBuf, String> {
        self.modules
            .iter()
            .map(|m| (m.path.clone(), m.text.clone()))
            .collect()
    }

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

    /// The columns the row at `PROBE_FIELD` is known to have, for `text` in
    /// place of the root's own text.
    ///
    /// Column completion has to check a hypothetical text (the one with a
    /// marker written where the cursor is) without disturbing the module graph
    /// the user is editing. It goes to a dedicated module input in *this*
    /// database rather than a separate workspace copy, which would build a
    /// whole new database and re-add every module — parsing the prelude and
    /// the file again for each keystroke typed after a `.`. Here only a probe
    /// module is parsed and checked, and the modules it imports are the ones
    /// already memoized for the real graph, so a probe costs one module check
    /// and leaves the live queries untouched.
    ///
    /// Takes `&mut self` because writing the probe's text is a write to this
    /// database, exactly like [`Workspace::set_source`]: a copy of the storage
    /// handle must not be used for that.
    pub fn probe_fields(&mut self, text: &str) -> Option<Vec<(String, String)>> {
        let root = self.inputs[self.root];
        let prelude = *root.prelude(&self.db);
        let imports = root.imports(&self.db).clone();
        let root_file = *root.file(&self.db);
        let base = root_file.base(&self.db).clone();
        let files = *root_file.files(&self.db);
        let generation = self.data_generation;
        let (file, input, previous_defs, previous_sources) = match &self.probe {
            Some(slot) if slot.generation == generation => (
                slot.file,
                slot.input,
                slot.defs.clone(),
                slot.def_sources.clone(),
            ),
            Some(slot) => (slot.file, slot.input, Vec::new(), Vec::new()),
            None => {
                let file = SourceFile::new(&self.db, text.to_string(), base.clone(), files);
                let input = ModuleInput::new(
                    &self.db,
                    self.modules.len(),
                    PathBuf::from(PROBE_PATH),
                    file,
                    prelude,
                    imports.clone(),
                    Vec::new(),
                );
                self.probe = Some(ProbeSlot {
                    file,
                    input,
                    defs: Vec::new(),
                    def_sources: Vec::new(),
                    generation,
                });
                (file, input, Vec::new(), Vec::new())
            }
        };
        // The root, and with it the imports a probe must see, may have changed
        // since the slot was made. Its directory too: a reader path is relative
        // to the file the probe is standing in for.
        if *input.prelude(&self.db) != prelude {
            input.set_prelude(&mut self.db).to(prelude);
        }
        if input.imports(&self.db).as_slice() != imports.as_slice() {
            input.set_imports(&mut self.db).to(imports);
        }
        if file.base(&self.db) != &base {
            file.set_base(&mut self.db).to(base);
        }
        if *file.files(&self.db) != files {
            file.set_files(&mut self.db).to(files);
        }
        if file.text(&self.db) != text {
            file.set_text(&mut self.db).to(text.to_string());
        }
        // Re-read the definitions of the probe text: only the one the marker
        // sits in is new, so the rest of the module keeps its checks.
        let mut parsed = parse_module(&self.db, file).clone();
        let refs = parsed.data_refs.clone();
        if self.load_refs(&refs) {
            parsed = parse_module(&self.db, file).clone();
        }
        let (defs, sources) =
            self.sync_defs(&previous_defs, &previous_sources, &parsed.module.defs, text);
        if defs != previous_defs {
            input.set_defs(&mut self.db).to(defs.clone());
        }
        if let Some(slot) = &mut self.probe {
            slot.defs = defs;
            slot.def_sources = sources;
            slot.generation = generation;
        }
        crate::check::probe_fields(&self.db, input)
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
    fn add(&mut self, path: PathBuf, text: String) -> usize {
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

    pub(crate) fn compilation_cache(&self) -> Option<Compilation> {
        self.compile_cache
            .borrow()
            .get(&self.root)
            .map(|cached| cached.compilation.clone())
    }

    pub(crate) fn compilation_diagnostics(&self) -> Option<Vec<Diag>> {
        self.compile_cache
            .borrow()
            .get(&self.root)
            .map(|cached| cached.compilation.diagnostics.clone())
    }

    pub(crate) fn set_compilation_cache(&self, compilation: CachedCompilation) {
        self.compile_cache
            .borrow_mut()
            .insert(self.root, compilation);
    }

    pub(crate) fn take_previous_compilation(&self) -> Option<CachedCompilation> {
        self.previous_compile_cache.borrow_mut().remove(&self.root)
    }

    /// Drop the compilation of every root that can see module `m`.
    ///
    /// A root that cannot reach `m` — a document in another file that imports
    /// none of the same modules — is unaffected by the edit, so its cached
    /// compilation is still exactly right and is kept. The dropped entries are
    /// retained as *previous* compilations, which is what lets the compiler
    /// reuse the definitions an edit did not touch.
    fn invalidate_compile_caches(&mut self, m: usize) {
        let stale: Vec<usize> = self
            .compile_cache
            .borrow()
            .keys()
            .copied()
            .filter(|&root| self.reaches(root, m))
            .collect();
        if stale.is_empty() {
            return;
        }
        let mut cache = self.compile_cache.borrow_mut();
        let mut previous = self.previous_compile_cache.borrow_mut();
        for root in stale {
            if let Some(cached) = cache.remove(&root) {
                previous.insert(root, cached);
            }
            // The document that owns this root is exactly the document whose
            // published diagnostics no longer hold: they were computed from the
            // compilation that has just been dropped.
            self.needs_publish.insert(root);
        }
    }

    /// Whether module `from` is `target` or (transitively) imports it.
    fn reaches(&self, from: usize, target: usize) -> bool {
        self.modules_reachable_from(from)[target]
    }

    fn rebuild_diags(&mut self) {
        self.diags = self
            .import_diags
            .iter()
            .chain(self.file_diags.iter().flatten())
            .cloned()
            .collect();
    }

    fn import(&mut self, from: &Path, text: &str, imp: &Import) -> Option<usize> {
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

    pub fn diag(
        &self,
        m: usize,
        offset: usize,
        message: impl Into<String>,
        kind: DiagKind,
    ) -> Diag {
        let md = &self.modules[m];
        make_diag_indexed(
            &md.path,
            &md.text,
            &md.line_starts,
            offset,
            offset,
            message.into(),
            kind,
            Vec::new(),
        )
    }

    /// A diagnostic underlining `span` in module `m`.
    pub fn diag_span(
        &self,
        m: usize,
        span: Span,
        message: impl Into<String>,
        kind: DiagKind,
    ) -> Diag {
        let md = &self.modules[m];
        make_diag_indexed(
            &md.path,
            &md.text,
            &md.line_starts,
            span.start as usize,
            span.end as usize,
            message.into(),
            kind,
            Vec::new(),
        )
    }
}

/// The source text of one definition.
///
/// A span always lies on the text it was parsed from; the fallback covers a
/// caller that hands over a span from a different text, where no slice is
/// meaningful and an empty one is the honest answer.
fn def_text(text: &str, span: Span) -> &str {
    text.get(span.start as usize..span.end as usize)
        .unwrap_or("")
}

fn normalize(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// A module's import list, as `(path, alias)` in source order. Two texts
/// agree on their imports when these are equal.
fn imports(md: &Module) -> Vec<(String, Option<String>)> {
    md.imports
        .iter()
        .map(|i| (i.path.clone(), i.alias.clone()))
        .collect()
}

/// Syntax errors of a file, and overloads missing a signature.
fn file_diags(
    path: &Path,
    text: &str,
    parsed: &ParsedModule,
    own: &HashMap<String, Binding>,
) -> Vec<Diag> {
    // One line index for the whole file: a syntax-error-heavy file would
    // otherwise rescan the text once per diagnostic.
    let starts = line_starts(text);
    let mut out: Vec<Diag> = parsed
        .errors
        .iter()
        .map(|e| {
            make_diag_indexed(
                path,
                text,
                &starts,
                e.offset,
                e.offset,
                // A nesting limit is not a syntax mistake: the text is well formed
                // and this implementation stops. It must not be *called* a syntax
                // error either — a reader told to look for a typo will not find one,
                // and will reasonably conclude the compiler is wrong. So both the
                // prefix and the kind follow the parser's own answer.
                match e.kind {
                    cagara_syntax::ParseErrorKind::Syntax => {
                        format!("syntax error: {}", e.message)
                    }
                    cagara_syntax::ParseErrorKind::Limit => e.message.clone(),
                },
                match e.kind {
                    cagara_syntax::ParseErrorKind::Syntax => DiagKind::Syntax,
                    cagara_syntax::ParseErrorKind::Limit => DiagKind::Limit,
                },
                Vec::new(),
            )
        })
        .collect();
    // A data reader's failures are the file's diagnostics, rendered at the call
    // that named the file — the one line of this source the reader can edit.
    for (span, message) in &parsed.data_errors {
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            span.start as usize,
            span.end as usize,
            message.clone(),
            DiagKind::Other,
            Vec::new(),
        ));
    }
    let mut missing: Vec<(usize, &str)> = Vec::new();
    for (name, b) in own {
        if let Binding::Overloads(_, is) = b {
            missing.extend(
                is.iter()
                    .filter(|&&i| parsed.module.defs[i].ty.is_none())
                    .map(|&i| (i, name.as_str())),
            );
        }
    }
    missing.sort();
    for (i, name) in missing {
        let msg = format!("`{name}` is defined more than once, so each definition needs a type signature (overloading)");
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            parsed.module.defs[i].span.start as usize,
            parsed.module.defs[i].span.start as usize,
            msg,
            DiagKind::Overload,
            Vec::new(),
        ));
    }
    // An overload may replace *types*, never the number of parameters.
    //
    // A name with two arities poisons every partial application: `f .a` fits
    // the one-parameter candidate and the two-parameter one that is still
    // waiting for its second argument, so the checker reports `ambiguous use`
    // at some call site instead of the definition that caused it.
    let mut uneven: Vec<(usize, &str, usize, usize)> = Vec::new();
    for (name, b) in own {
        if let Binding::Overloads(_, is) = b {
            let mut first: Option<usize> = None;
            for &i in is {
                let Some(ty) = &parsed.module.defs[i].ty else {
                    continue;
                };
                let n = params_of(ty);
                match first {
                    None => first = Some(n),
                    Some(m) if m != n => uneven.push((i, name.as_str(), n, m)),
                    _ => {}
                }
            }
        }
    }
    // Two definitions of one name with the *same* signature: the second can
    // never be selected, so it is a mistake rather than an overload.
    let mut duplicates: Vec<(usize, &str, usize)> = Vec::new();
    for (name, b) in own {
        if let Binding::Overloads(_, is) = b {
            for (k, &i) in is.iter().enumerate() {
                let Some(ti) = &parsed.module.defs[i].ty else {
                    continue;
                };
                for &j in &is[k + 1..] {
                    let Some(tj) = &parsed.module.defs[j].ty else {
                        continue;
                    };
                    if same_signature(ti, tj) {
                        duplicates.push((j, name.as_str(), i));
                    }
                }
            }
        }
    }
    duplicates.sort();
    for (j, name, i) in duplicates {
        let first = line_at(
            &line_starts(text),
            parsed.module.defs[i].span.start as usize,
        );
        let msg = format!(
            "`{name}` has two definitions with the same signature, so this one can never be \
             chosen: every use that fits it fits the one at line {}. An overload must replace a \
             type (`int` for `float`, `maybe a` for `a`), not repeat it",
            first
        );
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            parsed.module.defs[j].span.start as usize,
            parsed.module.defs[j].span.start as usize,
            msg,
            DiagKind::Overload,
            Vec::new(),
        ));
    }
    uneven.sort();
    for (i, name, n, want) in uneven {
        let msg = format!(
            "`{name}` is overloaded with different numbers of parameters: this definition takes \
             {n}, the others take {want}. An overload may replace types, not parameters, because \
             `{name} x` must have exactly one meaning"
        );
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            parsed.module.defs[i].span.start as usize,
            parsed.module.defs[i].span.start as usize,
            msg,
            DiagKind::Overload,
            Vec::new(),
        ));
    }
    // A `---` block documents the item below it. One that trails a line of code
    // documents nothing, and it used to disappear without a word: the writer's
    // text never reached `cagara doc`, the editor's hover or the reference, and
    // nothing said so. A warning rather than an error, because the program
    // compiles and means what its types say either way.
    for (offset, len) in trailing_doc_markers(text) {
        out.push(
            make_diag_indexed(
                path,
                text,
                &starts,
                offset,
                offset + len,
                "a `---` block documents the item on the line below it; this one trails code, so \
                 nothing is documented — move it onto its own line above the definition or field"
                    .to_string(),
                DiagKind::Other,
                Vec::new(),
            )
            .as_warning(),
        );
    }
    out
}

/// The offset and length of every `---` comment that is not alone on its line.
///
/// Read from the lexer rather than by scanning lines, so a `---` inside a string
/// or a block comment cannot be mistaken for a doc marker. The line prefix before
/// the token is whitespace exactly when the marker stands on its own line, which
/// is the position that documents the item below.
fn trailing_doc_markers(text: &str) -> Vec<(usize, usize)> {
    use cagara_syntax::lexer::{lex, Token};
    lex(text)
        .into_iter()
        .filter(|t| {
            t.kind == Token::Comment && t.text.starts_with(cagara_syntax::docs::ITEM_MARKER)
        })
        // The same rule the document model uses: a marker is trailing when
        // something that is not whitespace stands before it on its line.
        .filter(|t| !cagara_syntax::docs::starts_its_line(text, t.offset))
        .map(|t| (t.offset, t.text.len()))
        .collect()
}

/// Two signatures that are the same up to the names of their type variables.
///
/// This is the *duplicate* case, not every overlap. `sum : expr ?g ?r int -> …`
/// next to `sum : expr ?g ?r float -> …` is two different types; `asc : expr ?g ?r a ->
/// sortkey ?r` next to `asc : expr ?g ?r (maybe a) -> sortkey ?r` differs by a
/// constructor. Both are intended. Two definitions whose signatures normalize
/// to the same string are not: the second can never be chosen, because every
/// use that fits it fits the first, so the only thing it adds is a call site
/// that reports `ambiguous use`.
///
/// A stronger rule — "one signature is an instance of the other, so it is
/// dead" — is what §11.13 of the design asked for, and it is *wrong* here for
/// exactly the reason the nullable overloads work: `a` cannot be instantiated
/// with a `maybe`, so `a` does not subsume `maybe a`. Deciding that needs the
/// checker's nullability policy, which this syntactic pass does not have; the
/// duplicate rule is the part that is true either way.
fn same_signature(a: &TypeExpr, b: &TypeExpr) -> bool {
    fn variable(name: &str, poly: bool, vars: &mut Vec<String>, out: &mut String) {
        let key = format!("{}{name}", if poly { "??" } else { "?" });
        let index = vars.iter().position(|v| v == &key).unwrap_or_else(|| {
            vars.push(key);
            vars.len() - 1
        });
        out.push_str(&format!("{}{}", if poly { "??" } else { "?" }, index));
    }
    fn normalize(t: &TypeExpr, vars: &mut Vec<String>, out: &mut String) {
        match t {
            TypeExpr::Nat(n, _) => out.push_str(&n.to_string()),
            TypeExpr::Fun(p, r) => {
                out.push('(');
                normalize(p, vars, out);
                out.push_str(" -> ");
                normalize(r, vars, out);
                out.push(')');
            }
            TypeExpr::App {
                head,
                args,
                var,
                poly,
                ..
            } => {
                if *var && args.is_empty() {
                    variable(head, *poly, vars, out);
                    return;
                }
                out.push_str(head);
                if !args.is_empty() {
                    out.push('(');
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        normalize(a, vars, out);
                    }
                    out.push(')');
                }
            }
            TypeExpr::Record { fields, tail, .. } => {
                out.push('{');
                for (i, f) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&f.name);
                    out.push_str(" = ");
                    normalize(&f.ty, vars, out);
                }
                if let Some(t) = tail {
                    out.push_str(" | ");
                    variable(t, false, vars, out);
                }
                out.push('}');
            }
            TypeExpr::Str(s, _) => {
                out.push('"');
                out.push_str(s);
                out.push('"');
            }
            TypeExpr::Error(_) => out.push('?'),
        }
    }
    let mut ka = Vec::new();
    let mut kb = Vec::new();
    let (mut sa, mut sb) = (String::new(), String::new());
    normalize(a, &mut ka, &mut sa);
    normalize(b, &mut kb, &mut sb);
    sa == sb
}

/// How many parameters a signature declares.
fn params_of(ty: &TypeExpr) -> usize {
    match ty {
        TypeExpr::Fun(_, r) => 1 + params_of(r),
        _ => 0,
    }
}

fn make_diag(path: &Path, text: &str, offset: usize, message: String, kind: DiagKind) -> Diag {
    make_diag_range(path, text, offset, offset, message, kind)
}

// The line table is `cagara-syntax`'s: one rule for the lexer, the document
// model and every diagnostic. Re-exported because the memoized module check
// renders a module's diagnostics once, when its text changes.
pub(crate) use cagara_syntax::line_index::{line_at, line_starts};

/// Build a diagnostic from a precomputed line index. Prefer this over
/// [`make_diag_range`] whenever several diagnostics share one text.
// Every argument is one field of the `Diag` below, and a caller always has all of
// them; the alternative is a builder that would let the location and the message be
// separated, which is exactly how a diagnostic ends up pointing at the wrong line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn make_diag_indexed(
    path: &Path,
    text: &str,
    starts: &[usize],
    start: usize,
    end: usize,
    message: String,
    kind: DiagKind,
    suggestions: Vec<Suggestion>,
) -> Diag {
    // An offset from a parse of a *different* text can land inside a
    // multi-byte character of this one. Snap to a boundary rather than
    // panicking: a diagnostic is not worth crashing over.
    let mut start = start.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = end.clamp(start, text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let line = line_at(starts, start);
    let line_start = starts[line - 1];
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let col = start - line_start + 1;
    // Underline up to the end of the span or of the line, whichever is first.
    let width = text[start..end.min(line_end)].chars().count();
    Diag {
        // Errors by default: every caller that does not say otherwise is
        // reporting something that fails the build. `with_severity` is how the
        // checker marks the handful that only advise.
        severity: Severity::Error,
        kind,
        suggestions,
        path: path.display().to_string(),
        line,
        col,
        message,
        source: text[line_start..line_end].trim_end().to_string(),
        width,
    }
}

impl Diag {
    /// The same diagnostic, reported as a warning instead of an error.
    pub fn as_warning(mut self) -> Self {
        self.severity = Severity::Warning;
        self
    }
}

/// [`make_diag_indexed`] for a caller with no line index: builds one per call,
/// so it is linear in the text length. Use the indexed form for repeated calls.
fn make_diag_range(
    path: &Path,
    text: &str,
    start: usize,
    end: usize,
    message: String,
    kind: DiagKind,
) -> Diag {
    make_diag_indexed(
        path,
        text,
        &line_starts(text),
        start,
        end,
        message,
        kind,
        Vec::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::{Diag, DiagKind, Severity, Workspace};
    use crate::db::SourceFile;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    /// The loaded paths, for a failure message that says which modules exist.
    fn paths(ws: &Workspace) -> Vec<String> {
        ws.modules
            .iter()
            .map(|m| m.path.display().to_string())
            .collect()
    }

    /// A save reloads files in place instead of rebuilding the graph.
    #[test]
    fn reloading_from_disk_keeps_the_database_and_its_caches() {
        let dir = PathBuf::from("/tmp/cagara-reload");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.cagara");
        let lib = dir.join("lib.cagara");
        std::fs::write(&lib, "value = 1\n").unwrap();
        let root = "import \"lib.cagara\" as lib\nqa = lib.value\n";
        std::fs::write(&a, root).unwrap();

        // Only the root is open in the editor; `lib` comes from disk.
        let buffers = HashMap::from([(a.clone(), root.to_string())]);
        let mut ws = Workspace::open_with_buffers(&a, root.to_string(), &buffers);
        let lib_module = ws.module_for_path(&lib).unwrap();
        let _ = crate::compile_diagnostics(&ws);
        assert!(ws.compilation_diagnostics().is_some());

        // Another root whose compilation must survive the reload.
        std::fs::write(&a, root).unwrap();

        std::fs::write(&lib, "value = 2\n").unwrap();
        assert!(
            ws.reload_from_disk(),
            "a plain text change reloads in place"
        );
        assert_eq!(ws.modules[lib_module].text, "value = 2\n");
        assert!(crate::check(&ws).errors().is_empty(), "{:?}", ws.diags);

        // An import changed, so the graph no longer describes the files and
        // the caller has to rebuild it.
        std::fs::write(&lib, "import \"other.cagara\"\nvalue = 3\n").unwrap();
        assert!(!ws.reload_from_disk(), "an import change needs a rebuild");
    }

    /// Editing one open document must not throw away another's compilation.
    ///
    /// The language server publishes every open document's diagnostics after
    /// each edit, switching the root each time; a single-slot cache made that
    /// N full compilations per keystroke.
    #[test]
    fn an_edit_keeps_the_compilations_of_unrelated_roots() {
        let a = PathBuf::from("/tmp/cagara-cache/a.cagara");
        let b = PathBuf::from("/tmp/cagara-cache/b.cagara");
        let lib = PathBuf::from("/tmp/cagara-cache/lib.cagara");
        let buffers = HashMap::from([
            (
                a.clone(),
                "import \"lib.cagara\" as lib\nqa = lib.value\n".to_string(),
            ),
            (
                b.clone(),
                "import \"lib.cagara\" as lib\nqb = lib.value\n".to_string(),
            ),
            (lib.clone(), "value = 1\n".to_string()),
        ]);
        let mut ws = Workspace::open_with_buffers(&a, buffers[&a].clone(), &buffers);

        // Compile both roots, then edit A.
        assert!(ws.set_root_path(&a));
        let _ = crate::compile_diagnostics(&ws);
        assert!(ws.compilation_diagnostics().is_some(), "A compiled");
        assert!(ws.set_root_path(&b));
        let _ = crate::compile_diagnostics(&ws);
        assert!(ws.compilation_diagnostics().is_some(), "B compiled");

        let ma = ws.module_for_path(&a).unwrap();
        assert!(ws.set_source(ma, buffers[&a].replace("qa = ", "qa2 = ")));
        assert!(ws.set_root_path(&b));
        assert!(
            ws.compilation_diagnostics().is_some(),
            "editing A dropped B's compilation"
        );
        assert!(ws.set_root_path(&a));
        let _ = crate::compile_diagnostics(&ws);

        // Editing the shared import invalidates both, since both can see it.
        let mlib = ws.module_for_path(&lib).unwrap();
        assert!(ws.set_source(mlib, "value = 2\n".to_string()));
        assert!(ws.compilation_diagnostics().is_none(), "A sees lib");
        assert!(ws.set_root_path(&b));
        assert!(ws.compilation_diagnostics().is_none(), "B sees lib");
    }

    #[test]
    fn open_buffers_override_imports_and_share_a_graph() {
        let root = PathBuf::from("/tmp/cagara-shared/root.cagara");
        let imported = PathBuf::from("/tmp/cagara-shared/lib.cagara");
        let mut buffers: HashMap<PathBuf, String> = HashMap::new();
        buffers.insert(
            root.clone(),
            "import \"lib.cagara\" as lib\nq = lib.value\n".into(),
        );
        buffers.insert(imported.clone(), "value = 42\n".into());
        let ws = Workspace::open_with_buffers(&root, buffers[&root].clone(), &buffers);
        assert!(ws.diags.is_empty(), "{:?}", ws.diags);
        assert!(ws
            .module_for_path(Path::new("/tmp/cagara-shared/lib.cagara"))
            .is_some());
        assert_eq!(ws.modules[ws.root].module.defs[0].name, "q");
    }

    /// One file is one module, however many buffers name it.
    ///
    /// When several documents are open and neither of the other two is the
    /// root, the root imports one of them and the loader also visits both as
    /// buffers. The buffer list used to be filtered *before* the loop, so a
    /// document already pulled in as an import was loaded a second time: two
    /// modules for one path, with `by_path` pointing at the copy the importers
    /// did not use. An edit then went to the copy nobody read, and the analysis
    /// silently kept the old text.
    #[test]
    fn a_buffer_reached_as_an_import_is_not_loaded_twice() {
        let root = PathBuf::from("/tmp/cagara-dup/root.cagara");
        let middle = PathBuf::from("/tmp/cagara-dup/b.cagara");
        let leaf = PathBuf::from("/tmp/cagara-dup/c.cagara");
        let buffers = HashMap::from([
            (
                root.clone(),
                "import \"b.cagara\" as b\nq = b.value\n".to_string(),
            ),
            (
                middle.clone(),
                "import \"c.cagara\" as c\nvalue = c.value\n".to_string(),
            ),
            (leaf.clone(), "value = 1\n".to_string()),
        ]);
        let mut ws = Workspace::open_with_buffers(&root, buffers[&root].clone(), &buffers);

        // One module per path — the prelude is module 0, then the three files,
        // each exactly once.
        assert_eq!(ws.modules.len(), 4, "{:?}", paths(&ws));
        for p in [&root, &middle, &leaf] {
            let seen = paths(&ws)
                .iter()
                .filter(|s| s.ends_with(p.file_name().unwrap().to_str().unwrap()))
                .count();
            assert_eq!(seen, 1, "one module for {p:?}: {:?}", paths(&ws));
        }
        let leaf_module = ws.module_for_path(&leaf).expect("the leaf is loaded");

        // And an edit reaches the copy its importer reads.
        assert!(ws.set_source(leaf_module, "value = 2\n".into()));
        assert!(crate::check::check(&ws).errors().is_empty());
        assert_eq!(ws.modules[leaf_module].text, "value = 2\n");
    }

    #[test]
    fn edits_share_unchanged_scopes_and_preserve_previous_exports() {
        use std::sync::Arc;

        let root = PathBuf::from("/tmp/cagara-scopes/root.cagara");
        let lib = root.with_file_name("lib.cagara");
        let source = "import \"lib.cagara\"\nq = value\n";
        let buffers = HashMap::from([(lib.clone(), "value = 42\n".into())]);
        let mut ws = Workspace::open_with_buffers(&root, source.into(), &buffers);
        let imported = ws.module_for_path(&lib).unwrap();
        let exports = Arc::clone(&ws.modules[imported].own);
        let scope = Arc::clone(&ws.modules[imported].scope);

        assert!(ws.set_source(ws.root, source.replace("q = value", "q = value + 1")));
        assert!(Arc::ptr_eq(&exports, &ws.modules[imported].own));
        assert!(Arc::ptr_eq(&scope, &ws.modules[imported].scope));
        assert!(crate::check::check(&ws).errors().is_empty());

        assert!(ws.set_source(imported, "other = 42\n".into()));
        assert!(exports.contains_key("value"));
        assert!(!exports.contains_key("other"));
        assert!(!ws.modules[ws.root].scope.contains_key("value"));
        assert!(ws.modules[ws.root].scope.contains_key("other"));
        assert!(!crate::check::check(&ws).errors().is_empty());
    }

    /// The db text and the workspace text must always be the same text:
    /// spans come from the parsed db text while diagnostics are rendered
    /// against the workspace's, so a difference means the two phases are
    /// analyzing different programs (and can panic on a char boundary).
    fn assert_texts_agree(ws: &Workspace) {
        for (m, md) in ws.modules.iter().enumerate() {
            let file: SourceFile = *ws.inputs[m].file(&ws.db);
            assert_eq!(
                file.text(&ws.db),
                md.text.as_str(),
                "module {m} ({}) desynced",
                md.path.display()
            );
            assert_eq!(
                crate::lower::parse_module(&ws.db, file).module.defs.len(),
                md.module.defs.len(),
                "module {m} parsed differently in the two phases"
            );
        }
    }

    #[test]
    fn a_rejected_edit_leaves_both_texts_alone() {
        let mut ws = Workspace::from_source("q = 1\n");
        let root = ws.root;
        assert_texts_agree(&ws);
        // Changing the imports is refused, and the db must not keep the new
        // text: the workspace was not updated for it, so keeping it would
        // leave the two phases analyzing different programs.
        let longer = "import \"missing.cagara\"\nq = 1\nr = 2\n";
        assert!(!ws.set_source(root, longer.to_string()));
        assert_texts_agree(&ws);
        assert_eq!(ws.modules[root].text, "q = 1\n");
        // The workspace still works after the refused edit.
        assert!(ws.diags.is_empty(), "{:?}", ws.diags);
        assert!(ws.set_source(root, "w = 9\n".to_string()));
        assert_texts_agree(&ws);
    }

    #[test]
    fn an_accepted_edit_keeps_both_texts_in_step() {
        let mut ws = Workspace::from_source("q = 1\n");
        let root = ws.root;
        // Growing, shrinking, and a multi-byte edit all stay in step.
        for text in [
            "q = 1\nr = 2\ns = 3\n",
            "q =\n",
            "q = \"héllo wörld\"\n",
            "x = 1\n",
        ] {
            assert!(ws.set_source(root, text.to_string()), "{text:?}");
            assert_texts_agree(&ws);
        }
        // Diagnostics render against the same text the span came from, so an
        // offset that is not a char boundary of it cannot panic.
        let _ = ws.diag(root, 7, "boom", DiagKind::Other);
    }

    #[test]
    fn a_diagnostic_offset_inside_a_character_is_snapped() {
        // A span from a parse of another text can land inside a multi-byte
        // character; rendering must not panic.
        let ws = Workspace::from_source("q = \"héllo\"\n");
        let diag = ws.diag(ws.root, 7, "boom", DiagKind::Other);
        assert_eq!(diag.line, 1, "{diag:?}");
        let diag = ws.diag(
            ws.root,
            "q = \"héllo\"\n".len() - 1,
            "boom",
            DiagKind::Other,
        );
        assert_eq!(diag.line, 1, "{diag:?}");
    }

    /// A bare `\r` ends a line in a diagnostic too.
    ///
    /// The lexer and the parser's layout have always treated `\r` as a line
    /// break; the diagnostic line table counted only `\n`, so every position in
    /// a CR-only file reported line 1. One rule (cagara-syntax's line index)
    /// now serves both.
    #[test]
    fn a_diagnostic_line_counts_a_bare_carriage_return() {
        let text = "a = 1\rb = 2\r";
        let ws = Workspace::from_source(text);
        let offset = text.find("b").expect("b");
        let d = ws.diag(ws.root, offset, "x", DiagKind::Other);
        assert_eq!(d.line, 2, "{d:?}");
        assert_eq!(d.col, 1, "{d:?}");
    }

    /// The cached line index must give the same line and column as counting
    /// newlines in the text directly, at every offset of a multi-line file
    /// with multi-byte characters and no trailing newline.
    #[test]
    fn diagnostic_lines_match_a_direct_count_at_every_offset() {
        let text = "a = 1\nb = \"héllo\"\nc = 3";
        let ws = Workspace::from_source(text);
        for offset in 0..=text.len() {
            if !text.is_char_boundary(offset) {
                continue;
            }
            let d = ws.diag(ws.root, offset, "x", DiagKind::Other);
            let before = &text[..offset];
            let expected_line = before.matches('\n').count() + 1;
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            assert_eq!(d.line, expected_line, "line at offset {offset}");
            assert_eq!(d.col, offset - line_start + 1, "col at offset {offset}");
        }
    }

    /// A diagnostic prints character columns, while `col` stays a byte offset
    /// for the language server.
    #[test]
    fn a_rendered_column_counts_characters() {
        let diag = Diag {
            suggestions: Vec::new(),
            severity: Severity::Error,
            kind: DiagKind::Other,
            path: "q.cagara".into(),
            line: 1,
            col: 12,
            message: "boom".into(),
            source: "q = \"é\" & nope".into(),
            width: 4,
        };
        let rendered = diag.to_string();
        assert!(
            rendered.starts_with("q.cagara:1:11: error: boom"),
            "{rendered}"
        );
        assert_eq!(diag.col, 12, "the stored offset must stay a byte offset");
    }

    /// A wide glyph is two columns on screen, so the caret is drawn under the
    /// text it names rather than one column to the left.
    #[test]
    fn a_wide_glyph_takes_two_columns_of_excerpt() {
        let diag = Diag {
            suggestions: Vec::new(),
            severity: Severity::Error,
            kind: DiagKind::Other,
            path: "q.cagara".into(),
            line: 1,
            // The 1-based byte column of `nope`: `-- ` is 3 bytes, each CJK
            // glyph is 3, and the space after them is 1.
            col: 11,
            message: "boom".into(),
            source: "-- 中文 nope".into(),
            width: 4,
        };
        let rendered = diag.to_string();
        assert!(
            rendered.starts_with("q.cagara:1:7: error: boom"),
            "{rendered}"
        );
        let caret = rendered.lines().last().expect("caret line");
        // `-- ` is 3 display columns, `中文` is 4, and the space after them is
        // 1: the four carets start at column 8, not at character 6.
        assert_eq!(&caret["   | ".len()..], "        ^^^^", "{rendered}");
    }

    /// A long source line is clipped around the caret rather than printed in
    /// full.
    #[test]
    fn a_long_diagnostic_line_is_clipped() {
        let source: String = "a".repeat(1000);
        let diag = Diag {
            suggestions: Vec::new(),
            severity: Severity::Error,
            kind: DiagKind::Other,
            path: "q.cagara".into(),
            line: 1,
            col: 500,
            message: "boom".into(),
            source,
            width: 3,
        };
        let rendered = diag.to_string();
        assert!(rendered.contains('…'), "{rendered}");
        assert!(
            rendered
                .lines()
                .nth(1)
                .is_some_and(|line| line.chars().count() < 250),
            "the excerpt was not clipped: {rendered}"
        );
    }

    /// A UTF-8 BOM is accepted and never enters a span or excerpt.
    #[test]
    fn a_bom_is_not_source_text() {
        let src = "\u{feff}main = 1\n";
        let ws = Workspace::from_source(src);
        assert!(ws.diags.is_empty(), "{:?}", ws.diags);
        assert_eq!(ws.modules[ws.root].text, "main = 1\n");
        assert!(crate::check::check(&ws).errors().is_empty());

        let mut ws = Workspace::from_source("q = 1\n");
        let root = ws.root;
        assert!(ws.set_source(root, "\u{feff}q = 2\n".to_string()));
        assert_eq!(ws.modules[root].text, "q = 2\n");
    }

    /// Fixity cannot be declared, because the table is fixed.
    ///
    /// `infixl` and `infixr` are no longer part of the language, so a line
    /// that reads like a declaration is an ordinary definition — and one that
    /// cannot shadow an operator, because the table is not built from source
    /// at all.
    #[test]
    fn fixity_is_not_declarable() {
        // `infixl` is an ordinary name here, so this is a definition of it.
        let ws = Workspace::from_source("infixl = 1\nq = 1\n");
        assert!(ws.diags.is_empty(), "{:?}", ws.diags);

        // A spelling outside the table still cannot be used as an operator.
        let ws = Workspace::from_source("q = a ~= b\n");
        assert!(
            ws.diags
                .iter()
                .any(|d| d.message.contains("unknown operator")),
            "{:?}",
            ws.diags
        );
    }

    /// `-- no prelude` on the first line removes the implicit import, and with
    /// it every name the prelude defines — but not the grammar.
    ///
    /// That split is the whole point: `&`, `where` and `+` are the compiler's
    /// syntax, so they still parse, while `_&_`, `where` and `_+_` are names
    /// the module no longer has. A user prelude is then just a module to
    /// import.
    #[test]
    fn the_prelude_can_be_turned_off() {
        // Unknown names are a *checker* result, not a load diagnostic, so the
        // assertions below ask the checker.
        let msgs = |src: &str| -> Vec<String> {
            let ws = Workspace::from_source(src);
            let load: Vec<String> = ws.diags.iter().map(|d| d.message.clone()).collect();
            let tc = crate::check::check(&ws);
            load.into_iter()
                .chain(tc.errors().iter().map(|e| e.diag.message.clone()))
                .collect()
        };

        let errors = msgs("-- no prelude\nq = table \"s\" \"t\"\n");
        assert!(
            errors.iter().any(|m| m.contains("unknown name `table`")),
            "{errors:?}"
        );
        // No syntax error: the pipeline grammar does not depend on the prelude.
        assert!(
            !errors.iter().any(|m| m.contains("syntax error")),
            "the grammar must survive turning the prelude off: {errors:?}"
        );

        // A module that opts out can define the names itself — including the
        // `primitive` form, which needs no import because it is a body form
        // rather than a name.
        let errors = msgs(
            "-- no prelude\n\
             table : string -> string -> query ?r = primitive \"__table\"\n\
             t : query { a = int } = table \"s\" \"t\"\n",
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The `__` vocabulary belongs to the `primitive` body form, not to any
    /// module's scope, so it is not a name a module can refer to.
    #[test]
    fn primitives_are_not_names_in_scope() {
        for src in [
            // In the prelude itself: the form is spelled, not the name.
            "q = __where\n",
            // And in a module that opted out.
            "-- no prelude\nq = __where\n",
        ] {
            let ws = Workspace::from_source(src);
            let tc = crate::check::check(&ws);
            assert!(
                tc.errors()
                    .iter()
                    .any(|e| e.diag.message.contains("unknown name `__where`")),
                "{src:?}: {:?}",
                tc.errors()
            );
        }
    }

    /// The exact marker, and only it, turns the prelude off.
    ///
    /// The check is textual, so it has to be strict: a loose match would let
    /// an ordinary comment disable the prelude by accident, and the symptom
    /// would be a hundred unknown names rather than a word about the marker.
    #[test]
    fn the_opt_out_marker_is_exact() {
        for src in [
            // Leading whitespace, or anything after it, is not the marker.
            " -- no prelude\nq = 1\n",
            "# no prelude \nq = 1\n",
            "# no prelude, please\nq = 1\n",
            // Not on the first line.
            "# a comment\n-- no prelude\nq = 1\n",
        ] {
            // `upper` is the prelude's, so it resolving proves the prelude is
            // still there.
            let ws = Workspace::from_source(&format!(
                "{src}r : expr ?g ?r string -> expr ?g ?r string = upper\n"
            ));
            let tc = crate::check::check(&ws);
            assert!(
                !tc.errors()
                    .iter()
                    .any(|e| e.diag.message.contains("unknown name `upper`")),
                "{src:?} opted out but should not have: {:?}",
                tc.errors()
            );
        }
        // A trailing `\r` from a CRLF file is the one thing tolerated.
        let ws = Workspace::from_source("-- no prelude\r\nq = table \"s\" \"t\"\n");
        let tc = crate::check::check(&ws);
        assert!(
            tc.errors()
                .iter()
                .any(|e| e.diag.message.contains("unknown name `table`")),
            "CRLF must still opt out: {:?}",
            tc.errors()
        );
    }

    /// A save that changed no file invalidates nothing.
    ///
    /// The editor watched-files and save paths both call `reload_from_disk`,
    /// and their cost used to be the cost of reading the project: every loaded
    /// module, back from disk, to compare texts. A save now costs one `stat`
    /// per module, and a module that did not move keeps its memoized check and
    /// every root's compilation with it.
    #[test]
    fn a_reload_that_changes_nothing_keeps_every_compilation() {
        let dir = PathBuf::from("/tmp/cagara-stamps");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.cagara");
        let lib = dir.join("lib.cagara");
        std::fs::write(&lib, "value = 1\n").unwrap();
        let root = "import \"lib.cagara\"\nq = value\n";
        std::fs::write(&a, root).unwrap();
        let buffers = HashMap::from([(a.clone(), root.to_string())]);
        let mut ws = Workspace::open_with_buffers(&a, root.to_string(), &buffers);
        let _ = crate::compile_diagnostics(&ws);
        assert!(ws.compilation_diagnostics().is_some());
        ws.take_needs_publish();

        // Written again with the same bytes, which is what an editor's
        // format-on-save does when the file is already formatted.
        std::fs::write(&lib, "value = 1\n").unwrap();
        assert!(ws.reload_from_disk());
        assert!(
            ws.compilation_diagnostics().is_some(),
            "a save of unchanged text dropped the compilation"
        );
        assert!(
            ws.take_needs_publish().is_empty(),
            "an unchanged file asked for a republish"
        );

        // A file of the same length, written later, is a change.
        std::fs::write(&lib, "value = 2\n").unwrap();
        assert!(ws.reload_from_disk());
        assert_eq!(
            ws.modules[ws.module_for_path(&lib).unwrap()].text,
            "value = 2\n"
        );
        assert!(
            ws.compilation_diagnostics().is_none(),
            "an edited import left the root's compilation in place"
        );
        assert_eq!(
            ws.take_needs_publish(),
            vec![ws.root],
            "the root that reads the edited file must be republished"
        );
    }

    /// Opening a document adds a module; it does not recompile the others.
    ///
    /// The language server opened documents by rebuilding the graph around
    /// them, so the Nth tab cost the checks of all N and every open document's
    /// compilation was thrown away. Adding the buffer to the live database
    /// leaves the other roots exactly as they were.
    #[test]
    fn adding_a_buffer_keeps_the_other_roots_compiled() {
        let dir = PathBuf::from("/tmp/cagara-add-buffer");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.cagara");
        let b = dir.join("b.cagara");
        let lib = dir.join("lib.cagara");
        std::fs::write(&lib, "value = 1\n").unwrap();
        let a_src = "import \"lib.cagara\"\nqa = value\n";
        std::fs::write(&a, a_src).unwrap();
        let buffers = HashMap::from([(a.clone(), a_src.to_string())]);
        let mut ws = Workspace::open_with_buffers(&a, a_src.to_string(), &buffers);

        assert!(ws.set_root_path(&a));
        let _ = crate::compile_diagnostics(&ws);
        assert!(ws.compilation_diagnostics().is_some(), "A compiled");
        ws.take_needs_publish();

        // Opening b: a new module, and a new root, in the same database.
        assert!(ws.add_buffer(&b, "qb = 1 + 1\n".to_string()));

        assert!(ws.set_root_path(&a));
        assert!(
            ws.compilation_diagnostics().is_some(),
            "opening a second document dropped the first one's compilation"
        );
        assert_eq!(
            ws.take_needs_publish(),
            vec![ws.module_for_path(&b).unwrap()]
        );

        assert!(ws.set_root_path(&b));
        let _ = crate::compile_diagnostics(&ws);
        assert!(ws.compilation_diagnostics().is_some(), "B compiles");
        assert!(
            crate::check::check(&ws).errors().is_empty(),
            "{:?}",
            ws.diags
        );
    }

    /// Closing a document goes back to its file without a rebuild.
    #[test]
    fn closing_a_buffer_returns_to_the_file_on_disk() {
        let dir = PathBuf::from("/tmp/cagara-drop-buffer");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.cagara");
        std::fs::write(&a, "q = 1\n").unwrap();
        let buffers = HashMap::from([(a.clone(), "q = 1\n".to_string())]);
        let mut ws = Workspace::open_with_buffers(&a, "q = 1\n".to_string(), &buffers);
        let m = ws.module_for_path(&a).unwrap();

        // An unsaved edit, then the document closes.
        assert!(ws.add_buffer(&a, "q = 2\n".to_string()));
        assert_eq!(ws.modules[m].text, "q = 2\n");
        assert!(ws.drop_buffer(&a));
        assert_eq!(ws.modules[m].text, "q = 1\n", "the disk text is back");

        // And a file that never existed has nothing to go back to.
        let ghost = dir.join("ghost.cagara");
        assert!(ws.add_buffer(&ghost, "q = 3\n".to_string()));
        assert!(ws.drop_buffer(&ghost), "a buffer with no file just goes");
        // Its absence is not a reason to rebuild the graph on the next save.
        assert!(
            ws.reload_from_disk(),
            "a document closed without ever being saved made the graph unreadable"
        );
    }
}
