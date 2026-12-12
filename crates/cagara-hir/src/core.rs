//! The checked layer's data-only kernel: where a node came from, the scalar
//! types and closed rows the checker produces, and the row operations the
//! stage constructors share.
//!
//! Everything here is plain owned data. There is no `Rc`, no closure, and —
//! deliberately — no dependency on the type checker's internal `Ty`: the
//! checked layer is the *result* of checking, so it must not read the
//! mutable machinery that produced it.

use crate::rules;
use crate::schema;
use cagara_syntax::ast::Span;
use std::collections::HashMap;

/// Where a checked node was written.
///
/// Every checked node carries its origin, and erasure stamps the `Rel` node it
/// produces with `Rel::At(origin)`, so a later phase can name the node that made
/// an operation invalid without re-deriving it from a span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    pub module: usize,
    pub span: Span,
}

impl Origin {
    pub fn new(module: usize, span: Span) -> Self {
        Origin { module, span }
    }
}

/// A scalar type as the checked layer sees it: the shape the checker proved,
/// without variables, rigid names, or pending constraints.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ScalarType {
    Int,
    Float,
    String,
    Bool,
    Date,
    Timestamp,
    /// A JSON value. The type is opaque: its shape is a run-time property, and
    /// the JSON-facing list functions are the only way this language inspects it.
    Json,
    /// `decimal p s`: an exact fixed-point number, `p` digits wide with `s` of
    /// them after the point. The parameters travel with the type so that a
    /// mismatch can say which of the two is wrong.
    Decimal {
        precision: u32,
        scale: u32,
    },
    Maybe(Box<ScalarType>),
    List(Box<ScalarType>),
    /// A type the checker reached the end of a query with still open, or one
    /// whose constructor it has no scalar spelling for. It unifies with
    /// nothing; a constructor that needs a definite type rejects it rather
    /// than guessing.
    Unknown,
}

impl ScalarType {
    /// A physical column cannot be polymorphic, including inside a list or maybe.
    pub(crate) fn is_concrete(&self) -> bool {
        match self {
            Self::Unknown => false,
            Self::List(inner) | Self::Maybe(inner) => inner.is_concrete(),
            _ => true,
        }
    }

    /// Is this type not known? Only meaningful to the constructors that
    /// cannot decide without one (`where` needs a bool, joins need rows).
    #[cfg(test)]
    pub(crate) fn is_unknown(&self) -> bool {
        matches!(self, ScalarType::Unknown)
    }

    /// Wrap in `maybe`. Idempotent, matching `ValueMap::AsNullable` in the
    /// checker and the `maybe (maybe t) = maybe t` law the language states.
    ///
    /// This is the shape `check::ty_to_scalar` calls when it reads a `maybe`
    /// out of a `Ty`, so the two agree on idempotence by construction.
    pub fn maybe(t: ScalarType) -> ScalarType {
        match t {
            t @ ScalarType::Maybe(_) => t,
            t => ScalarType::Maybe(Box::new(t)),
        }
    }

    /// Wrap in `maybe` (see [`ScalarType::maybe`]).
    pub fn nullable(self) -> ScalarType {
        ScalarType::maybe(self)
    }

    /// Is this type a `bool`?
    pub fn is_bool(&self) -> bool {
        matches!(self, ScalarType::Bool)
    }

    /// Is a value of this type usable as a **filter condition**?
    ///
    /// `bool` and `maybe bool`: SQL's `WHERE` already drops a NULL predicate, so
    /// a three-valued condition means exactly what the stage means — and a join
    /// predicate is the same kind of position: `NULL = anything` is never true,
    /// which is what joining on a nullable key wants. Every other consumer of a
    /// `bool` (`&&`, `ifThenElse`'s condition) still requires the non-null one.
    pub fn is_condition(&self) -> bool {
        match self {
            ScalarType::Bool => true,
            ScalarType::Maybe(t) => matches!(**t, ScalarType::Bool),
            _ => false,
        }
    }
}

