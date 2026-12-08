//! Static declarations for the language's built-in primitives.
//!
//! Primitive implementations belong to source elaboration. This module only
//! describes the names and type-level classification data used by resolution
//! and type checking.

use crate::ir::{JoinKind, SetKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prim {
    Table,
    /// `(param "name" : t)`: a value the run supplies. Its type is the
    /// ascription at the use; the primitive only carries the name.
    Param,
    /// `values rows`: a table made of literal rows. Its argument is a list of
    /// records, and the output row comes from the annotation or from the
    /// records' own fields.
    Values,
    Where,
    /// `unnest xs`: the input rows, one per element of the list.
    Unnest,
    /// `lift x f`: apply `f` to the value inside a `maybe`, keeping `nothing`.
    Lift,
    Select,
    Update,
    Omit,
    /// `requirePresent .k`: keep the rows where `k` is present and refine it.
    RequirePresent,
    Prefix,
    Suffix,
    AggStage,
    Order,
    Limit,
    Offset,
    Distinct,
    In,
    /// A join: `inner`, `left`, `right`, or `full` is a **tag** on the
    /// definition that names it (`primitive "__join:left"`), for the same
    /// reason the set operations carry a tag: the four share one constructor,
    /// one IR node, one lowering arm and one checker rule that reads a
    /// `(bool, bool)` nullability pair from the kind, so the word is data.
    Join,
    /// `filtered p agg`: the aggregate over only the rows the predicate keeps.
    Filtered,
    /// `distinctAgg agg`: the aggregate over distinct arguments.
    DistinctAgg,
    /// `over spec agg`: the aggregate as a window function.
    Over,
    /// A set operation: `union`, `unionAll`, `intersect`, `except`.
    ///
    /// Which one is a **tag** on the definition that names it —
    /// `primitive "__set:union"` — rather than a variant. The four differ only
    /// in the SQL word and share one type rule, so the word is data, kept
    /// where the primitive's name is (and validated against [`tags`]). The
    /// checker still records the stage from the definition, because the
    /// definition's body is the primitive form either way.
    Set,
    /// `markExists q on`: the row plus one `exists` column, true where the
    /// predicate finds a match in `q`. `semiJoin`'s filter as a value, so an
    /// existence test can be a column and can be combined with any other
    /// condition.
    MarkExists,
    Group,
    /// `grouping "rollup" e` / `grouping "cube" e`: a grouping key that also
    /// gets subtotal rows, so its column is `maybe` and is NULL on the rows of
    /// the coarser groups.
    ///
    /// One primitive carrying a **label** rather than two variants: `rollup`
    /// and `cube` share one type rule (`?a` to `maybe ?a`) and differ only in
    /// the word the SQL clause uses, so the word is data. The prelude's
    /// `rollup`/`cube` are one-line equations over this.
    Grouping,
    /// `sortKey "asc" e` / `sortKey "desc" e`: a sort key with its direction.
    ///
    /// The direction is a label for the same reason: `asc` and `desc` share one
    /// type rule and differ only in a bit, and that bit is the kind of thing a
    /// prelude equation can pass.
    SortKey,
    /// `nullsFirst key`: the NULLs sort first in this key, overriding the
    /// language's default (last, in both directions).
    ///
    /// There is no `NullsLast`: the default *is* last in both directions, so
    /// stating it is the identity on a sort key, and `nullsLast` is defined in
    /// the prelude as `id` rather than as a second primitive that could drift
    /// from the default it restates.
    NullsFirst,
    /// `arrayAggBy keys e`: an ordered list aggregate, the one aggregate that
    /// carries sort keys inside its call.
    ArrayAggBy,
    /// `rename "to" "from"`: rename one column, leaving the rest.
    Rename,
    /// `__list:map` / `__list:filter`: apply a function to every element of a
    /// list. The operation is a tag because map and filter share one arity and
    /// one shape; only the body's type and the SQL function differ.
    ListOp,
}

/// The `__` vocabulary of `primitive "..."`.
///
/// This is the **only** place a primitive's name is spelled, and it is a table
/// the `primitive` body form reads — not a set of names in any module's scope.
/// `primitive "__where"` is like `sql "UPPER($1)"`: a built-in form whose
/// argument happens to be a word, resolved by the form rather than by import.
///
/// Keeping it out of scope is what makes the prelude an ordinary module. Its
/// `where = primitive "__where"` line is a definition like any other, and a
/// module that never imports the prelude simply has no `where`.
///
/// A primitive whose operation is selected by a word takes that word as a
/// **tag** after a colon (`primitive "__set:union"`), checked against the table
/// in [`tags`]. The tag is data rather than a variant because the four set
/// operations share one type rule, and it stays on the definition rather than
/// becoming an argument so the checker still records the stage from the
/// definition's own body — the same fact a tagless primitive records.
pub const PRIMS: &[(&str, Prim)] = &[
    ("__table", Prim::Table),
    ("__param", Prim::Param),
    ("__values", Prim::Values),
    ("__where", Prim::Where),
    ("__lift", Prim::Lift),
    ("__unnest", Prim::Unnest),
    ("__select", Prim::Select),
    ("__update", Prim::Update),
    ("__omit", Prim::Omit),
    ("__requirePresent", Prim::RequirePresent),
    ("__prefix", Prim::Prefix),
    ("__suffix", Prim::Suffix),
    ("__agg", Prim::AggStage),
    ("__order", Prim::Order),
    ("__limit", Prim::Limit),
    ("__offset", Prim::Offset),
    ("__distinct", Prim::Distinct),
    ("__in", Prim::In),
    ("__filtered", Prim::Filtered),
    ("__distinctAgg", Prim::DistinctAgg),
    ("__over", Prim::Over),
    ("__join", Prim::Join),
    ("__markExists", Prim::MarkExists),
    ("__set", Prim::Set),
    ("__group", Prim::Group),
    ("__grouping", Prim::Grouping),
    ("__sortKey", Prim::SortKey),
    ("__nullsFirst", Prim::NullsFirst),
    ("__arrayAggBy", Prim::ArrayAggBy),
    ("__rename", Prim::Rename),
    ("__list", Prim::ListOp),
];

/// The primitive `name` stands for, if it names one.
///
/// The single lookup the `primitive` body form uses. A second, partial copy of
/// this mapping used to live in the checker, so a primitive could be listed
/// here and still be rejected there; reading one table is the point.
pub fn prim_of(name: &str) -> Option<Prim> {
    PRIMS.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
}

/// The tag words a primitive accepts, in the order diagnostics list them.
///
/// A primitive whose operation is selected by a word takes that word as part of
/// its name (`primitive "__set:union"`), not as a variant. This table is what
/// makes the word *checked*: a name outside it is a definition error, the same
/// way an unknown intrinsic is. There is one spelling per word, so the tag is
/// data the prelude writes, and the primitive table lists the operation once.
pub fn tags(prim: Prim) -> &'static [&'static str] {
    match prim {
        Prim::Set => &["union", "unionAll", "intersect", "except"],
        Prim::Join => &["inner", "left", "right", "full"],
        Prim::ListOp => &["map", "filter", "flatMap"],
        _ => &[],
    }
}

