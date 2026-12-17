//! The typed relational arena: the one place relational validity lives.
//!
//! Every query the compiler builds is a graph of [`RelNode`]s. A node is built
//! by the operation it is — a table, a stage, a join, a set — and its
//! constructor *is* that operation's rule: a filter takes a boolean predicate
//! over the input's columns, a projection computes its output row from the
//! fields it was given, a join wraps the nullable side's types, a set operation
//! requires equal rows.
//!
//! # Why an arena and not a tree
//!
//! A pipeline is a chain, not a nesting: `users & where p & select f` nests the
//! *applications*, but the three stages are three separate operations, each
//! consuming the previous one's output. As a graph the chain is the children
//! (`inputs`), and a consumer reads the query by following them without
//! reconstructing anything. A query definition used twice is normalized once per
//! use — the checker recorded two sites — and both uses name nodes in the same
//! arena, so nothing has to copy a sub-graph into its caller.
//!
//! # What a node records and what it does not
//!
//! * its **kind** — the operation, not the spelling;
//! * its **site** — the node that applied it, stable across inlining, so a stage
//!   keeps the identity the checker gave it;
//! * its **origin** — where it was written, so a diagnostic names the stage;
//! * its **children**, in operand order (the piped input last, as the prelude
//!   declares it);
//! * its **row**, computed by the constructor — never recovered from a type
//!   after the fact;
//! * its **payload** — the expressions it owns; there is exactly one payload
//!   shape per operation, chosen by the constructor, so a node cannot carry a
//!   payload its kind does not mean.
//!
//! It does not record a type. Erasure ([`CompiledQuery::erase`]) walks the graph
//! structurally and emits [`crate::ir::Rel`], which is what the SQL backend
//! sees; nothing downstream can re-type-check it.
//!
//! # Payment for a node
//!
//! The arena does not track cost; the normalizer does. It charges for its work
//! as it reduces ([`super::budget`]), before it applies the constructor that
//! builds a node, and each normalization attempt owns its arena. A refused
//! normalization therefore throws its arena away whole instead of returning a
//! prefix of one.
//!
//! Erasure charges too. The arena is a graph, so a value used twice is one
//! node, but `Rel` is a tree: erasing that value twice copies its whole
//! subtree. A chain of `dup = x => x & union x` therefore doubles the erased
//! tree at every level while reduction stays linear. [`CompiledQuery::erase`]
//! counts every node it emits against [`super::budget::MAX_WORK`], the same
//! bound reduction uses, so the shape is refused as a documented limit before
//! it becomes megabytes of SQL.

use crate::check::NodeRef;
use crate::checked::CheckedExpr;
use crate::core::{Error, Origin, RowType, ScalarType};
use crate::ir::{JoinKind, SetKind};
use crate::rules::Place;

use super::budget::MAX_WORK;

/// A handle to one node of a [`Builder`].
///
/// Opaque on purpose: it is an index into one arena, and the only way to get
/// one is from a constructor of that arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct NodeId(u32);