impl std::fmt::Display for ScalarType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScalarType::Int => f.write_str("int"),
            ScalarType::Float => f.write_str("float"),
            ScalarType::Decimal { precision, scale } => {
                write!(f, "decimal {precision} {scale}")
            }
            ScalarType::String => f.write_str("string"),
            ScalarType::Bool => f.write_str("bool"),
            ScalarType::Date => f.write_str("date"),
            ScalarType::Timestamp => f.write_str("timestamp"),
            ScalarType::Json => f.write_str("json"),
            ScalarType::Unknown => f.write_str("?"),
            ScalarType::Maybe(t) => write!(f, "maybe {t}"),
            ScalarType::List(t) => write!(f, "list {t}"),
        }
    }
}

/// A query's output row: ordered `(column, type)` pairs.
///
/// Order is part of the type — `select` exposes its fields in the order they
/// were written, and a set operation compares rows positionally — so this is
/// a `Vec`, not a map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowType {
    pub columns: Vec<(String, ScalarType)>,
}

impl RowType {
    pub fn new(columns: Vec<(String, ScalarType)>) -> Self {
        RowType { columns }
    }

    /// A row from names only, with every type still open. Completing a
    /// partially known row — the `PROBE_FIELD` case, where only the names
    /// are known — needs this.
    pub fn unknown(columns: Vec<String>) -> Self {
        RowType {
            columns: columns
                .into_iter()
                .map(|n| (n, ScalarType::Unknown))
                .collect(),
        }
    }

    /// The columns in order.
    pub fn columns(&self) -> &[(String, ScalarType)] {
        &self.columns
    }

    /// The column names in order.
    pub fn names(&self) -> Vec<String> {
        self.columns.iter().map(|(n, _)| n.clone()).collect()
    }

    /// Does the row have a column of this name?
    pub fn has(&self, name: &str) -> bool {
        self.columns.iter().any(|(n, _)| n == name)
    }

