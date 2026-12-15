//! Module loading: the embedded prelude, the root file, and its imports.
//! Parsing goes through the salsa `parse_module` query.
//!
//! The module is split by responsibility: `load` reads sources, imports and
//! data files; `buffer` owns overlays and edit/publish lifecycle; `diag`
//! defines and renders diagnostics; `probe` answers column completion; and
//! `cache` reuses compile results across edits. This file keeps the shared
//! types and the `Workspace` state.

use crate::db::{DataFile, DataFiles, Database, DefInput, ModuleInput, SourceFile};
use crate::incremental::CachedCompilation;
use crate::lower::DataRef;
use cagara_syntax::ast::Module;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) use cagara_syntax::line_index::{line_at, line_starts};
pub(crate) use diag::make_diag_indexed;
pub use diag::{Diag, DiagKind, Severity, Suggestion, SuggestionEdit};

mod buffer;
mod cache;
mod diag;
mod load;
mod probe;

/// The prelude, as the checker sees it: one module, whatever the files.
///
/// The text and its file order live in `cagara_syntax::PRELUDE_SRC`, which is
/// also what the formatter and the tests read, so there is one list of prelude
/// files rather than one per crate.
pub const PRELUDE_SRC: &str = cagara_syntax::PRELUDE_SRC;

pub(crate) const PRELUDE_PATH: &str = "<prelude>";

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

#[cfg(test)]
mod tests;