impl NodeId {
    fn at(index: usize) -> Self {
        NodeId(u32::try_from(index).expect("a query has fewer than 2^32 nodes"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// The operation a node applied.
///
/// `Prefix` and `Suffix` are separate variants because their payloads differ;
/// both erase to the same rename, and nothing downstream reads which spelling
/// was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum QueryNodeKind {
    Table,
    Values,
    Prefix,
    Suffix,
    Omit,
    /// `requirePresent .k`. It has no IR node of its own — it *is* a `WHERE k IS
    /// NOT NULL` plus a refined row — so it lowers to the `Where` node
    /// `keep_row` builds.
    Present,
    /// `rename "to" "from"`. It has no IR node of its own: it desugars to an
    /// `Update` of one field and an `Omit` of the old name, which is exactly what
    /// the two stages mean and what the SQL already knows how to emit.
    Rename,
    Where,
    Unnest,
    Select,
    Update,
    Agg,
    Order,
    Limit,
    Offset,
    Distinct,
    Join(JoinKind),
    Set(SetKind),
    /// `markExists q on`: the input row plus an `exists` column.
    MarkExists,
}

/// What a node owns besides its children.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Payload {
    /// A table: a leaf named in the catalog.
    Table {
        schema: String,
        name: String,
        columns: Vec<String>,
    },
    /// `values` rows: literal data in source order, with the output row the
    /// checker closed for the call.
    Rows(Vec<Vec<CheckedExpr>>),
    /// `where pred`.
    Predicate(CheckedExpr),
    /// `unnest xs`: the list expression a row is expanded by.
    Unnest(CheckedExpr),
    /// `select`/`update`/`agg` fields, in source order.
    Fields(Vec<(String, CheckedExpr)>),
    /// A join predicate, plus the fields a `joinspec` takes from the right
    /// side (empty when the predicate is all the join was given).
    On(CheckedExpr),
    /// `order` keys, in source order.
    Keys(Vec<(CheckedExpr, bool)>),
    /// `prefix "s"` / `suffix "s"`.
    Affix { affix: String, prefix: bool },
    /// `omit "k"`.
    Key(String),
    /// `limit n` / `offset n`.
    Count(i64),
    /// A join's `on`, and `markExists`'s predicate: the same shape, over the
    /// left and right rows.
    /// A set operation and a distinct carry no payload.
    None,
}

/// One node of the arena.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RelNode {
    pub(crate) kind: QueryNodeKind,
    pub(crate) site: NodeRef,
    pub(crate) origin: Origin,
    pub(crate) inputs: Vec<NodeId>,
    pub(crate) row: RowType,
    pub(crate) payload: Payload,
}

/// A query being built: the nodes, and nothing else.
///
/// There is no way to make a [`CompiledQuery`] except [`Builder::finish`], which
/// takes the root the definition normalized to, so a finished query has at least
/// one node and a real root. Cost is not tracked here: the normalizer charges
/// for its work as it reduces ([`super::budget`]), before it applies the
/// constructor that builds a node.
#[derive(Debug)]
pub(crate) struct Builder {
    nodes: Vec<RelNode>,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Builder { nodes: Vec::new() }
    }

    pub(crate) fn node(&self, id: NodeId) -> &RelNode {
        &self.nodes[id.index()]
    }

    fn push(&mut self, node: RelNode) -> NodeId {
        let id = NodeId::at(self.nodes.len());
        self.nodes.push(node);
        id
    }

    /// A **leaf**: a table, with its columns known.
    ///
    /// `None` for the columns is rejected here and now. The checker gives a
    /// table definition its column list from its signature, so a table whose
    /// columns are not known is a program error rather than a stage that could
    /// be deferred — and every later stage over it would have to guess.
    pub(crate) fn table(
        &mut self,
        site: NodeRef,
        origin: Origin,
        schema: impl Into<String>,
        name: impl Into<String>,
        columns: Option<Vec<(String, ScalarType)>>,
    ) -> Result<NodeId, Error> {
        let schema = schema.into();
        let name = name.into();
        let Some(row) = columns else {
            return Err(Error::kinded(
                crate::workspace::DiagKind::UnknownColumn,
                crate::schema::unknown_table_columns(&schema, &name),
            )
            .at(origin));
        };
        if let Some((field, _)) = row.iter().find(|(_, ty)| !ty.is_concrete()) {
            return Err(Error::new(format!(
                "column `{field}` of table `{name}` needs a concrete SQL value type"
            ))
            .at(origin));
        }
        let row = RowType::new(row);
        let names = row.names();
        Ok(self.push(RelNode {
            kind: QueryNodeKind::Table,
            site,
            origin,
            inputs: Vec::new(),
            row,
            payload: Payload::Table {
                schema,
                name,
                columns: names,
            },
        }))
    }