    /// The type of `name`, if the row has it.
    pub fn get(&self, name: &str) -> Option<&ScalarType> {
        self.columns.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    /// Append a field (or replace it in place if the name is already there).
    pub fn with(mut self, name: impl Into<String>, ty: ScalarType) -> Self {
        let name = name.into();
        match self.columns.iter_mut().find(|(n, _)| *n == name) {
            Some((_, t)) => *t = ty,
            None => self.columns.push((name, ty)),
        }
        self
    }

    /// `omit "k"`: the row without column `k`.
    ///
    /// This is the row *former*, so a key the row does not have is a no-op:
    /// the rule that rejects a missing key lives in `schema::omit_columns`.
    /// Making this total is what lets the validator own that rule; do not read
    /// totality here as permission to omit an absent key.
    pub fn omit(&self, key: &str) -> RowType {
        RowType::new(
            self.columns
                .iter()
                .filter(|(n, _)| n != key)
                .cloned()
                .collect(),
        )
    }

    /// `requirePresent .k`: column `k` loses one layer of `maybe`, and every
    /// other column keeps its position and type.
    ///
    /// `None` when the row has no `k`, or when `k` is already non-null: both are
    /// the stage's own error, and the caller has the columns to name in the
    /// message. This is the *former*, so — like [`RowType::omit`] — it does not
    /// itself decide that a missing key is the program's mistake.
    pub fn present(&self, key: &str) -> Option<RowType> {
        let (_, ty) = self.get(key).map(|t| (key, t))?;
        let ScalarType::Maybe(inner) = ty else {
            return None;
        };
        let inner = (**inner).clone();
        Some(RowType::new(
            self.columns
                .iter()
                .map(|(n, t)| {
                    if n == key {
                        (n.clone(), inner.clone())
                    } else {
                        (n.clone(), t.clone())
                    }
                })
                .collect(),
        ))
    }

    /// `prefix "s"` / `suffix "s"`: every name gains `affix` in front
    /// (`prefix`) or at the end. Reuses the validator's rule, so the checked
    /// layer and `schema.rs` cannot drift apart.
    pub fn rename_all(&self, affix: &str, prefix: bool) -> RowType {
        let names = schema::rename_columns(&self.names(), affix, prefix);
        RowType::new(
            names
                .into_iter()
                .zip(self.columns.iter().map(|(_, t)| t.clone()))
                .collect(),
        )
    }

    /// The **join** row former: the left row's columns in place, then the
    /// right row's that the left does not have. **Left wins on collision.**
    ///
    /// This is `rules::join_columns`, the same rule `schema::finish_schema`
    /// applies to `Rel::Join` and the checker applies to `Cons::JoinOut`. Use
    /// it for joins and for row *extension*.
    ///
    /// Do **not** use this for `update`: that is [`RowType::overwrite`], whose
    /// collision rule is the opposite. The two differ by one word and both
    /// "work", which is exactly why they are separate functions.
    pub fn merge(&self, right: &RowType) -> RowType {
        let out = rules::join_columns(&self.columns, &right.columns);
        RowType::new(out)
    }

    /// The **overwrite** row former used by `update` and by the `merge ?r ?s`
    /// row term: the left row's field *positions* are kept, a collision takes
    /// the **right** type, and right-only fields are appended.
    ///
    /// This is the closed-schema counterpart of `check/reduce.rs::reduce_merge`.
    ///
    /// Contrast [`RowType::merge`], which is left-wins and belongs to joins.
    pub fn overwrite(&self, right: &RowType) -> RowType {
        let mut out = self.columns.clone();
        let mut positions = HashMap::with_capacity(out.len() + right.columns.len());
        for (index, (name, _)) in self.columns.iter().enumerate() {
            positions.entry(name.as_str()).or_insert(index);
        }
        for (n, t) in &right.columns {
            match positions.get(n.as_str()).copied() {
                // The position is the left row's; the type is the right's.
                Some(index) => out[index].1 = t.clone(),
                None => {
                    positions.insert(n.as_str(), out.len());
                    out.push((n.clone(), t.clone()));
                }
            }
        }
        RowType::new(out)
    }

    /// `mapValue (AsNullable)`: every field type wrapped in `maybe`.
    pub fn map_value_nullable(&self) -> RowType {
        RowType::new(
            self.columns
                .iter()
                .map(|(n, t)| (n.clone(), t.clone().nullable()))
                .collect(),
        )
    }

    /// The row ?a query exposes after a `select`/`agg`: exactly the listed
    /// fields, in the order they were written.
    ///
    /// This does not validate: it is the row *former*. Duplicate field names
    /// are rejected by the constructors that consume a field list, and a caller
    /// that has not validated must do so first.
    pub fn project(fields: &[(String, ScalarType)]) -> RowType {
        RowType::new(fields.to_vec())
    }
}

/// A checked-layer error, tied to where it was found.
///
/// `message` is the diagnostic the schema layer would have produced for the
/// same program; the constructors keep the wording so a user sees one
/// explanation, not two.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub message: String,
    /// What kind of mistake this is: the diagnostic's machine-readable identity,
    /// carried from the constructor that knew the category to the `Diag` it
    /// becomes. The message is only the wording.
    pub kind: crate::workspace::DiagKind,
    pub origin: Option<Origin>,
    pub def: Option<usize>,
    /// Who is at fault: the program, or this phase?
    ///
    /// The distinction matters at the production boundary
    /// (`compile::root_queries_checked`), which reports source elaboration
    /// failures at the compilation boundary:
    ///
    /// * [`Fault::Program`] — the program is malformed. `schema` would report
    ///   the same thing and the user should see that message. A `table` whose
    ///   defining definition declares no columns is an example: the query is
    ///   genuinely untypeable, and saying so is correct.
    /// * [`Fault::Compiler`] — the program is fine and this phase cannot build
    ///   it. That is a compiler capability gap, not a user mistake.
    ///
    /// Conflating the two is not academic. It is why `schema` could not simply
    /// be demoted: the elaborated path treats a column-less table as a *gap*
    /// while `schema` treats it as a *program* error, so with `schema` demoted
    /// to an assertion the compiler panicked on a program that deserves a plain
    /// diagnostic.
    pub fault: Fault,
}

