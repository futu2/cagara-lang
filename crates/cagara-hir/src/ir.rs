//! Relational IR produced by compile-time normalization and consumed by the SQL
//! backend. Expression phases (row / aggregate / window) are structural: an
//! aggregate or window node may only contain row-phase expressions, which is
//! what enforces the one-level nesting rule for `agg` and `win`.

use crate::core::ScalarType;
use crate::rules;
pub use cagara_syntax::ast::{Side, Span};

/// Source location of a query stage in user code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Loc {
    pub module: usize,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Lit {
    Int(i64),
    Float(String),
    Str(String),
    Bool(bool),
    /// `nothing`: SQL `NULL`. A literal of the language, not a template body,
    /// so `Is NULL` and the SQL text are decided by the emitter rather than
    /// recovered from a prelude string.
    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bound {
    UnboundedPreceding,
    Preceding(i64),
    CurrentRow,
    Following(i64),
    UnboundedFollowing,
}

impl Bound {
    /// Position on the frame axis, used to reject impossible frames.
    pub fn key(self) -> i128 {
        match self {
            Bound::UnboundedPreceding => i128::MIN,
            Bound::Preceding(n) => -(n as i128),
            Bound::CurrentRow => 0,
            Bound::Following(n) => n as i128,
            Bound::UnboundedFollowing => i128::MAX,
        }
    }
}

/// A `ROWS BETWEEN start AND end` frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Frame {
    /// What the bounds count: rows, the order key's values, or peer groups.
    ///
    /// The three differ only in what `1 PRECEDING` means, which is why one struct
    /// carries the unit rather than three structs carrying bounds. `Rows` is the
    /// default the lowerer writes for an ordered aggregate window; `Range` is what
    /// SQL itself defaults to, and the reason a running total needs an explicit
    /// frame (`RANGE … CURRENT ROW` includes the peers of the current row, so a
    /// repeated order key makes it wrong).
    pub unit: FrameUnit,
    pub start: Bound,
    pub end: Bound,
}

/// The unit a frame's bounds are counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FrameUnit {
    /// `ROWS`: offsets are row counts.
    #[default]
    Rows,
    /// `RANGE`: offsets are distances in the order key's value.
    Range,
    /// `GROUPS`: offsets are counts of peer groups.
    Groups,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WinSpec {
    pub partition: Vec<Expr>,
    pub order: Vec<(Expr, bool)>,
    /// `None` omits the frame clause (required for ranking functions).
    pub frame: Option<Frame>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Expr {
    Col(Side, String),
    Lit(Lit),
    /// A bind parameter: `(param "name" : t)` compiled with `--bind`.
    ///
    /// The index is assigned during normalization in first-use order and is
    /// never rendered: the SQL backend turns it into the target's placeholder.
    /// The name and type travel with it so a build can report what the host has
    /// to supply.
    Param {
        name: String,
        ty: ScalarType,
        index: u32,
    },
    /// Scalar SQL template with `$n` placeholders.
    Tpl(String, Vec<Expr>),
    /// Membership test against a compile-time list of expressions.
    In(Box<Expr>, Vec<Expr>, bool),
    /// Aggregate SQL template and its arguments, which must be row-phase. A
    /// filter is the `filtered` modifier's predicate: `SUM(x) FILTER (WHERE p)`
    /// where the target has `FILTER`, and the portable `CASE` spelling where it
    /// does not (decided in the dialect pass, which is where the target is
    /// known).
    /// An aggregate template, its arguments, its `filtered` predicate, and the
    /// sort keys an ordered aggregate (`arrayAggBy`) carries.
    Agg(String, Vec<Expr>, Option<Box<Expr>>, Vec<(Expr, bool)>),
    /// Grouping key (`group e`).
    Group(Box<Expr>),
    /// A grouping key that also gets subtotal rows (`rollup e`, `cube e`). The
    /// shape is the stage's, not the key's: `ROLLUP(a, b)` is one clause over
    /// every marked key, so the keys carry the marker and the lowerer reads the
    /// shape from the first of them.
    Grouping(GroupingShape, Box<Expr>),
    /// Window function template plus its OVER specification.
    Win(String, Vec<Expr>, Box<WinSpec>),
}

/// Which subtotal rows a grouping key asks for.
///
/// `ROLLUP(a, b)` is `{a, b}, {a}, {}` and `CUBE(a, b)` is every subset. Both are
/// one `GROUP BY` clause over the stage's marked keys, so the shape is uniform
/// within a stage — `agg { a = rollup .a, b = group .b }` is the only way to mix
/// them, and it is refused rather than guessed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupingShape {
    Rollup,
    Cube,
}