    /// A **leaf** made of literal rows: `values [{…}, {…}]`.
    ///
    /// The row is the checker's, so a column's type and name come from the
    /// expression's type rather than from the first row. That matters for an
    /// empty list and for a `nothing`-only column, where the values alone say
    /// nothing about the type. Every field must be a constant: a values table
    /// is data, not a stage, so it cannot read a column.
    pub(crate) fn values(
        &mut self,
        site: NodeRef,
        origin: Origin,
        columns: Option<Vec<(String, ScalarType)>>,
        rows: Vec<Vec<CheckedExpr>>,
    ) -> Result<NodeId, Error> {
        let Some(row) = columns else {
            return Err(Error::new(
                "the columns of a `values` table are unknown; give its definition a closed \
                 type, e.g. `t : query { id = int } = values [{ id = 1 }]`",
            )
            .at(origin));
        };
        if let Some((field, _)) = row.iter().find(|(_, ty)| !ty.is_concrete()) {
            return Err(Error::new(format!(
                "column `{field}` of a `values` table needs a concrete SQL value type; if every \
                 row holds `nothing`, give the definition a closed type, e.g. \
                 `t : query {{ {field} = maybe string }} = …`"
            ))
            .at(origin));
        }
        let row = RowType::new(row);
        let names = row.names();
        for values in &rows {
            if values.len() != names.len() {
                return Err(Error::new(format!(
                    "a `values` row has {} fields but the table has {} columns",
                    values.len(),
                    names.len()
                ))
                .at(origin));
            }
            for value in values {
                if value.phase() != crate::ir::Phase::Const {
                    return Err(Error::new(
                        "a `values` field must be a constant; it cannot read a column or call \
                         an aggregate",
                    )
                    .at(value.origin()));
                }
            }
        }
        Ok(self.push(RelNode {
            kind: QueryNodeKind::Values,
            site,
            origin,
            inputs: Vec::new(),
            row,
            payload: Payload::Rows(rows),
        }))
    }

    /// A **row rewrite**: `prefix`, `suffix`, `omit`.
    ///
    /// The output row is the operation's own rule applied to the input row, so
    /// it is computed here, once. A rewrite that cannot apply — no such
    /// column — is refused with the program's wording.
    pub(crate) fn rewrite(
        &mut self,
        site: NodeRef,
        origin: Origin,
        input: NodeId,
        rewrite: Rewrite,
    ) -> Result<NodeId, Error> {
        let input_row = self.node(input).row.clone();
        let (kind, payload, row) = match rewrite {
            Rewrite::Rename { affix, prefix } => {
                let row = input_row.rename_all(&affix, prefix);
                let kind = if prefix {
                    QueryNodeKind::Prefix
                } else {
                    QueryNodeKind::Suffix
                };
                (kind, Payload::Affix { affix, prefix }, row)
            }
            Rewrite::Omit(key) => {
                if !input_row.has(&key) {
                    let avail = input_row.names().join(", ");
                    return Err(Error::kinded(
                        crate::workspace::DiagKind::UnknownColumn,
                        format!("no column `{key}`; available: {avail}"),
                    )
                    .at(origin));
                }
                let row = input_row.omit(&key);
                (QueryNodeKind::Omit, Payload::Key(key), row)
            }
        };
        Ok(self.push(RelNode {
            kind,
            site,
            origin,
            inputs: vec![input],
            row,
            payload,
        }))
    }