/// Who is at fault for an [`Error`]. See its `fault` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The program is malformed; the message is for the user.
    Program,
    /// This phase cannot handle a well-typed program yet — a gap in what the
    /// compiler knows how to build. The message is written for whoever fixes the
    /// compiler, and renders as `internal error in …`, because a user cannot act
    /// on it and telling them otherwise would send them looking in the wrong place.
    Compiler,
    /// The program is fine and this phase is not broken: it is simply past a
    /// documented limit of the implementation — a chain of definitions deeper than
    /// `MAX_DEPTH`, an expansion larger than `MAX_WORK` (both in
    /// `normalize::budget`).
    ///
    /// A fourth case rather than folding these into [`Fault::Compiler`], because
    /// the two say opposite things to a reader. `Compiler` means "this is our
    /// bug, stop here"; a limit means "this is where we stop, and the way past it
    /// is to write the program differently". Rendering a documented limit as
    /// `internal error` — which is what happened before this variant existed — is
    /// the phrasing a user cannot act on, and it invites a bug report instead of
    /// an edit.
    Limit,
    /// Not a failure at all: the definition simply is not a query, so there is
    /// nothing here for the checked layer to build.
    ///
    /// A third case rather than overloading the two above, because the
    /// production boundary must treat it as *no verdict*: reporting it would
    /// invent an error for a scalar definition, and ignoring it silently would
    /// lose the distinction between "nothing to
    /// do" and "could not do it".
    NotAQuery,
}