/// Where in a query an expression's value becomes available.
///
/// The four phases are points in a **partial** order, not a chain — see
/// [`Phase::is_below`]. That order is the whole of the algebra: `mix` is its
/// partial join, a stage position is an upper bound on the phases it accepts,
/// and an aggregate argument is the bound `row`. None of those is a table of its
/// own; they are three readings of this one relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Const,
    /// The phase of an expression that reads one row: `expr col r a`.
    ///
    /// It was called `Row`, which collided with `row ?s`, the *row* type
    /// constructor: both were spelled `row`, so `expr row r a` had `row` meaning
    /// a phase while `row ?s` had it meaning a row. The phase is now `col` — a
    /// **col**umn expression — and `row` means only a row.
    Col,
    Agg,
    Win,
}

impl Phase {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Const => "const",
            Self::Col => "col",
            Self::Win => "win",
            Self::Agg => "agg",
        }
    }
    /// The partial order: may a value available at `self` stand where a value of
    /// phase `other` is expected?
    ///
    /// ```text
    ///          win
    ///           │
    ///          row        agg
    ///           ╲        ╱
    ///           const
    /// ```
    ///
    /// `const ≤ row ≤ win` and `const ≤ agg`. The two uncovered pairs are
    /// `row ⊔ agg` and `agg ⊔ win`, and the reason is semantic rather than
    /// syntactic: an aggregate consumes a whole group while a row expression
    /// reads one row, so nothing can be both at once; a window is computed over
    /// a partition of rows that already exist, so it cannot be read while the
    /// aggregate that would create them is still being computed.
    ///
    /// `row ≤ win` is the one edge worth stating out loud: a window's sort and
    /// partition keys *are* row expressions, so everything usable at `row` is
    /// usable inside a window.
    pub fn is_below(self, other: Phase) -> bool {
        use Phase::*;
        // `const` sits below everything (a constant is usable at any position
        // without moving to another phase), every phase is reflexive, and `row`
        // sits below `win`. There are no other edges: the two uncovered pairs
        // are exactly where `join` is `None`.
        matches!(
            (self, other),
            (Const, _) | (Col, Col) | (Agg, Agg) | (Win, Win) | (Col, Win)
        )
    }

    /// The least upper bound of `self` and `other`, when one exists.
    ///
    /// This is the total part of `mix`: two subexpressions may be combined only
    /// when there is a phase that covers both. `None` is a genuine clash, and
    /// which pair clashed decides the diagnostic ([`crate::rules::clash`]).
    ///
    /// Derived from [`Phase::is_below`] rather than restated, so the order and
    /// the join cannot come to disagree.
    pub fn join(self, other: Phase) -> Option<Phase> {
        // `const` is the unit: `const ⊔ p = p` for every `p`.
        if self == Phase::Const {
            return Some(other);
        }
        if other == Phase::Const {
            return Some(self);
        }
        // Otherwise the join is whichever operand is above the other.
        if self.is_below(other) {
            return Some(other);
        }
        if other.is_below(self) {
            return Some(self);
        }
        None
    }
}

impl Expr {
    pub fn phase(&self) -> Result<Phase, String> {
        match self {
            Expr::Col(..) => Ok(Phase::Col),
            Expr::Lit(_) | Expr::Param { .. } => Ok(Phase::Const),
            Expr::Tpl(_, args) => args
                .iter()
                .try_fold(Phase::Const, |acc, a| rules::mix(acc, a.phase()?)),
            Expr::In(value, list, _) => list
                .iter()
                .chain(std::iter::once(value.as_ref()))
                .try_fold(Phase::Const, |acc, a| rules::mix(acc, a.phase()?)),
            Expr::Agg(_, args, filter, order) => {
                args.iter()
                    .try_for_each(|a| row_only(a, "an aggregate argument"))?;
                if let Some(p) = filter {
                    row_only(p, "an aggregate filter")?;
                }
                // An ordered aggregate's keys are inside the aggregate's own
                // call, so they are row expressions like its arguments. They
                // were skipped here and in the three walkers below, so a
                // construct that appeared only in an `arrayAggBy` key was
                // invisible to `columns`, `any` and the phase rule.
                order
                    .iter()
                    .try_for_each(|(key, _)| row_only(key, "an aggregate sort key"))?;
                Ok(Phase::Agg)
            }
            Expr::Group(k) | Expr::Grouping(_, k) => {
                row_only(k, "a group key")?;
                Ok(Phase::Agg)
            }
            Expr::Win(..) => {
                self.try_for_each_child(|child| row_only(child, "a window argument"))?;
                Ok(Phase::Win)
            }
        }
    }