    /// A stage that **keeps its input's row**: `where`, `order`, `limit`,
    /// `offset`, `distinct`.
    ///
    /// Keeping the row is the whole content of the rule for these stages, so
    /// this is the one place a row is derived by identity rather than by an
    /// operation.
    pub(crate) fn keep_row(
        &mut self,
        site: NodeRef,
        origin: Origin,
        input: NodeId,
        kept: Kept,
    ) -> Result<NodeId, Error> {
        let row = self.node(input).row.clone();
        let (kind, payload, row) = match kept {
            Kept::Filter(pred) => {
                crate::checked::place(Place::Where, &pred, origin)?;
                // A predicate whose type is still open was **deferred to the
                // definition's users**, and every one of them has been checked:
                // `where`'s two signatures differ only in the nullability of the
                // predicate's value type, so leaving the choice open leaves the
                // definition polymorphic in it —
                //
                //     f = n => n & where (.ok)
                //     f : query { ok = ?a | ?b } -> query { ok = ?a | ?b }
                //
                // and each use instantiates `?a` to `bool` or `maybe bool`, which is
                // exactly the constraint the overload set imposes. Checking the
                // un-instantiated variable here would reject a program the checker
                // accepted, and — because the fact is read from the *definition's*
                // tree — report it against a node whose type the use site has since
                // resolved. A predicate whose type is known is still checked.
                let ty = pred.ty();
                if !ty.is_condition() && !matches!(ty, ScalarType::Unknown) {
                    return Err(Error::kinded(
                        crate::workspace::DiagKind::NotACondition,
                        format!("a `where` predicate must be bool or maybe bool, found {ty}"),
                    )
                    .at(origin));
                }
                crate::checked::refs_columns(&pred, &row, "where", origin)?;
                (QueryNodeKind::Where, Payload::Predicate(pred), row.clone())
            }
            Kept::Present(column) => {
                let ScalarType::Maybe(_) = column.ty().clone() else {
                    return Err(Error::kinded(
                        crate::workspace::DiagKind::TypeMismatch,
                        format!(
                            "`requirePresent` needs a nullable column, and this one is {}",
                            column.ty()
                        ),
                    )
                    .at(origin));
                };
                // The row rule is `RowType::present`, which is the same former
                // the checker's reducer computes — so a column the checker
                // refined is a column the SQL keeps, under the same name.
                let Some(refined) = row.present(column.column_name().ok_or_else(|| {
                    Error::new("`requirePresent` needs a direct column").at(origin)
                })?) else {
                    return Err(Error::kinded(
                        crate::workspace::DiagKind::UnknownColumn,
                        format!(
                            "no nullable column `{}`; available: {}",
                            column.column_name().unwrap_or(""),
                            row.names().join(", ")
                        ),
                    )
                    .at(origin));
                };
                // `k IS NOT NULL` over the same occurrence: no second name to
                // drift from the one the checker bound, and no new SQL spelling.
                let pred = CheckedExpr::template(
                    "$1 IS NOT NULL",
                    vec![column],
                    ScalarType::Bool,
                    origin,
                )?;
                (QueryNodeKind::Where, Payload::Predicate(pred), refined)
            }
            Kept::Order(keys) => {
                for (key, _) in &keys {
                    crate::checked::place(Place::Key, key, origin)?;
                    crate::checked::refs_columns(key, &row, "order", origin)?;
                }
                (QueryNodeKind::Order, Payload::Keys(keys), row.clone())
            }
            Kept::Limit(n) => {
                if n < 0 {
                    return Err(
                        Error::new(format!("`limit` needs a non-negative count, got {n}"))
                            .at(origin),
                    );
                }
                (QueryNodeKind::Limit, Payload::Count(n), row.clone())
            }
            Kept::Offset(n) => {
                if n < 0 {
                    return Err(Error::new(format!(
                        "`offset` needs a non-negative count, got {n}"
                    ))
                    .at(origin));
                }
                (QueryNodeKind::Offset, Payload::Count(n), row.clone())
            }
            Kept::Distinct => (QueryNodeKind::Distinct, Payload::None, row.clone()),
            Kept::Unnest(expr) => {
                // The list is read over the input row, so it must be a row-phase
                // expression that names only columns the input has — the same
                // rules a `where` predicate follows.
                crate::checked::place(Place::Where, &expr, origin)?;
                crate::checked::refs_columns(&expr, &row, "unnest", origin)?;
                let crate::core::ScalarType::List(elem) = expr.ty() else {
                    return Err(
                        Error::new(format!("`unnest` needs a list, found {}", expr.ty()))
                            .at(origin),
                    );
                };
                // The element is added under `value`. A row that already has
                // one cannot take another: the checker's `merge` keeps the left
                // column, so the element would be unreachable while the SQL
                // emitted two columns with the same name.
                if row.has("value") {
                    return Err(Error::new(
                        "`unnest` adds a column named `value`, and this row already has one; \
                         rename or drop it first — `select { previous = .value }` keeps it, \
                         and `omit` with the key \"value\" drops it",
                    )
                    .at(origin));
                }
                let mut fs = row.columns().to_vec();
                fs.push(("value".to_string(), (**elem).clone()));
                let out = crate::core::RowType::new(fs);
                (QueryNodeKind::Unnest, Payload::Unnest(expr), out)
            }
        };
        Ok(self.push(RelNode {
            kind,
            site,
            origin,
            inputs: vec![input],
            row,
            payload,
        }))
    }