impl Error {
    /// An error about the **program**: malformed, and the message is for the
    /// user. The default, because most constructor rejections are genuine rule
    /// violations — a column that is not grouped, set operands with different
    /// columns, an aggregate nested inside an aggregate.
    pub fn new(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
            kind: crate::workspace::DiagKind::Other,
            origin: None,
            def: None,
            fault: Fault::Program,
        }
    }

    /// An error whose kind the constructor knows.
    pub fn kinded(kind: crate::workspace::DiagKind, message: impl Into<String>) -> Self {
        Error {
            kind,
            ..Error::new(message)
        }
    }

    /// An error about a **documented limit** of this phase: the program is fine,
    /// the compiler is not broken, and the limit is where it stops.
    ///
    /// Distinct from [`Error::unsupported`] only in how it is *reported*: a limit
    /// is a real diagnostic a user can read and act on, so it must not carry the
    /// `internal error` prefix that a compiler gap earns.
    pub fn limit(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
            kind: crate::workspace::DiagKind::Limit,
            origin: None,
            def: None,
            fault: Fault::Limit,
        }
    }

    /// An error about **this phase**: the program is fine but this layer cannot
    /// build it. Used for missing capabilities,
    /// which the production boundary must not present as a user's mistake.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
            kind: crate::workspace::DiagKind::Other,
            origin: None,
            def: None,
            fault: Fault::Compiler,
        }
    }

    /// Point the error at an origin, unless it already has one (the innermost
    /// node is the one that failed).
    pub fn at(mut self, origin: Origin) -> Self {
        if self.origin.is_none() {
            self.origin = Some(origin);
        }
        self
    }

    /// Where this error is, when it has a location.
    pub(crate) fn origin(&self) -> Option<Origin> {
        self.origin
    }

    /// Replace the location, for a failure raised while a prelude definition was
    /// being reduced. The node's own origin stays what it was — it is part of the
    /// relation's identity — but the reader can only edit the call.
    pub(crate) fn rebased(mut self, origin: Origin) -> Self {
        self.origin = Some(origin);
        self
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int_row(names: &[&str]) -> RowType {
        RowType::new(
            names
                .iter()
                .map(|n| (n.to_string(), ScalarType::Int))
                .collect(),
        )
    }

    #[test]
    fn origin_is_copy_eq_and_carries_module_and_span() {
        let o = Origin::new(2, Span { start: 5, end: 9 });
        let copy = o;
        assert_eq!(o, copy);
        assert_eq!(o.module, 2);
        assert_eq!((o.span.start, o.span.end), (5, 9));
        assert_ne!(o, Origin::new(3, Span { start: 5, end: 9 }));
    }

    #[test]
    fn scalar_types_print_the_way_signatures_spell_them() {
        assert_eq!(ScalarType::Int.to_string(), "int");
        assert_eq!(
            ScalarType::Maybe(Box::new(ScalarType::Int)).to_string(),
            "maybe int"
        );
        assert_eq!(
            ScalarType::List(Box::new(ScalarType::String)).to_string(),
            "list string"
        );
        assert_eq!(ScalarType::Unknown.to_string(), "?");
    }

    #[test]
    fn nullable_is_idempotent_like_map_value_as_nullable() {
        let t = ScalarType::Int.nullable();
        assert_eq!(t, ScalarType::Maybe(Box::new(ScalarType::Int)));
        assert_eq!(t.clone().nullable(), t);
    }

    #[test]
    fn only_bool_is_a_condition() {
        assert!(ScalarType::Bool.is_bool());
        assert!(!ScalarType::Maybe(Box::new(ScalarType::Bool)).is_bool());
        assert!(ScalarType::Bool.is_condition());
        assert!(ScalarType::Maybe(Box::new(ScalarType::Bool)).is_condition());
        assert!(!ScalarType::Int.is_bool());
    }

    #[test]
    fn merge_keeps_left_positions_renames_collisions_and_appends_right_fields() {
        let left = RowType::new(vec![
            ("id".into(), ScalarType::Int),
            ("name".into(), ScalarType::String),
        ]);
        let right = RowType::new(vec![
            ("name".into(), ScalarType::Bool),
            ("age".into(), ScalarType::Int),
        ]);
        let merged = left.merge(&right);
        assert_eq!(
            merged.names(),
            vec![
                "id".to_string(),
                "name".to_string(),
                "right_name".to_string(),
                "age".to_string()
            ]
        );
        // A collision is renamed, not dropped: the left keeps its name and the
        // right keeps its value under `right_<name>`.
        assert_eq!(merged.get("right_name"), Some(&ScalarType::Bool));
        // Left keeps its position and its type on a collision.
        assert_eq!(merged.get("name"), Some(&ScalarType::String));
    }

    #[test]
    fn omit_drops_a_column_and_keeps_the_rest_in_order() {
        let row = int_row(&["a", "b", "c"]);
        assert_eq!(
            row.omit("b").names(),
            vec!["a".to_string(), "c".to_string()]
        );
        assert_eq!(row.omit("zzz"), row);
    }

    #[test]
    fn rename_all_matches_the_schema_rule() {
        let row = int_row(&["a", "b"]);
        assert_eq!(
            row.rename_all("u_", true).names(),
            vec!["u_a".to_string(), "u_b".to_string()]
        );
        assert_eq!(
            row.rename_all("_v2", false).names(),
            vec!["a_v2".to_string(), "b_v2".to_string()]
        );
        assert_eq!(
            row.rename_all("u_", true).get("u_a"),
            Some(&ScalarType::Int)
        );
    }

    #[test]
    fn map_value_nullable_wraps_every_field_once() {
        let row = RowType::new(vec![
            ("a".into(), ScalarType::Int),
            ("b".into(), ScalarType::Maybe(Box::new(ScalarType::String))),
        ]);
        let mapped = row.map_value_nullable();
        assert_eq!(
            mapped.get("a"),
            Some(&ScalarType::Maybe(Box::new(ScalarType::Int)))
        );
        // Already nullable: `maybe (maybe t) = maybe t`.
        assert_eq!(
            mapped.get("b"),
            Some(&ScalarType::Maybe(Box::new(ScalarType::String)))
        );
    }

    #[test]
    fn unknown_rows_carry_names_only() {
        let row = RowType::unknown(vec!["a".into(), "b".into()]);
        assert_eq!(row.names(), vec!["a".to_string(), "b".to_string()]);
        assert!(row.get("a").unwrap().is_unknown());
    }

    #[test]
    fn an_error_keeps_its_first_origin() {
        let e = Error::new("boom")
            .at(Origin::new(1, Span { start: 1, end: 2 }))
            .at(Origin::new(9, Span { start: 30, end: 40 }));
        assert_eq!(e.origin, Some(Origin::new(1, Span { start: 1, end: 2 })));
    }
}