    pub fn children(&self) -> Vec<&Expr> {
        match self {
            Expr::Col(..) | Expr::Lit(_) | Expr::Param { .. } => vec![],
            Expr::Tpl(_, a) => a.iter().collect(),
            Expr::Agg(_, a, filter, order) => a
                .iter()
                .chain(filter.iter().map(|p| p.as_ref()))
                .chain(order.iter().map(|(e, _)| e))
                .collect(),
            Expr::In(value, list, _) => {
                list.iter().chain(std::iter::once(value.as_ref())).collect()
            }
            Expr::Group(k) | Expr::Grouping(_, k) => vec![k.as_ref()],
            Expr::Win(_, a, s) => a
                .iter()
                .chain(&s.partition)
                .chain(s.order.iter().map(|(e, _)| e))
                .collect(),
        }
    }

    pub fn any(&self, p: &dyn Fn(&Expr) -> bool) -> bool {
        p(self) || self.for_each_child_until(|child| child.any(p))
    }

    pub fn columns(&self) -> Vec<(Side, String)> {
        let mut out = Vec::new();
        self.collect_columns(&mut out);
        out
    }

    fn collect_columns(&self, out: &mut Vec<(Side, String)>) {
        if let Expr::Col(s, n) = self {
            out.push((*s, n.clone()));
        }
        self.for_each_child(|child| child.collect_columns(out));
    }

    fn for_each_child(&self, mut f: impl FnMut(&Expr)) {
        match self {
            Expr::Col(..) | Expr::Lit(_) | Expr::Param { .. } => {}
            Expr::Tpl(_, args) => args.iter().for_each(&mut f),
            Expr::Agg(_, args, filter, order) => {
                args.iter().for_each(&mut f);
                if let Some(p) = filter {
                    f(p);
                }
                order.iter().for_each(|(key, _)| f(key));
            }
            Expr::In(value, list, _) => {
                list.iter().for_each(&mut f);
                f(value);
            }
            Expr::Group(key) | Expr::Grouping(_, key) => f(key),
            Expr::Win(_, args, spec) => {
                args.iter().for_each(&mut f);
                spec.partition.iter().for_each(&mut f);
                spec.order.iter().for_each(|(expr, _)| f(expr));
            }
        }
    }

    fn try_for_each_child<E>(&self, mut f: impl FnMut(&Expr) -> Result<(), E>) -> Result<(), E> {
        match self {
            Expr::Col(..) | Expr::Lit(_) | Expr::Param { .. } => Ok(()),
            Expr::Tpl(_, args) => args.iter().try_for_each(f),
            Expr::Agg(_, args, filter, order) => {
                args.iter().try_for_each(&mut f)?;
                if let Some(p) = filter {
                    f(p)?;
                }
                order.iter().try_for_each(|(key, _)| f(key))
            }
            Expr::In(value, list, _) => {
                list.iter().try_for_each(&mut f)?;
                f(value)
            }
            Expr::Group(key) | Expr::Grouping(_, key) => f(key),
            Expr::Win(_, args, spec) => {
                args.iter().try_for_each(&mut f)?;
                spec.partition.iter().try_for_each(&mut f)?;
                spec.order.iter().try_for_each(|(expr, _)| f(expr))
            }
        }
    }

    fn for_each_child_until(&self, mut predicate: impl FnMut(&Expr) -> bool) -> bool {
        match self {
            Expr::Col(..) | Expr::Lit(_) | Expr::Param { .. } => false,
            Expr::Tpl(_, args) => args.iter().any(predicate),
            Expr::Agg(_, args, filter, order) => {
                args.iter().any(&mut predicate)
                    || filter.as_ref().is_some_and(|p| predicate(p))
                    || order.iter().any(|(key, _)| predicate(key))
            }
            Expr::In(value, list, _) => list.iter().any(&mut predicate) || predicate(value),
            Expr::Group(key) | Expr::Grouping(_, key) => predicate(key),
            Expr::Win(_, args, spec) => {
                args.iter().any(&mut predicate)
                    || spec.partition.iter().any(&mut predicate)
                    || spec.order.iter().any(|(expr, _)| predicate(expr))
            }
        }
    }
}