    /// A **projection**: `select`, `update`, `agg`.
    ///
    /// The output row is built from the field expressions, so it is computed
    /// here from the payload — the same expressions the SQL will read.
    pub(crate) fn project(
        &mut self,
        site: NodeRef,
        origin: Origin,
        input: NodeId,
        projection: Projection,
        fields: Vec<(String, CheckedExpr)>,
    ) -> Result<NodeId, Error> {
        let input_row = self.node(input).row.clone();
        let (kind, row) = match projection {
            Projection::Select => (
                QueryNodeKind::Select,
                crate::checked::project_row("select", &input_row, &fields, Place::Select, origin)?,
            ),
            Projection::Update => {
                let updated = crate::checked::project_row(
                    "update",
                    &input_row,
                    &fields,
                    crate::checked::update_place(),
                    origin,
                )?;
                (QueryNodeKind::Update, input_row.overwrite(&updated))
            }
            Projection::Agg => (
                QueryNodeKind::Agg,
                crate::checked::project_row("agg", &input_row, &fields, Place::Agg, origin)?,
            ),
        };
        Ok(self.push(RelNode {
            kind,
            site,
            origin,
            inputs: vec![input],
            row,
            payload: Payload::Fields(fields),
        }))
    }

    /// A **join**.
    ///
    /// The predicate must be a row-phase boolean, and every side-qualified name
    /// must come from the side it names — `.x` is refused, because a join
    /// predicate has to say which input a column belongs to. The output row is
    /// the left input's columns, then the right's that the left does not have,
    /// with the nullable sides' types wrapped in `maybe`: a left join makes the
    /// right side nullable, a right join the left, a full join both, and a
    /// semi/anti join keeps the left input's row alone.
    pub(crate) fn join(
        &mut self,
        site: NodeRef,
        origin: Origin,
        kind: JoinKind,
        left: NodeId,
        right: NodeId,
        on: CheckedExpr,
    ) -> Result<NodeId, Error> {
        crate::checked::place(Place::JoinOn, &on, origin)?;
        // A join predicate may be a `maybe bool`: SQL's `NULL = anything` is
        // never true, which is exactly what joining on a nullable key wants. The
        // checker decides the same thing (`step_join_on`), and this is the
        // second half of one rule — the erasure pass must not be stricter than
        // the type it erased.
        if !on.ty().is_condition() {
            return Err(Error::kinded(
                crate::workspace::DiagKind::NotACondition,
                format!("a join predicate must be bool, found {}", on.ty()),
            )
            .at(origin));
        }
        let left_row = self.node(left).row.clone();
        let right_row = self.node(right).row.clone();
        for (side, name) in columns_of(&on) {
            let (columns, what) = match side {
                cagara_syntax::ast::Side::Left => (&left_row, "left"),
                cagara_syntax::ast::Side::Right => (&right_row, "right"),
                cagara_syntax::ast::Side::Single => {
                    return Err(Error::kinded(
                        crate::workspace::DiagKind::JoinSide,
                        crate::rules::needs_side(&name),
                    )
                    .at(origin))
                }
            };
            if !columns.has(&name) {
                let avail = columns.names().join(", ");
                return Err(Error::new(format!(
                    "the {what} join input has no column `{name}`; available: {avail}"
                ))
                .at(origin));
            }
        }
        let row = join_row(kind, &left_row, &right_row);
        Ok(self.push(RelNode {
            kind: QueryNodeKind::Join(kind),
            site,
            origin,
            inputs: vec![left, right],
            row,
            payload: Payload::On(on),
        }))
    }

