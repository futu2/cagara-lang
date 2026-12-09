//! Salsa queries from source text to the owned AST.
//!
//! Parsing is memoized per `SourceFile`: editing one file re-parses only that
//! file, and an unchanged AST backdates so downstream queries are reused.
//!
//! # Data readers
//!
//! A call to `csv`, `json`, `toml` or `yaml` with one string literal —
//! `values (csv "ids.csv")` — is a **data reader**: the named file is read at
//! compile time and the call is replaced by the list of records its rows spell.
//! The replacement happens here, before anything else sees the module, so the
//! checker infers the rows' columns and types exactly as it does for a literal
//! `values` table: there is no second type system and no annotation to keep in
//! step.
//!
//! The file's text is a salsa input ([`DataFile`]) and the parse reads it
//! through `data_table`, so a data edit invalidates exactly the parses that
//! read that file. Reading from disk stays outside salsa, where loading imports
//! already is.
//!
//! A synthesized node carries the span of the call it replaces. Diagnostics
//! from the rows — a column that cannot be written, an empty list — therefore
//! point at `csv "ids.csv"` rather than at a line of the data file, which is
//! deliberate: the source is what a reader can edit, and the message names the
//! file, row and column.

use crate::db::{DataFile, DataFiles, SourceFile};
use cagara_data::{Cell, Format, Table};
use cagara_syntax::ast::{self, Expr, ExprKind, Lit, Module, Span};
use cagara_syntax::ParseError;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Parsed and lowered module plus recovered syntax errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedModule {
    pub module: Module,
    pub errors: Vec<ParseError>,
    /// Problems with a data reader, at the call that named it.
    ///
    /// Rendered with the file's parse diagnostics but not as syntax errors: the
    /// text is well formed, and the file the call names is the subject.
    pub data_errors: Vec<(Span, String)>,
    /// Every reader call in source order, loaded or not. The workspace uses
    /// this to load the files and to notice one it could not load.
    pub data_refs: Vec<DataRef>,
    /// The resolved paths whose rows were read into this parse, deduplicated
    /// and in source order.
    pub data_used: Vec<PathBuf>,
}

/// One reader call: what it was called, what it named, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DataRef {
    pub format: Format,
    /// The path as written.
    pub raw: String,
    /// The path resolved against the source file's directory.
    pub path: PathBuf,
    pub span: Span,
}

/// The rows of one data file in one format.
///
/// A salsa query so that the file is parsed once per (content, format), not once
/// per module that names it or once per keystroke in that module.
#[salsa::tracked(returns(ref))]
pub(crate) fn data_table(
    db: &dyn salsa::Database,
    file: DataFile,
    format: u8,
) -> Result<Table, String> {
    let Some(format) = Format::from_index(format) else {
        return Err("internal: unknown data format".to_string());
    };
    cagara_data::parse(format, file.text(db)).map_err(|error| error.message().to_string())
}

/// Parse and lower one file (memoized).
#[salsa::tracked(returns(ref))]
pub(crate) fn parse_module(db: &dyn salsa::Database, file: SourceFile) -> ParsedModule {
    let (module, errors) = ast::lower_source(file.text(db));
    let expansion = expand(db, file.base(db), *file.files(db), module);
    ParsedModule {
        module: expansion.module,
        errors,
        data_errors: expansion.errors,
        data_refs: expansion.refs,
        data_used: expansion.used,
    }
}

struct Expansion {
    module: Module,
    errors: Vec<(Span, String)>,
    refs: Vec<DataRef>,
    used: Vec<PathBuf>,
}

/// Replace every data reader call in `module` with the rows it names.
fn expand(
    db: &dyn salsa::Database,
    base: &Path,
    files: DataFiles,
    mut module: Module,
) -> Expansion {
    let shadowed: HashSet<String> = module.defs.iter().map(|def| def.name.clone()).collect();
    let mut expander = Expander::new(db, base, files, shadowed, max_id(&module) + 1);
    for def in &mut module.defs {
        expander.expr(&mut def.body);
    }
    Expansion {
        module,
        errors: expander.errors,
        refs: expander.refs,
        used: expander.used,
    }
}

/// One more than the largest `ExprId` in `module`.
///
/// The parser numbers expressions from zero in source order. Synthesized nodes
/// take numbers above every existing one, so the expanded tree's ids stay
/// unique per module, which is what every id-keyed lookup assumes.
fn max_id(module: &Module) -> u32 {
    let mut max = 0;
    let mut stack: Vec<&Expr> = module.defs.iter().map(|def| &def.body).collect();
    while let Some(expr) = stack.pop() {
        max = max.max(expr.id);
        stack.extend(crate::check::child_exprs(expr));
    }
    max
}

struct Expander<'a> {
    db: &'a dyn salsa::Database,
    base: &'a Path,
    files: DataFiles,
    /// Names the module defines itself. A reader name a module defines is the
    /// module's own function, not the reader: defining a name is shadowing it,
    /// here as everywhere else.
    shadowed: HashSet<String>,
    next: u32,
    errors: Vec<(Span, String)>,
    refs: Vec<DataRef>,
    used: Vec<PathBuf>,
}

