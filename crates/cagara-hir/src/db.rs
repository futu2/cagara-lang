#[salsa::db]
#[derive(Clone, Default)]
pub struct Database {
    storage: salsa::Storage<Self>,
}

#[salsa::db]
impl salsa::Database for Database {}

/// The parsed form of one definition, as a salsa input value.
///
/// The AST rather than its text, because a definition parsed on its own would
/// index its own slice of the file: every span-based consumer — diagnostics,
/// hover, goto, the typed tree — would have to add an offset back on. Loading
/// and parsing stay outside salsa, exactly as they already are for files, and
/// only the *check* becomes per definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefAst(pub cagara_syntax::ast::Def);

// SAFETY: a `Def` owns its data — names and literals are `String`s and spans
// are offsets into text the workspace keeps — so it carries no reference whose
// target a later revision could move.
unsafe impl salsa::SalsaValue for DefAst {}

/// Input: source file content, and the two facts parsing a data reader needs.
///
/// A `csv "ids.csv"` argument is a file, and turning it into literal rows
/// happens while the module is parsed: the checker then sees ordinary
/// `values` records, so the columns and their types are inferred exactly as
/// they are for rows written by hand. That makes the data files part of the
/// parse's inputs, which is what this pair is:
///
/// * `base` is the directory a relative reader path resolves against — the
///   importing file's own directory, the same rule `import` uses;
/// * `files` is the workspace's loaded data files, keyed by the path the
///   reader named, so a data edit re-parses exactly the modules that read it.
#[salsa::input]
pub struct SourceFile {
    #[returns(deref)]
    pub text: String,
    #[returns(ref)]
    pub base: std::path::PathBuf,
    pub files: DataFiles,
}

/// Input: one data file's content, as the loader read it.
///
/// The text is an input rather than something the parse query reads off disk
/// so that loading stays outside salsa (as it already is for imports) and a
/// data edit invalidates the parses that read this file and nothing else.
#[salsa::input]
pub struct DataFile {
    #[returns(ref)]
    pub text: String,
}

/// Input: every data file the workspace has loaded, and the ones it could not.
///
/// One shared input, not one per module: a reader call records the path it
/// names and the parse looks it up here, so the loader needs no pre-pass over
/// the syntax to decide what to read. A path that could not be read is kept
/// with its reason — the parse cannot perform I/O, and a diagnostic that says
/// "no such file" without the operating system's own words is a diagnostic
/// that cannot tell a missing directory from a permission problem.
#[salsa::input]
pub struct DataFiles {
    /// `(resolved path, content)`, sorted by path for a stable salsa value.
    #[returns(ref)]
    pub entries: Vec<(std::path::PathBuf, DataFile)>,
    /// `(resolved path, why it could not be read)`, sorted by path.
    #[returns(ref)]
    pub missing: Vec<(std::path::PathBuf, String)>,
}

impl DataFiles {
    /// The loaded file at `path`, if it is loaded.
    pub fn get(&self, db: &dyn salsa::Database, path: &std::path::Path) -> Option<DataFile> {
        self.entries(db)
            .iter()
            .find(|(loaded, _)| loaded == path)
            .map(|(_, file)| *file)
    }

    /// Why `path` could not be read, if the loader tried.
    pub fn why_missing<'a>(
        &self,
        db: &'a dyn salsa::Database,
        path: &std::path::Path,
    ) -> Option<&'a str> {
        self.missing(db)
            .iter()
            .find(|(missing, _)| missing == path)
            .map(|(_, reason)| reason.as_str())
    }
}

/// Input: one definition of a module.
///
/// Split out of the file so that checking is memoized per definition: an edit
/// inside one definition leaves every other `DefInput` alone, and with it every
/// check that never read the edited one.
#[salsa::input]
pub struct DefInput {
    /// The name this definition introduces.
    ///
    /// A field of its own, not a field of `def`, so that name resolution —
    /// which needs only names — stays valid across an edit to a body. Reading
    /// `def` would make the module's whole scope depend on every body.
    #[returns(ref)]
    pub name: String,
    #[returns(ref)]
    pub def: DefAst,
}

/// Input: one loaded module: its file, the modules its imports resolved to
/// (loading files is outside salsa), and its definitions.
///
/// Its exports and scope are the `module_own` / `module_scope` queries, and
/// each definition is checked by `def_check`, so an edit inside one definition
/// recomputes only what read it.
#[salsa::input]
pub struct ModuleInput {
    pub index: usize,
    #[returns(ref)]
    pub path: std::path::PathBuf,
    pub file: SourceFile,
    /// The prelude (`None` for the prelude itself).
    pub prelude: Option<ModuleInput>,
    /// `import "path" [as alias]`, in source order.
    #[returns(ref)]
    pub imports: Vec<(Option<String>, ModuleInput)>,
    /// The module's definitions, in source order (`parse_module(file)` has
    /// them too; these are the copies the per-definition checks read).
    #[returns(ref)]
    pub defs: Vec<DefInput>,
}