    /// `markExists q on`: the input row plus one `exists` column.
    ///
    /// The predicate is checked exactly like a join's — `.<x` names the input
    /// row, `.>y` the joined one — because that is what it means: the input row
    /// on the left, the existence check on the right, and the *value* is whether
    /// the check finds anything.
    pub(crate) fn mark_exists(
        &mut self,
        site: NodeRef,
        origin: Origin,
        input: NodeId,
        right: NodeId,
        on: CheckedExpr,
    ) -> Result<NodeId, Error> {
        crate::checked::place(Place::JoinOn, &on, origin)?;
        if !on.ty().is_bool() {
            return Err(Error::kinded(
                crate::workspace::DiagKind::NotACondition,
                format!("a `markExists` predicate must be bool, found {}", on.ty()),
            )
            .at(origin));
        }
        let input_row = self.node(input).row.clone();
        let right_row = self.node(right).row.clone();
        for (side, name) in columns_of(&on) {
            let (columns, what) = match side {
                cagara_syntax::ast::Side::Left => (&input_row, "input"),
                cagara_syntax::ast::Side::Right => (&right_row, "joined"),
                cagara_syntax::ast::Side::Single => {
                    return Err(Error::kinded(
                        crate::workspace::DiagKind::JoinSide,
                        crate::rules::needs_side(&name),
                    )
                    .at(origin))
                }
            };
            if !columns.has(&name) {
                let avail = columns.names().join(", ");
                return Err(Error::new(format!(
                    "the {what} row has no column `{name}`; available: {avail}"
                ))
                .at(origin));
            }
        }
        let row = input_row.with("exists", crate::core::ScalarType::Bool);
        Ok(self.push(RelNode {
            kind: QueryNodeKind::MarkExists,
            site,
            origin,
            inputs: vec![input, right],
            row,
            payload: Payload::On(on),
        }))
    }

    /// A **set operation**: both inputs must expose the same row — the same
    /// names, in the same order, with the same types.
    pub(crate) fn set(
        &mut self,
        site: NodeRef,
        origin: Origin,
        kind: SetKind,
        left: NodeId,
        right: NodeId,
    ) -> Result<NodeId, Error> {
        let left_row = self.node(left).row.clone();
        let mut right_row = self.node(right).row.clone();
        let mut right = right;
        if left_row.names() != right_row.names() {
            // Same names in another order: reorder the right input, and say so in the
            // row it presents below.
            //
            // A set operation is positional in SQL, so the *emitted* statement has to
            // have both sides in one order. Which order is the left operand's, because
            // that is what the checker binds the answer's row to (`step_set`) and what
            // `normalize::value` passes as `left` — the operand written first in the
            // source. So the right side is what moves.
            let (mut l, mut r): (Vec<String>, Vec<String>) = (left_row.names(), right_row.names());
            l.sort_unstable();
            r.sort_unstable();
            if l != r {
                return Err(Error::new(format!(
                    "set-operation inputs must have the same columns; left has [{}], right \
                     has [{}]",
                    left_row.names().join(", "),
                    right_row.names().join(", ")
                ))
                .at(origin));
            }
            let fields: Vec<(String, CheckedExpr)> = left_row
                .columns()
                .iter()
                .map(|(name, ty)| {
                    (
                        name.clone(),
                        CheckedExpr::column(
                            cagara_syntax::ast::Side::Single,
                            name.clone(),
                            ty.clone(),
                            origin,
                        ),
                    )
                })
                .collect();
            right = self.project(site, origin, right, Projection::Select, fields)?;
            right_row = self.node(right).row.clone();
        }
        if left_row.columns() != right_row.columns() {
            let differing = left_row
                .columns()
                .iter()
                .zip(right_row.columns())
                .find(|(l, r)| l != r)
                .map(|(l, r)| {
                    format!(
                        "column `{}` is {} on the left but {} on the right",
                        l.0, l.1, r.1
                    )
                })
                .unwrap_or_else(|| "the two inputs differ".into());
            return Err(Error::new(format!(
                "set-operation inputs must have the same column types; {differing}"
            ))
            .at(origin));
        }
        Ok(self.push(RelNode {
            kind: QueryNodeKind::Set(kind),
            site,
            origin,
            inputs: vec![left, right],
            row: left_row,
            payload: Payload::None,
        }))
    }