fn row_only(e: &Expr, what: &str) -> Result<(), String> {
    rules::nested(what, e.phase()?)
}

/// The four joins SQL has.
///
/// There is no `Semi`/`Anti`: a semi-join is an existence test, so it is
/// `markExists` (one `EXISTS` as a *value*) followed by `where` and `omit`, all
/// three of which are ordinary definitions in the prelude. Keeping a join kind
/// for it meant a fourth row rule (`left_only`), two `unreachable!()` arms in the
/// lowerer and a shape the front end had to special-case — for a query that is
/// the composition of three things the language already had.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SetKind {
    Union,
    UnionAll,
    Intersect,
    Except,
}

/// Relational structure of one query stage.
///
/// `Eq`/`Hash` are structural, including the [`Loc`] of a [`Rel::At`], and the
/// SQL lowerer uses them as the identity of a shareable sub-pipeline. They
/// must stay consistent with each other, which a derive guarantees and a
/// hand-written pair would not.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Rel {
    Table {
        schema: String,
        name: String,
        columns: Option<Vec<String>>,
    },
    /// `values [{…}, {…}]`: literal data rendered as a table.
    ///
    /// `columns` is the output row in source order; every row has exactly one
    /// expression per column. The expressions are constants (the checker and
    /// arena enforce that), so this node reads nothing from a catalog and has
    /// no inputs.
    Values {
        columns: Vec<(String, crate::core::ScalarType)>,
        rows: Vec<Vec<Expr>>,
    },
    Where(Box<Rel>, Expr),
    Select(Box<Rel>, Vec<(String, Expr)>),
    /// `update {..}`: a projection merged over the input row. A listed name
    /// that the input already has keeps its position and takes the new
    /// expression; a name the input does not have is appended at the end.
    Update(Box<Rel>, Vec<(String, Expr)>),
    /// `omit "k"`: the input row without column `k`. In the checker this is
    /// nothing but the row equation `input ~ { k : t | output }`.
    Omit(Box<Rel>, String),
    /// `unnest xs`: every input row once per element of `xs`, with the element
    /// under `value`. A LATERAL join over the array in SQL.
    Unnest(Box<Rel>, Expr),
    /// `prefix "s"`: every column name gains `s` in front. The checker types
    /// this as the row term `keyMap (prefix s) input`; the affix is carried
    /// here so the lowerer computes the same names the checker did.
    Prefix(Box<Rel>, String),
    /// `suffix "s"`: every column name gains `s` at the end.
    Suffix(Box<Rel>, String),
    Agg(Box<Rel>, Vec<(String, Expr)>),
    Order(Box<Rel>, Vec<(Expr, bool)>),
    Limit(Box<Rel>, i64),
    Offset(Box<Rel>, i64),
    Distinct(Box<Rel>),
    /// `left & innerJoin right on`; output columns are left-wins on collision.
    Join {
        kind: JoinKind,
        left: Box<Rel>,
        right: Box<Rel>,
        on: Expr,
    },
    /// A set operation over two relations with the same output row.
    Set {
        kind: SetKind,
        left: Box<Rel>,
        right: Box<Rel>,
    },
    /// `markExists q on`: the input row plus an `exists` column, true where the
    /// predicate finds a match in `q`. `semiJoin`'s `EXISTS` as a *value*.
    MarkExists {
        input: Box<Rel>,
        right: Box<Rel>,
        on: Expr,
    },
    /// The stage written at `Loc` (transparent for schema and lowering).
    At(Loc, Box<Rel>),
}

impl Rel {
    pub fn children(&self) -> Vec<&Rel> {
        match self {
            Rel::Table { .. } | Rel::Values { .. } => vec![],
            Rel::Where(r, _)
            | Rel::Select(r, _)
            | Rel::Update(r, _)
            | Rel::Omit(r, _)
            | Rel::Prefix(r, _)
            | Rel::Suffix(r, _)
            | Rel::Agg(r, _)
            | Rel::Order(r, _)
            | Rel::Limit(r, _)
            | Rel::Offset(r, _)
            | Rel::Distinct(r)
            | Rel::Unnest(r, _)
            | Rel::At(_, r) => vec![r],
            Rel::Join { left, right, .. } => vec![left, right],
            Rel::Set { left, right, .. } => vec![left, right],
            Rel::MarkExists { input, right, .. } => vec![input, right],
        }
    }