impl<'a> Expander<'a> {
    fn new(
        db: &'a dyn salsa::Database,
        base: &'a Path,
        files: DataFiles,
        shadowed: HashSet<String>,
        next: u32,
    ) -> Self {
        Expander {
            db,
            base,
            files,
            shadowed,
            next,
            errors: Vec::new(),
            refs: Vec::new(),
            used: Vec::new(),
        }
    }

    fn node(&mut self, kind: ExprKind, span: Span) -> Expr {
        let id = self.next;
        self.next = self.next.checked_add(1).expect("expression id exhausted");
        Expr { id, span, kind }
    }

    /// Expand children first, then this node: a reader can be nested anywhere
    /// an expression can.
    fn expr(&mut self, expr: &mut Expr) {
        match &mut expr.kind {
            ExprKind::App(head, args) => {
                self.expr(head);
                for arg in args.iter_mut() {
                    self.expr(arg);
                }
            }
            ExprKind::Ascribe { expr, .. } => self.expr(expr),
            ExprKind::Lambda(_, body) => self.expr(body),
            ExprKind::Record(fields) => {
                for (_, value) in fields {
                    self.expr(value);
                }
            }
            ExprKind::List(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            ExprKind::Case(arms) => {
                for (condition, value) in arms {
                    self.expr(condition);
                    self.expr(value);
                }
            }
            ExprKind::Proj(base, _) => self.expr(base),
            ExprKind::Name(_)
            | ExprKind::Lit(_)
            | ExprKind::Field(..)
            | ExprKind::Sql(_)
            | ExprKind::Primitive(_)
            | ExprKind::Error => {}
        }
        if let Some((format, raw)) = self.reader(expr) {
            self.replace(expr, format, raw);
        }
    }

    /// `csv "path"` and its siblings, when the name is not the module's own.
    fn reader(&self, expr: &Expr) -> Option<(Format, String)> {
        let ExprKind::App(head, args) = &expr.kind else {
            return None;
        };
        let ExprKind::Name(name) = &head.kind else {
            return None;
        };
        if self.shadowed.contains(name) {
            return None;
        }
        let format = Format::reader(name)?;
        let [arg] = args.as_ref() else {
            return None;
        };
        let ExprKind::Lit(Lit::Str(raw)) = &arg.kind else {
            return None;
        };
        Some((format, raw.clone()))
    }

    fn replace(&mut self, expr: &mut Expr, format: Format, raw: String) {
        let span = expr.span;
        let id = expr.id;
        let path = resolve(self.base, &raw);
        self.refs.push(DataRef {
            format,
            raw: raw.clone(),
            path: path.clone(),
            span,
        });
        let table = match self.files.get(self.db, &path) {
            Some(file) => match data_table(self.db, file, format.index()) {
                Ok(table) => {
                    if !self.used.contains(&path) {
                        self.used.push(path.clone());
                    }
                    table.clone()
                }
                Err(message) => {
                    self.errors.push((
                        span,
                        format!(
                            "the {} data file `{raw}`{}: {message}",
                            format.name(),
                            resolved(&raw, &path)
                        ),
                    ));
                    Table::default()
                }
            },
            None => {
                let reason = self
                    .files
                    .why_missing(self.db, &path)
                    .map(str::to_string)
                    .unwrap_or_else(|| "it was not loaded".to_string());
                self.errors.push((
                    span,
                    format!(
                        "cannot read {} data file `{raw}`{}: {reason}",
                        format.name(),
                        resolved(&raw, &path)
                    ),
                ));
                Table::default()
            }
        };
        // The replacement keeps the call's own id and span: the list is what
        // the call *means*, and the checker's facts for that node belong there.
        let kind = match self.table_expr(&table, span) {
            Ok(rows) => ExprKind::List(rows),
            Err(message) => {
                self.errors.push((
                    span,
                    format!(
                        "the {} data file `{raw}`{}: {message}",
                        format.name(),
                        resolved(&raw, &path)
                    ),
                ));
                ExprKind::List(Vec::new())
            }
        };
        *expr = Expr { id, span, kind };
    }

    /// The list of records a table spells.
    fn table_expr(&mut self, table: &Table, span: Span) -> Result<Vec<Expr>, String> {
        for column in &table.columns {
            if !is_column_name(column) {
                return Err(format!(
                    "the column `{column}` is not a name a record can use; rename it to start \
                     with a letter or `_` and contain only letters, digits and `_`"
                ));
            }
        }
        // Whether a column has a NULL anywhere decides whether its other values
        // are written `just x`. It is the language's one way to spell a
        // nullable column, and the whole table is known here, so it is decided
        // once instead of per row.
        let nullable: Vec<bool> = (0..table.columns.len())
            .map(|index| {
                table
                    .rows
                    .iter()
                    .any(|row| row.get(index).is_some_and(Cell::is_null))
            })
            .collect();
        let mut records = Vec::with_capacity(table.rows.len());
        for (row_index, row) in table.rows.iter().enumerate() {
            let mut fields = Vec::with_capacity(table.columns.len());
            for (index, column) in table.columns.iter().enumerate() {
                let cell = row.get(index).cloned().unwrap_or(Cell::Null);
                let value = self.cell(&cell, span, nullable[index], row_index + 1, column)?;
                fields.push((column.clone(), value));
            }
            records.push(self.node(ExprKind::Record(fields), span));
        }
        Ok(records)
    }

    /// One cell as an expression, `just`-wrapped when its column is nullable.
    fn cell(
        &mut self,
        cell: &Cell,
        span: Span,
        nullable: bool,
        row: usize,
        column: &str,
    ) -> Result<Expr, String> {
        let inner = match cell {
            Cell::Null => return Ok(self.node(ExprKind::Lit(Lit::Null), span)),
            Cell::Bool(value) => self.node(ExprKind::Lit(Lit::Bool(*value)), span),
            Cell::Int(value) => self.node(ExprKind::Lit(Lit::Int(*value)), span),
            Cell::Float(text) => self.node(ExprKind::Lit(Lit::Float(text.clone())), span),
            Cell::Str(text) => self.node(ExprKind::Lit(Lit::Str(text.clone())), span),
            Cell::List(items) => {
                if items.is_empty() {
                    return Err(format!(
                        "row {row}, column `{column}`: an empty list has no element type; \
                         write a row with one element in it"
                    ));
                }
                let nullable = items.iter().any(Cell::is_null);
                let mut elements = Vec::with_capacity(items.len());
                for item in items {
                    elements.push(self.cell(item, span, nullable, row, column)?);
                }
                self.node(ExprKind::List(elements), span)
            }
        };
        if !nullable {
            return Ok(inner);
        }
        let head = self.node(ExprKind::Name("just".to_string()), span);
        Ok(self.node(
            ExprKind::App(Box::new(head), vec![inner].into_boxed_slice()),
            span,
        ))
    }
}

/// A reader path, resolved against the source file's directory.
///
/// Lexical rather than `canonicalize`: a path that does not exist yet still has
/// to resolve to the same key every time, and a symlinked directory should not
/// make one file two.
pub(crate) fn resolve(base: &Path, raw: &str) -> PathBuf {
    lexical(base.join(raw))
}

fn lexical(path: PathBuf) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !path.is_absolute() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `` (resolved to `…`) `` when the written path is not the resolved one.
fn resolved(raw: &str, path: &Path) -> String {
    if Path::new(raw) == path {
        String::new()
    } else {
        format!(" (resolved to `{}`)", path.display())
    }
}

/// Can this header be a record field name?
///
/// The lexer's `Ident` rule, near enough: a letter or `_`, then letters,
/// digits and `_`. Reserved words are fine — a record field may be named
/// `case` — so this deliberately does not consult the token table.
fn is_column_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{DataFiles, Database, SourceFile};
    use salsa::Setter;

