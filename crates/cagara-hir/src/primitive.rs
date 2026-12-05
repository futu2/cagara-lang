//! Static declarations for the language's built-in primitives.
//!
//! Primitive implementations belong to source elaboration. This module only
//! describes the names and type-level classification data used by resolution
//! and type checking.

use crate::ir::{JoinKind, SetKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prim {
    Table,
    Where,
    /// `unnest xs`: the input rows, one per element of the list.
    Unnest,
    /// `lift x f`: apply `f` to the value inside a `maybe`, keeping `nothing`.
    Lift,
    Select,
    Update,
    Omit,
    MapValue,
    Prefix,
    Suffix,
    AggStage,
    Order,
    Limit,
    Offset,
    Distinct,
    In,
    Join(JoinKind),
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
    ("__where", Prim::Where),
    ("__lift", Prim::Lift),
    ("__unnest", Prim::Unnest),
    ("__select", Prim::Select),
    ("__update", Prim::Update),
    ("__omit", Prim::Omit),
    ("__mapValue", Prim::MapValue),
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
    ("__innerJoin", Prim::Join(JoinKind::Inner)),
    ("__leftJoin", Prim::Join(JoinKind::Left)),
    ("__rightJoin", Prim::Join(JoinKind::Right)),
    ("__fullJoin", Prim::Join(JoinKind::Full)),
    ("__markExists", Prim::MarkExists),
    ("__set", Prim::Set),
    ("__group", Prim::Group),
    ("__grouping", Prim::Grouping),
    ("__sortKey", Prim::SortKey),
    ("__nullsFirst", Prim::NullsFirst),
    ("__arrayAggBy", Prim::ArrayAggBy),
    ("__rename", Prim::Rename),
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
        _ => &[],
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

impl Prim {
    /// These stages have a compiler-side contract as well as a declaration.
    pub fn has_stage_contract(self) -> bool {
        use Prim::*;
        matches!(
            self,
            Where | Select | Update | AggStage | Join(_) | Set | Omit | Prefix | Suffix | MapValue
        )
    }

    pub fn arity(self) -> usize {
        use Prim::*;
        match self {
            Group | NullsFirst => 1,
            Where | Unnest | Select | Update | Omit | AggStage | Order | Limit | Offset | Table
            | Prefix | Suffix | MapValue | Lift | Grouping | SortKey => 2,
            Distinct => 1,
            In => 2,
            Join(_) | MarkExists | Rename => 3,
            Filtered | Over | ArrayAggBy => 2,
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