/// Which operation a `__list` tag selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// `__list:map`
    Map,
    /// `__list:filter`
    Filter,
    /// `__list:flatMap`
    FlatMap,
}

/// The operation a `__list` tag names.
pub fn list_kind(tag: &str) -> Option<ListKind> {
    match tag {
        "map" => Some(ListKind::Map),
        "filter" => Some(ListKind::Filter),
        "flatMap" => Some(ListKind::FlatMap),
        _ => None,
    }
}

/// The `(primitive, tag)` a `primitive "…"` body names.
///
/// `None` when the base name is not a primitive or the tag is not one of its
/// words. The error-reporting form is [`resolve`]; this is the lookup.
pub fn prim_and_tag(name: &str) -> Option<(Prim, Option<&str>)> {
    match name.split_once(':') {
        Some((base, tag)) => {
            let prim = prim_of(base)?;
            tags(prim).contains(&tag).then_some((prim, Some(tag)))
        }
        None => prim_of(name).map(|prim| (prim, None)),
    }
}

/// The `(primitive, tag)` a `primitive "…"` body names, or why it names none.
///
/// The single validator for the body form. A tag on a primitive that takes none
/// is as much a mistake as a missing one, so both directions are named here
/// rather than left to a later lookup returning `None`.
pub fn resolve(name: &str) -> Result<(Prim, Option<&str>), String> {
    let Some((base, tag)) = name.split_once(':') else {
        let Some(prim) = prim_of(name) else {
            return Err(format!("unknown primitive `{name}`"));
        };
        let words = tags(prim);
        if words.is_empty() {
            return Ok((prim, None));
        }
        return Err(format!(
            "`{name}` needs its kind: write `primitive \"{name}:{}\"` (one of {})",
            words[0],
            words
                .iter()
                .map(|word| format!("`{word}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };
    let Some(prim) = prim_of(base) else {
        return Err(format!("unknown primitive `{base}`"));
    };
    let words = tags(prim);
    if words.is_empty() {
        return Err(format!(
            "`{base}` takes no kind; write `primitive \"{base}\"`"
        ));
    }
    if !words.contains(&tag) {
        return Err(format!(
            "`{base}:{tag}` is not one of its kinds; write {}",
            words
                .iter()
                .map(|word| format!("`{base}:{word}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok((prim, Some(tag)))
}

/// The set operation a tag names.
pub fn set_kind(tag: &str) -> Option<SetKind> {
    match tag {
        "union" => Some(SetKind::Union),
        "unionAll" => Some(SetKind::UnionAll),
        "intersect" => Some(SetKind::Intersect),
        "except" => Some(SetKind::Except),
        _ => None,
    }
}

/// The join kind a tag names.
pub fn join_kind(tag: &str) -> Option<JoinKind> {
    match tag {
        "inner" => Some(JoinKind::Inner),
        "left" => Some(JoinKind::Left),
        "right" => Some(JoinKind::Right),
        "full" => Some(JoinKind::Full),
        _ => None,
    }
}

/// The query stage a definition *is*, when its body is a `primitive`.
///
/// The kind travels in the definition's `Scheme`, so a use site can name the
/// operation it applied without reading it back out of a composed result type.
/// A helper is not a stage: its scheme carries `None`, and the stages it
/// applies are the nodes recorded in its own body.
///
/// This lives beside [`Prim`] rather than in the checker because it is a
/// classification *of primitives*: `Prim::contract` below and the checker's
/// stage recording must agree, and one list cannot drift from itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStage {
    Where,
    /// `unnest xs`: expands the rows, and adds the element column.
    Unnest,
    Select,
    Update,
    Omit,
    /// `requirePresent .k`: filters rows where `k` is NULL and refines it.
    Present,
    Prefix,
    Suffix,
    /// `rename "to" "from"`: one column renamed, the rest untouched.
    Rename,
    Agg,
    Order,
    Limit,
    Offset,
    Distinct,
}

/// The compiler-side type rule a primitive has, when its signature is not the
/// whole story.
///
/// One table: [`Prim::contract`] is the only place a primitive says "the
/// checker types this one", and `prim_type` matches this value exhaustively.
/// Before this, `has_stage_contract` and the arms of `prim_type` named the same
/// nine primitives in two places, and a new contract could be added to one and
/// silently missed in the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contract {
    /// `where pred`: the predicate reads the subject row.
    Where,
    /// `select f`: the output row is the record of field expressions.
    Select,
    /// `update f`: the output row is the input overlaid with the fields.
    Update,
    /// `agg f`: like `select`, at the aggregate phase.
    Agg,
    /// `omit "k"`: the input minus one label.
    Omit,
    /// `requirePresent .k`: the input with one `maybe` column made non-null.
    Present,
    /// `prefix "x"` / `suffix "x"`: every label rewritten.
    Prefix,
    Suffix,
    /// A join: the two inputs, their nullable pair, and the renamed collision.
    /// The kind itself travels as a tag (`__join:left`), so this variant names
    /// the rule, not the word.
    Join,
    /// A set operation: both inputs expose one row, and the subject's order wins.
    Set,
}

impl Contract {
    /// Is this a relational *combine* (a join or a set operation) rather than a
    /// stage over one row?
    pub fn is_combine(self) -> bool {
        matches!(self, Contract::Join | Contract::Set)
    }
}

impl Prim {
    /// The compiler-side type rule for this primitive, if it has one.
    ///
    /// A primitive whose declared signature says everything answers `None`.
    /// This is **not** the same set as [`Prim::stage`]: every stage is recorded,
    /// but most are typed by their prelude signature. The contract primitives are
    /// the ones whose row rule the signature can only describe — `select` builds
    /// its row from expressions, `omit` removes a column named at the call, a
    /// join renames collisions and nulls one side, a set operation compares two
    /// rows.
    pub fn contract(self) -> Option<Contract> {
        use Prim::*;
        Some(match self {
            Where => Contract::Where,
            Select => Contract::Select,
            Update => Contract::Update,
            AggStage => Contract::Agg,
            Omit => Contract::Omit,
            RequirePresent => Contract::Present,
            Prefix => Contract::Prefix,
            Suffix => Contract::Suffix,
            Join => Contract::Join,
            Set => Contract::Set,
            Table | Param | Values | Unnest | Lift | In | Filtered | DistinctAgg | Over
            | MarkExists | Group | Grouping | SortKey | NullsFirst | ArrayAggBy | Rename
            | ListOp | Order | Limit | Offset | Distinct => return None,
        })
    }

    /// Does the checker type this primitive itself, rather than reading the
    /// declared signature?
    pub fn has_stage_contract(self) -> bool {
        self.contract().is_some()
    }

    /// The stage this primitive denotes, if it is a query stage.
    ///
    /// The relational primitives that are *not* stages — `table` (no input row
    /// at all), the joins and set operations (their remaining type is not
    /// `query input -> query output`), and the expression-level
    /// primitives — are deliberately absent: a stage node is only meaningful
    /// for an operation that reads one row and produces one.
    pub fn stage(self) -> Option<RowStage> {
        use Prim::*;
        Some(match self {
            Where => RowStage::Where,
            Unnest => RowStage::Unnest,
            Select => RowStage::Select,
            Update => RowStage::Update,
            Omit => RowStage::Omit,
            RequirePresent => RowStage::Present,
            Prefix => RowStage::Prefix,
            Rename => RowStage::Rename,
            Suffix => RowStage::Suffix,
            AggStage => RowStage::Agg,
            Order => RowStage::Order,
            Limit => RowStage::Limit,
            Offset => RowStage::Offset,
            Distinct => RowStage::Distinct,
            Table | Param | Values | In | Lift | Join | Set | MarkExists | Group | Grouping
            | SortKey | NullsFirst | ArrayAggBy | Filtered | DistinctAgg | Over | ListOp => {
                return None
            }
        })
    }

    pub fn arity(self) -> usize {
        use Prim::*;
        match self {
            Group | NullsFirst | Values | Param => 1,
            Where | Unnest | Select | Update | Omit | RequirePresent | AggStage | Order | Limit
            | Offset | Table | Prefix | Suffix | Lift | Grouping | SortKey => 2,
            Distinct => 1,
            In => 2,
            Join | MarkExists | Rename => 3,
            Filtered | Over | ArrayAggBy | ListOp => 2,
            DistinctAgg => 1,
            Set => 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PRIMS;

    /// The kernel ledger lists every primitive, and nothing else.
    ///
    /// The budget is the page, not a number: a new primitive costs a row in
    /// `docs/KERNEL.md` that says why no prelude equation covers it, so adding
    /// one is a deliberate bookmark of the kernel rather than a quiet one.
    /// A contract primitive is a stage or a combine, and never a plain leaf.
    ///
    /// `has_stage_contract` and `Prim::stage` are different sets (a `rename` is
    /// a stage typed by its signature; a join is a combine with a contract), so
    /// the one thing they must agree on is that a contract is never claimed by
    /// something that is neither.
    #[test]
    fn every_contract_is_a_stage_or_a_combine() {
        for (name, prim) in PRIMS {
            if let Some(contract) = prim.contract() {
                assert!(
                    prim.stage().is_some() || contract.is_combine(),
                    "`{name}` has a stage contract but is neither a stage nor a combine"
                );
            }
        }
    }

    #[test]
    fn the_kernel_ledger_lists_every_primitive() {
        let ledger = include_str!("../../../docs/KERNEL.md");
        let listed: std::collections::BTreeSet<&str> = ledger
            .lines()
            .filter_map(|line| {
                let row = line.strip_prefix("| `")?;
                let end = row.find('`')?;
                Some(&row[..end])
            })
            .collect();
        let actual: std::collections::BTreeSet<&str> =
            PRIMS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            listed, actual,
            "docs/KERNEL.md must list every primitive in `PRIMS`, and nothing else"
        );
    }
}