    /// [`Rel::children`] with which to rewrite a subtree in place.
    pub fn children_mut(&mut self) -> Vec<&mut Rel> {
        match self {
            Rel::Table { .. } | Rel::Values { .. } => vec![],
            Rel::Where(r, _)
            | Rel::Select(r, _)
            | Rel::Update(r, _)
            | Rel::Omit(r, _)
            | Rel::Prefix(r, _)
            | Rel::Suffix(r, _)
            | Rel::Agg(r, _)
            | Rel::Order(r, _)
            | Rel::Limit(r, _)
            | Rel::Offset(r, _)
            | Rel::Distinct(r)
            | Rel::Unnest(r, _)
            | Rel::At(_, r) => vec![r],
            Rel::Join { left, right, .. }
            | Rel::Set { left, right, .. }
            | Rel::MarkExists {
                input: left, right, ..
            } => vec![left, right],
        }
    }

    /// Every expression this node carries **itself**, in no particular order.
    ///
    /// Children are not included; a walker descends through [`Rel::children`]
    /// separately. This match is exhaustive over `Rel` on purpose: a new node
    /// with an expression in it must be added here or the crate does not
    /// compile, which is what kept the SQL backend's traversal honest when the
    /// IR grew.
    pub fn own_exprs(&self) -> Vec<&Expr> {
        match self {
            Rel::Table { .. } => vec![],
            Rel::Values { rows, .. } => rows.iter().flatten().collect(),
            Rel::Where(_, e) => vec![e],
            Rel::Select(_, fs) | Rel::Update(_, fs) | Rel::Agg(_, fs) => {
                fs.iter().map(|(_, e)| e).collect()
            }
            Rel::Omit(_, _) | Rel::Prefix(_, _) | Rel::Suffix(_, _) => vec![],
            Rel::Unnest(_, e) => vec![e],
            Rel::Order(_, ks) => ks.iter().map(|(e, _)| e).collect(),
            Rel::Limit(_, _) | Rel::Offset(_, _) | Rel::Distinct(_) | Rel::At(_, _) => vec![],
            Rel::Join { on, .. } => vec![on],
            Rel::Set { .. } => vec![],
            Rel::MarkExists { on, .. } => vec![on],
        }
    }

    /// The relation without location wrappers at its root.
    pub fn bare(&self) -> &Rel {
        match self {
            Rel::At(_, r) => r.bare(),
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> Expr {
        Expr::Col(Side::Single, name.into())
    }

    /// Every way of walking an expression visits an ordered aggregate's keys.
    ///
    /// `Expr::children` always included `Agg`'s `order`, but the three
    /// `for_each_child*` walkers took it as `_order`, so `columns`, `any` and
    /// the phase rule each saw a different expression. The phase rule is the
    /// one a reader notices: an aggregate inside an `arrayAggBy` key must be
    /// refused, exactly like one inside its argument list.
    #[test]
    fn an_ordered_aggregate_key_is_part_of_the_expression() {
        let e = Expr::Agg(
            "CAGARA_ARRAY_AGG_BY($1, $2)".into(),
            vec![key("v")],
            None,
            vec![(key("k"), true)],
        );
        assert_eq!(
            e.columns(),
            vec![
                (Side::Single, "v".to_string()),
                (Side::Single, "k".to_string())
            ],
            "the order key is a column of the expression"
        );
        assert!(
            e.any(&|x| matches!(x, Expr::Col(_, n) if n == "k")),
            "`any` descends into the key"
        );
        assert_eq!(
            e.children().len(),
            2,
            "`children` and the walkers agree on the key"
        );
    }

    /// A phase violation that lives only in the key is still refused.
    #[test]
    fn an_aggregate_inside_a_sort_key_is_not_a_row_expression() {
        let inner = Expr::Agg("SUM($1)".into(), vec![key("v")], None, vec![]);
        let e = Expr::Agg(
            "CAGARA_ARRAY_AGG_BY($1, $2)".into(),
            vec![key("v")],
            None,
            vec![(inner, true)],
        );
        let error = e.phase().expect_err("an aggregate key is not row-phase");
        assert!(error.contains("sort key"), "{error}");
    }
}