    /// Finish a query at `root`.
    pub(crate) fn finish(self, root: NodeId) -> CompiledQuery {
        CompiledQuery {
            nodes: self.nodes,
            root,
        }
    }
}

/// Which row rewrite a [`Builder::rewrite`] builds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Rewrite {
    Rename { affix: String, prefix: bool },
    Omit(String),
}

/// Which row-preserving stage a [`Builder::keep_row`] builds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kept {
    /// `unnest xs`: expand each row once per element of the list.
    Unnest(CheckedExpr),
    Filter(CheckedExpr),
    Order(Vec<(CheckedExpr, bool)>),
    /// `requirePresent .k`: the column to keep present. It carries the
    /// expression because the stage's witness *is* the field reference — that is
    /// what `columnLabel` reads the label from — and the predicate is built from
    /// the same occurrence, so the column tested and the column refined cannot
    /// disagree.
    Present(CheckedExpr),
    Limit(i64),
    Offset(i64),
    Distinct,
}

/// Which projection a [`Builder::project`] builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Projection {
    Select,
    Update,
    Agg,
}

/// A finished query: the arena and the node the definition normalized to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CompiledQuery {
    nodes: Vec<RelNode>,
    root: NodeId,
}

// ── shared rules ───────────────────────────────────────────────────────────

use crate::checked::join_row;

/// Every column a checked expression reads, in reading order.
fn columns_of(expr: &CheckedExpr) -> Vec<(cagara_syntax::ast::Side, String)> {
    let mut out = Vec::new();
    expr.columns(&mut out);
    out
}

// ── erasure ────────────────────────────────────────────────────────────────

impl CompiledQuery {
    /// Lower this query to the relational IR the SQL backend reads.
    ///
    /// Structural: every constructor's payload has a `Rel` node of the same
    /// name, and this walks the graph emitting it. It re-checks nothing — the
    /// constructors already did, which is what makes erasure cheap and what
    /// makes "SQL lowering cannot become a second type checker" true.
    ///
    /// Fallible only through a checked expression that cannot be erased (an
    /// unresolved `Call`, which is a compiler bug): the query side is total by
    /// construction.
    ///
    /// Every node is stamped with its own `Rel::At(origin)`, so a diagnostic
    /// downstream names the stage that wrote the node.
    pub(crate) fn erase(&self) -> Result<crate::ir::Rel, crate::core::Error> {
        let mut erased = 0usize;
        self.erase_at(self.root, &mut erased)
    }