    fn parse(text: &str) -> ParsedModule {
        let db = Database::default();
        let files = DataFiles::new(&db, Vec::new(), Vec::new());
        let file = SourceFile::new(&db, text.to_string(), PathBuf::from("."), files);
        parse_module(&db, file).clone()
    }

    #[test]
    fn edit_reparses_changed_file() {
        let mut db = Database::default();
        let files = DataFiles::new(&db, Vec::new(), Vec::new());
        let file = SourceFile::new(&db, "x = 1\n".to_string(), PathBuf::from("."), files);
        assert_eq!(parse_module(&db, file).module.defs.len(), 1);
        file.set_text(&mut db).to("x = 1\ny = 2\n".to_string());
        assert_eq!(parse_module(&db, file).module.defs.len(), 2);
    }

    #[test]
    fn a_reader_call_is_recorded_even_when_the_file_is_missing() {
        let parsed = parse("q = values (csv \"data/ids.csv\")\n");
        assert_eq!(parsed.data_refs.len(), 1);
        assert_eq!(parsed.data_refs[0].format, Format::Csv);
        assert_eq!(parsed.data_refs[0].path, PathBuf::from("data/ids.csv"));
        assert_eq!(parsed.data_errors.len(), 1);
        assert!(parsed.data_errors[0].1.contains("ids.csv"));
        assert!(parsed.data_used.is_empty());
    }

    #[test]
    fn a_module_definition_shadows_the_reader_name() {
        let parsed = parse("csv = x => x\nq = csv \"not-a-file\"\n");
        assert!(parsed.data_refs.is_empty());
        assert!(parsed.data_errors.is_empty());
    }

    #[test]
    fn a_relative_path_is_resolved_against_the_base() {
        assert_eq!(
            resolve(Path::new("/work/src"), "../data/ids.csv"),
            PathBuf::from("/work/data/ids.csv")
        );
        assert_eq!(
            resolve(Path::new("/work/src"), "./ids.csv"),
            PathBuf::from("/work/src/ids.csv")
        );
    }

    #[test]
    fn a_column_name_is_an_identifier() {
        assert!(is_column_name("cino"));
        assert!(is_column_name("_x1"));
        assert!(is_column_name("case"));
        assert!(!is_column_name("1x"));
        assert!(!is_column_name("a b"));
        assert!(!is_column_name(""));
    }
}