    /// Erase one node, charging it against the output budget.
    ///
    /// The arena is a graph and `Rel` is a tree, so one shared node can be
    /// emitted many times. Counting emissions rather than arena nodes is what
    /// bounds the tree the backend is handed.
    pub(crate) fn erase_at(
        &self,
        id: NodeId,
        erased: &mut usize,
    ) -> Result<crate::ir::Rel, crate::core::Error> {
        let node = &self.nodes[id.index()];
        *erased += 1;
        if *erased > MAX_WORK {
            return Err(crate::core::Error::limit(format!(
                "this definition expands to more than {MAX_WORK} relational nodes while it \
                 is erased; it is too large to build a query from"
            ))
            .at(node.origin));
        }
        let loc = crate::ir::Loc {
            module: node.origin.module,
            span: node.origin.span,
        };
        let at = |rel: crate::ir::Rel| match rel {
            rel @ crate::ir::Rel::At(..) => rel,
            rel => crate::ir::Rel::At(loc, Box::new(rel)),
        };
        let child =
            |index: usize, erased: &mut usize| -> Result<Box<crate::ir::Rel>, crate::core::Error> {
                match node.inputs.get(index) {
                    Some(&input) => Ok(Box::new(self.erase_at(input, erased)?)),
                    None => Err(crate::core::Error::new(format!(
                        "{:?} has no child {index}",
                        node.kind
                    ))
                    .at(node.origin)),
                }
            };
        let rel = match (&node.payload, node.kind) {
            (
                Payload::Table {
                    schema,
                    name,
                    columns,
                },
                _,
            ) => crate::ir::Rel::Table {
                schema: schema.clone(),
                name: name.clone(),
                columns: Some(columns.clone()),
            },
            (Payload::Rows(rows), _) => crate::ir::Rel::Values {
                columns: node.row.columns().to_vec(),
                rows: rows
                    .iter()
                    .map(|fields| {
                        fields
                            .iter()
                            .map(|v| crate::checked::erase_expr(v.clone()))
                            .collect()
                    })
                    .collect(),
            },
            (Payload::Predicate(pred), _) => {
                crate::ir::Rel::Where(child(0, erased)?, crate::checked::erase_expr(pred.clone()))
            }
            (Payload::Fields(fields), QueryNodeKind::Select) => {
                crate::ir::Rel::Select(child(0, erased)?, erase_fields(fields)?)
            }
            (Payload::Fields(fields), QueryNodeKind::Update) => {
                crate::ir::Rel::Update(child(0, erased)?, erase_fields(fields)?)
            }
            (Payload::Fields(fields), QueryNodeKind::Agg) => {
                crate::ir::Rel::Agg(child(0, erased)?, erase_fields(fields)?)
            }
            (Payload::Keys(keys), _) => crate::ir::Rel::Order(
                child(0, erased)?,
                keys.iter()
                    .map(|(key, ascending)| (crate::checked::erase_expr(key.clone()), *ascending))
                    .collect::<Vec<_>>(),
            ),
            (Payload::Affix { affix, prefix }, _) => {
                let inner = child(0, erased)?;
                if *prefix {
                    crate::ir::Rel::Prefix(inner, affix.clone())
                } else {
                    crate::ir::Rel::Suffix(inner, affix.clone())
                }
            }
            (Payload::Key(key), _) => crate::ir::Rel::Omit(child(0, erased)?, key.clone()),
            (Payload::Count(n), QueryNodeKind::Limit) => {
                crate::ir::Rel::Limit(child(0, erased)?, *n)
            }
            (Payload::Count(n), QueryNodeKind::Offset) => {
                crate::ir::Rel::Offset(child(0, erased)?, *n)
            }
            (Payload::None, QueryNodeKind::Distinct) => crate::ir::Rel::Distinct(child(0, erased)?),
            (Payload::Unnest(expr), QueryNodeKind::Unnest) => {
                crate::ir::Rel::Unnest(child(0, erased)?, crate::checked::erase_expr(expr.clone()))
            }
            (Payload::On(on), QueryNodeKind::MarkExists) => crate::ir::Rel::MarkExists {
                input: child(0, erased)?,
                right: child(1, erased)?,
                on: crate::checked::erase_expr(on.clone()),
            },
            (Payload::On(on), QueryNodeKind::Join(kind)) => crate::ir::Rel::Join {
                kind,
                left: child(0, erased)?,
                right: child(1, erased)?,
                on: crate::checked::erase_expr(on.clone()),
            },
            (Payload::None, QueryNodeKind::Set(kind)) => crate::ir::Rel::Set {
                kind,
                left: child(0, erased)?,
                right: child(1, erased)?,
            },
            (payload, kind) => {
                return Err(crate::core::Error::new(format!(
                    "internal error: a {kind:?} node carries {payload:?}"
                ))
                .at(node.origin))
            }
        };
        Ok(at(rel))
    }
}

/// Erase a projection's fields, stopping at the first that cannot be erased.
fn erase_fields(
    fields: &[(String, CheckedExpr)],
) -> Result<Vec<(String, crate::ir::Expr)>, crate::core::Error> {
    fields
        .iter()
        .map(|(name, expr)| Ok((name.clone(), crate::checked::erase_expr(expr.clone()))))
        .collect()
}
