//! Type representation: [`Ty`], the kind / witness / marker enums,
//! the constraint language, schemes, and the small `Ty` constructors.
//!
//! Split out of the single `check.rs` for readability only: whole items and
//! whole `Checker` methods were moved, and no logic was changed.

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Ty {
    Var(u32),
    /// Type variable from a signature; unifies only with itself.
    Rigid(u32, String),
    /// A **per-use** index variable, written `??r` (a row) or `??g` (a phase).
    ///
    /// The two sigils are the two modes, and they mean the same thing for either
    /// index:
    ///
    /// * `?r` / `?g` — **one** index, shared by every mention. A helper taking
    ///   `expr ?g ?r date` reads one row, so using it on both sides of a join fails:
    ///   the two sides are different rows.
    /// * `??r` / `??g` — **each mention** gets its own. `freshen_poly` replaces
    ///   every mention with a fresh variable (following the variable it is bound
    ///   to first), so two mentions are independent by construction, including
    ///   two `??r` written in the *same* annotation. The marker itself is not a
    ///   variable: it has no identity to match, and it never unifies with
    ///   another marker.
    ///
    /// The kind is what the marker quantifies: `Kind::Row` for `??r`, `Kind::Phase`
    /// for `??g`. Carrying it here rather than assuming a row is what lets a
    /// scalar helper's phase be per-use, which is exactly what the prelude meant
    /// before the phase was written down: `sum : expr ??g ?r int -> …` takes its
    /// argument at whatever phase each call site is in.
    ///
    /// The id names the marker inside one annotation. It is a *label*, not an
    /// identity: `freshen_poly` gives each mention its own index whatever the id
    /// says, and the id is only there for the overload fingerprint and for a
    /// diagnostic to say which marker it is. Two annotations never share one,
    /// because the counter is one per checker.
    Poly(u32, String, Kind),
    /// A quantified variable of a type scheme (index into `Scheme::gens`).
    /// Schemes use these instead of arena variables, so they stand alone.
    Gen(u32),
    Con(&'static str, Vec<Ty>),
    /// A type-level number: the precision or the scale of `decimal p s`.
    ///
    /// It needs its own variant rather than a `Con` because `Con`'s name is
    /// `&'static str`, and a precision is not one of a closed set of names. It
    /// is not a type on its own — `conv` only produces it as a `decimal`
    /// argument — and it unifies by equality like any other constructor.
    Nat(u32),
    Fun(Box<Ty>, Box<Ty>),
    /// Fields plus a tail (`Empty`, a variable, or a rigid variable).
    Row(Vec<(String, Ty)>, Box<Ty>),
    Empty,
    /// Key mapping over a row: applies a key transformation to every field
    /// label. The mapper is itself a type-level symbol of kind `KeyMap`: a
    /// `Con` naming a constructor (`KeyMapPrefix "s"`, `KeyMapSuffix "s"`,
    /// `KeyMapCompose f g`, `KeyMapId`), or a *variable* when a signature is
    /// polymorphic in the mapping.
    ///
    /// A variable mapper is what lets `prefix p` be written for a lambda
    /// parameter `p`: the term is retained with the variable in place, and
    /// reduces once the variable is bound to a constructor.
    MapKey(Box<Ty>, Box<Ty>),
    /// The affix of a prefix/suffix mapper: a `Con` head plus the literal
    /// string, since `Con` names are static and an affix is not.
    KeyAffix(&'static str, String),
    /// A type-level row operation that is **stuck** on an open operand.
    ///
    /// `merge ?r ?s` cannot compute while both sides are variables, so the term
    /// waits; it reduces once an operand has fields. That is what a normalizer
    /// calls a neutral term, and it is one variant rather than one per operation
    /// because `merge`, `mapValue` and `removeKey` all wait for the same reason.
    ///
    /// The functions are closed and first-order: there is no `type` declaration
    /// and `CONS` is a static table, so a user cannot introduce one that this
    /// would have to interpret.
    Stuck(RowOp, Vec<Ty>),
    /// A string literal used as a type: the type of `"k"` in `symbol ?k`. It
    /// unifies only with the identical literal, so `symbol ?k` is an ordinary
    /// `Type` variable that the call site binds to `Sym("k")`.
    Sym(String),
}

/// The type-level functions whose result is a row, and which can therefore get
/// stuck on an operand that is still a variable.
///
/// One tag per function rather than one `Ty` variant per function. The rows these
/// operate on are maps, so each is a function on a map; a function applied to an
/// unknown is a *neutral term*, and a neutral term is one shape whatever the
/// function was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RowOp {
    /// `merge a b` — union of two rows, right wins on a name collision.
    Merge,
    /// `joinOverlay l r` — union where a name **both** rows have is renamed
    /// `right_<name>` in the right operand instead of shadowed.
    ///
    /// A join keeps both sides reachable, so a shared column cannot be dropped
    /// and cannot shadow: the left keeps its name and the right is renamed. That
    /// is a different function from `merge`, not a variant of it — `merge` is the
    /// right-biased union `update` needs, and a query that used it for a join
    /// would silently lose a column.
    ///
    /// The left operand comes first because the rename *depends on it*: which
    /// names collide is decided by the left row, so this is not commutative.
    JoinOverlay,
    /// `mapValue w r` — apply the value wrapper `w` to every field of `r`.
    ///
    /// `w` is a `Sym` naming one of `reduce::value_map_of`'s wrappers, so the
    /// operation carries its wrapper as a label and the function is recovered
    /// from that label. Nothing is lost by keeping it in the operands instead of
    /// a `ValueMap`.
    MapValue,
    /// `removeKey k r` — drop the field `k` from `r`.
    Remove,
    /// `present k r` — change the `maybe a` field `k` in `r` to `a`.
    ///
    /// The row former the `requirePresent` stage states: the column keeps its
    /// position and the rest of the row is untouched, so this is a *refinement*
    /// of `r` rather than a new row. It is a `RowOp` and not a `KeyMap` for the
    /// reason `rename` is a `KeyMap` and not this: a mapper sees one name at a
    /// time and cannot change a type, and a refinement sees one type and does
    /// not change names.
    Present,
}

/// A type-level row operation that could not be reduced because an operand is
/// still a variable — a neutral term.
///
/// `args` are the operands in source order. The function `op` names is applied by
/// [`apply_row_op`], which reconstructs the term through the operation's own
/// smart constructor: it reduces when the operands now allow it and returns the
/// same neutral term otherwise.
pub(crate) fn stuck(op: RowOp, args: Vec<Ty>) -> Ty {
    Ty::Stuck(op, args)
}

/// Re-apply the function a neutral term names to its operands.
///
/// Returns the reduced row when the operands allow it, and the same neutral term
/// when they do not. This is the one place a `Stuck` is turned back into an
/// application, so `whnf` and `zonk` — the two entry points that re-try a term
/// once more of it is known — cannot come to disagree about which operation
/// reduces under what conditions. A term whose operands were unknown when it was
/// built is the common case: a pipeline's left side arrives after the stage
/// that names it.
pub(crate) fn apply_row_op(op: RowOp, args: Vec<Ty>) -> Ty {
    let two = match args.len() {
        2 => (args[0].clone(), args[1].clone()),
        _ => return stuck(op, args),
    };
    match op {
        RowOp::Merge => merge_rows(two.0, two.1),
        RowOp::JoinOverlay => join_overlay(two.0, two.1),
        RowOp::MapValue => map_value(two.0, two.1),
        RowOp::Remove => remove_key(two.0, two.1),
        RowOp::Present => present_field(two.0, two.1),
    }
}

/// Key mapping witnesses: closed, first-order transformations on field names.
///
/// A mapper is a type-level symbol of kind `KeyMap` (see [`Kind`]), not a value.
/// The set is *closed* and *finite*: `id`, the two value-carrying constructors
/// `prefix`/`suffix`, and composition. Because it holds no syntax and no
/// closures, `normalize` can reduce it to a normal form and `reduce_mapkey` can
/// apply it without any interpreter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyMap {
    /// Identity: leaves all names unchanged.
    Id,
    /// Prefix: adds a string before each name.
    Prefix(String),
    /// Suffix: adds a string after each name.
    Suffix(String),
    /// Composition: apply the first mapper, then the second.
    Compose(Box<KeyMap>, Box<KeyMap>),
    /// Rename one key, leave the rest: `rename "years" "age"` on a whole row.
    ///
    /// It is a `KeyMap` rather than a new kind of stage because that is what it
    /// is — a function of a column's *name*. The alternative, a former that
    /// removes a key and adds one carrying another key's type, has no spelling in
    /// this type language at all: there is no "the type of column `k` in row `r`"
    /// term, so such a former would have to reach into the row it rewrites.
    Rename(String, String),
}

/// The string inside a `KeyAffix`, for the mappers that carry two of them.
fn affix_text(t: &Ty) -> Option<String> {
    match t {
        Ty::KeyAffix(_, s) => Some(s.clone()),
        _ => None,
    }
}

impl KeyMap {
    /// The type-level symbol for this mapper. The encodings are `Con`s plus
    /// `Ty::KeyAffix` for the string-carrying constructors, so a mapper can sit
    /// in a `Ty` next to a variable of the same kind.
    pub(crate) fn to_ty(&self) -> Ty {
        match self {
            KeyMap::Id => con("KeyMapId"),
            KeyMap::Prefix(s) => Ty::KeyAffix("KeyMapPrefix", s.clone()),
            KeyMap::Suffix(s) => Ty::KeyAffix("KeyMapSuffix", s.clone()),
            KeyMap::Compose(f, g) => Ty::Con("KeyMapCompose", vec![f.to_ty(), g.to_ty()]),
            // Two affixes, the same shape `Compose` uses: a `Con` with one
            // argument per label.
            KeyMap::Rename(from, to) => Ty::Con(
                "KeyMapRename",
                vec![
                    Ty::KeyAffix("KeyAffix", from.clone()),
                    Ty::KeyAffix("KeyAffix", to.clone()),
                ],
            ),
        }
    }

    /// Recover a mapper from a type-level symbol. `None` when the symbol is a
    /// variable, which has no closed form — the term is retained until that
    /// variable is bound.
    pub(crate) fn of_ty(t: &Ty) -> Option<KeyMap> {
        match t {
            Ty::Con("KeyMapId", a) if a.is_empty() => Some(KeyMap::Id),
            Ty::KeyAffix("KeyMapPrefix", s) => Some(KeyMap::Prefix(s.clone())),
            Ty::KeyAffix("KeyMapSuffix", s) => Some(KeyMap::Suffix(s.clone())),
            Ty::Con("KeyMapCompose", a) if a.len() == 2 => Some(
                KeyMap::Compose(
                    Box::new(KeyMap::of_ty(&a[0])?),
                    Box::new(KeyMap::of_ty(&a[1])?),
                )
                .normalize(),
            ),
            // `rename "to" "from"`, both labels known.
            Ty::Con("KeyMapRename", a) if a.len() == 2 => {
                Some(KeyMap::Rename(affix_text(&a[0])?, affix_text(&a[1])?))
            }
            _ => None,
        }
    }

    /// Decode a label-driven mapper, `labelPrefix (Sym s)` / `labelSuffix
    /// (Sym s)`, once its label is a literal. This is the form `prependSym k`
    /// / `appendSym k` take while `k` is still a variable: it becomes an
    /// ordinary prefix or suffix mapper when the label is bound.
    ///
    /// `None` while the label is open, so the term stays retained exactly as a
    /// variable mapper does.
    pub(crate) fn of_label_ty(t: &Ty) -> Option<KeyMap> {
        match t {
            Ty::Con("labelPrefix", a) if a.len() == 1 => match &a[0] {
                Ty::Sym(s) => Some(KeyMap::Prefix(s.clone())),
                _ => None,
            },
            Ty::Con("labelSuffix", a) if a.len() == 1 => match &a[0] {
                Ty::Sym(s) => Some(KeyMap::Suffix(s.clone())),
                _ => None,
            },
            // `renameSym ?to ?from`, once both labels are bound.
            Ty::Con("labelRename", a) if a.len() == 2 => match (&a[0], &a[1]) {
                (Ty::Sym(f), Ty::Sym(t)) => Some(KeyMap::Rename(f.clone(), t.clone())),
                _ => None,
            },
            _ => None,
        }
    }

    /// Apply this key map to a single field name.
    ///
    /// Total: defined for every name, including names not yet known. That is
    /// what makes `keyMap` reducible on an open row when the row is later
    /// bound, and it is why this layer needs no closed-row restriction.
    pub(crate) fn apply(&self, name: &str) -> String {
        match self {
            KeyMap::Id => name.to_string(),
            KeyMap::Prefix(p) => format!("{}{}", p, name),
            KeyMap::Suffix(s) => format!("{}{}", name, s),
            KeyMap::Compose(f, g) => g.apply(&f.apply(name)),
            // The one mapper whose result depends on *which* key it sees, which
            // is exactly what a `KeyMap` is handed.
            KeyMap::Rename(from, to) => {
                if name == from {
                    to.clone()
                } else {
                    name.to_string()
                }
            }
        }
    }

    /// Reduce to a normal form: eliminate `Id`, reassociate `Compose` to the
    /// right, and fuse adjacent same-constructor chains.
    ///
    /// The fusion laws hold for all strings, so they are sound:
    ///   `Prefix a` then `Prefix b` = `Prefix (a <> b)`
    ///   `Suffix a` then `Suffix b` = `Suffix (b <> a)`   (note the order)
    pub(crate) fn normalize(self) -> KeyMap {
        match self {
            KeyMap::Compose(f, g) => {
                let f = f.normalize();
                let g = g.normalize();
                match (f, g) {
                    (KeyMap::Id, x) | (x, KeyMap::Id) => x,
                    (KeyMap::Prefix(a), KeyMap::Prefix(b)) => KeyMap::Prefix(format!("{a}{b}")),
                    (KeyMap::Suffix(a), KeyMap::Suffix(b)) => KeyMap::Suffix(format!("{b}{a}")),
                    (f, g) => KeyMap::Compose(Box::new(f), Box::new(g)),
                }
            }
            // A nested compose on the left is flattened by the recursive call
            // above, so the only remaining work is normalizing both sides.
            other => other,
        }
    }
}

/// Value-level type wrapper: applies a uniform transformation to field types.
/// First-order only: no arrow kinds, just specific wrappers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ValueMap {
    /// Identity: leaves types unchanged.
    Id,
    /// Wrap each field type in `maybe`.
    AsNullable,
    /// Wrap each field type in `list`.
    AsList,
}

impl ValueMap {
    /// Apply this value map to a single field type.
    pub(crate) fn apply(&self, ty: Ty) -> Ty {
        match self {
            ValueMap::Id => ty,
            ValueMap::AsNullable => match ty {
                // maybe (maybe t) = maybe t (idempotent)
                Ty::Con("maybe", _) => ty,
                _ => maybe(ty),
            },
            ValueMap::AsList => list(ty),
        }
    }

    /// The same wrapper at the *closed* level, for a reader that has only
    /// [`ScalarType`]s (the scheme views). One rule, two domains: a second
    /// spelling here is how a signature's columns and the row the reducer
    /// produces could come to disagree about a wrapper.
    pub(crate) fn apply_scalar(&self, ty: ScalarType) -> ScalarType {
        match self {
            ValueMap::Id => ty,
            ValueMap::AsNullable => match ty {
                // maybe (maybe t) = maybe t (idempotent)
                ScalarType::Maybe(_) => ty,
                _ => ScalarType::maybe(ty),
            },
            ValueMap::AsList => ScalarType::List(Box::new(ty)),
        }
    }
}

pub(crate) fn con(n: &'static str) -> Ty {
    Ty::Con(n, vec![])
}

pub(crate) fn fun(a: Ty, b: Ty) -> Ty {
    Ty::Fun(Box::new(a), Box::new(b))
}

pub(crate) fn query(r: Ty) -> Ty {
    Ty::Con("query", vec![r])
}

pub(crate) fn expr(p: Ty, r: Ty, a: Ty) -> Ty {
    Ty::Con("expr", vec![p, r, a])
}

/// Strip the `expr` wrapper from one field's type, which is what a projection's
/// output row holds for that field.
///
/// `fields` and `output` are the same information: `output` is `fields` with
/// `expr g r _` removed from every field, so
///
/// ```text
/// fields = { a = expr {x, y} int, b = expr {x, y} float }
/// output = { a = int,              b = float }
/// ```
///
/// A field is `expr` when it reads a column, and a plain scalar when it is a
/// literal (`select { n = 1 }`) or a list literal — those carry no row, so
/// stripping is the identity. Anything else is not a valid projection field and
/// `step_expr_row` reports it; this returns `None` so the caller keeps the
/// message rather than inventing a type here.
///
/// **Test-only.** `step_expr_row` performs the same step inline, inside the
/// loop where it also builds the error messages and suggestions, so it cannot
/// call this without losing them. The function exists to state the invariant in
/// one place and to check it, not to be the implementation.
#[cfg(test)]
pub(crate) fn strip_expr(t: &Ty) -> Option<Ty> {
    match t {
        Ty::Con("expr", a) if a.len() == 3 => Some(a[2].clone()),
        Ty::Con("list", _) => Some(t.clone()),
        Ty::Con(s, args) if args.is_empty() && crate::check::reduce::SCALARS.contains(s) => {
            Some(t.clone())
        }
        _ => None,
    }
}

/// `merge l r` — the union of two rows, reduced when it can be.
///
/// A row is a map: `merge` is its union, with the right row winning on a name
/// collision. Written as a **smart constructor** so a merge of two known rows is
/// the row itself rather than a `Merge` node waiting to be reduced — the row
/// operations are functions on maps, not type formers that happen to be lazy.
///
/// It stays a `Merge` node in exactly one case: an operand is still open (`?r`
/// from a signature, or a rigid variable). There is no row to compute then, and
/// the node records what to compute once the operands are known.
pub(crate) fn merge_rows(l: Ty, r: Ty) -> Ty {
    match crate::check::reduce::reduce_merge(&l, &r) {
        Some(merged) => merged,
        // Stuck: one operand is still a variable. The neutral term records the
        // function and its operands; `whnf` applies it once they are known.
        None => stuck(RowOp::Merge, vec![l, r]),
    }
}

/// `joinOverlay l r` — the row a join produces, reduced when both sides are known.
///
/// The left keeps its fields under their names, in its own order. A right field
/// whose name the left already has is renamed `right_<name>` (and again, with
/// another `right_` prefix, if that is taken too — see `rules::renamed`), then
/// appended in the right's order.
///
/// Stuck when either side is open, for the same reason `merge_rows` is: there is
/// no row to compute from a variable. The name-collision set depends on the left,
/// so this is not `merge` and cannot be built from it.
pub(crate) fn join_overlay(l: Ty, r: Ty) -> Ty {
    let (lf, lt) = match &l {
        Ty::Row(fs, t) => (fs.clone(), (**t).clone()),
        Ty::Empty => (vec![], Ty::Empty),
        _ => return stuck(RowOp::JoinOverlay, vec![l, r]),
    };
    let (rf, rt) = match &r {
        Ty::Row(fs, t) => (fs.clone(), (**t).clone()),
        Ty::Empty => (vec![], Ty::Empty),
        _ => return stuck(RowOp::JoinOverlay, vec![l, r]),
    };
    // Both tails have to be closed for the collision set to be final.
    if !matches!(lt, Ty::Empty) || !matches!(rt, Ty::Empty) {
        return stuck(RowOp::JoinOverlay, vec![l, r]);
    }
    let tail = Ty::Empty;
    Ty::Row(crate::rules::join_columns(&lf, &rf), Box::new(tail))
}

/// `mapValue w r` — every field of `r` wrapped by the wrapper the label `w` names.
///
/// Stuck when `w` is not yet a `Sym` (a signature's mapper variable) or when `r`
/// is open: neither the wrapper nor the fields are known then.
pub(crate) fn map_value(w: Ty, r: Ty) -> Ty {
    // One rule, in `reduce`: the checker and the stage node both read it, and a
    // second spelling here is how they could come to disagree about a wrapper.
    match crate::check::reduce::reduce_mapvalues(&w, &r) {
        Some(reduced) => reduced,
        None => stuck(RowOp::MapValue, vec![w, r]),
    }
}

/// `removeKey k r` — `r` without the field `k`.
///
/// Stuck until `k` is a `Sym` and `r` is a closed row that contains it. A missing
/// label is not an error here: the stage that registered the removal reports it,
/// so this returns the stuck term and leaves the message to the caller.
pub(crate) fn remove_key(k: Ty, r: Ty) -> Ty {
    match crate::check::reduce::reduce_removekey(&k, &r) {
        Some(reduced) => reduced,
        None => stuck(RowOp::Remove, vec![k, r]),
    }
}

/// `present k r` — `r` with its nullable field `k` made non-null.
///
/// Stuck when the operands do not allow the rewrite yet *or* when the operation
/// cannot apply at all: a missing column and a column that is already non-null
/// are both the `requirePresent` stage's own error, reported by `Cons::Present`.
/// A smart constructor reached from `apply_row_op`/`to_ty` has no way to report
/// either, so it must not turn them into a silently different row.
pub(crate) fn present_field(k: Ty, r: Ty) -> Ty {
    match crate::check::reduce::reduce_present(&k, &r) {
        Ok(Some(reduced)) => reduced,
        _ => stuck(RowOp::Present, vec![k, r]),
    }
}

/// Turn a row schema into the type of its records.
pub(crate) fn record(schema: Ty) -> Ty {
    Ty::Con("row", vec![schema])
}

/// Keep the introduction form for bidirectional checking. Normalization
/// applies the mapper once its value schema is known.
pub(crate) fn mapped_record(grade: Ty, input: Ty, values: Ty) -> Ty {
    record(stuck(
        RowOp::MapValue,
        vec![Ty::Con("expr", vec![grade, input]), values],
    ))
}

pub(crate) fn expr_map(t: &Ty) -> Option<(&Ty, &Ty, &Ty)> {
    let Ty::Con("row", args) = t else { return None };
    let [schema] = args.as_slice() else {
        return None;
    };
    let Ty::Stuck(RowOp::MapValue, parts) = schema else {
        return None;
    };
    let [Ty::Con("expr", indices), values] = parts.as_slice() else {
        return None;
    };
    let [grade, input] = indices.as_slice() else {
        return None;
    };
    Some((grade, input, values))
}

/// Recognize the same expected record before *or after* row normalization.
/// Thus writing out a closed expression schema does not change its rule
/// for introduction (constant lifting and inferring a shared phase).
pub(crate) fn expr_row_parts(t: &Ty) -> Option<(Ty, Ty, Ty)> {
    if let Some((g, r, s)) = expr_map(t) {
        return Some((g.clone(), r.clone(), s.clone()));
    }
    let Ty::Con("row", args) = t else { return None };
    let [Ty::Row(fs, tail)] = args.as_slice() else {
        return None;
    };
    if **tail != Ty::Empty {
        return None;
    }
    let Ty::Con("expr", indices) = &fs.first()?.1 else {
        return None;
    };
    let [g, r, _] = indices.as_slice() else {
        return None;
    };
    let values = fs
        .iter()
        .map(|(name, t)| match t {
            Ty::Con("expr", args) => match args.as_slice() {
                [p, input, value] if p == g && input == r => Some((name.clone(), value.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some((g.clone(), r.clone(), row(values, Ty::Empty)))
}

/// `maybe a` — a column or value that may be SQL NULL.
///
/// A constructor like `list`/`expr`/`query` rather than a bare
/// `Ty::Con("maybe", vec![..])`, because `maybe` is written in six places and
/// comparing its spelling across them is how a reader checks they agree.
/// `maybe a`, with `maybe` idempotent: `maybe (maybe a)` is `maybe a`.
///
/// The constructor is the one place every wrapper goes through — a signature's
/// `maybe`, `mapValue (AsNullable)`, a join's null-extended side — so idempotence
/// stated here is idempotence everywhere. It is a law of the type, not a
/// simplification applied at one call site: `ScalarType::maybe` and
/// `ValueMap::apply` already say the same thing, and a third spelling that
/// recursed (`maybe (maybe string)` out of a left join over a nullable column) is
/// what this removes.
pub(crate) fn maybe(a: Ty) -> Ty {
    match a {
        Ty::Con("maybe", _) => a,
        other => Ty::Con("maybe", vec![other]),
    }
}

pub(crate) fn list(a: Ty) -> Ty {
    Ty::Con("list", vec![a])
}

pub(crate) fn sortkey(r: Ty) -> Ty {
    Ty::Con("sortkey", vec![r])
}

/// `join l r` — the row a join predicate sees: both sides, kept apart.
///
/// Only a join predicate's row is this shape, which is what makes "`bool` here
/// accepts `maybe bool`" decidable from the row alone (see the coercion rules
/// in `docs/research/TYPE-SYSTEM-SPEC.md` §5.2).
pub(crate) fn join(l: Ty, r: Ty) -> Ty {
    Ty::Con("join", vec![l, r])
}

pub(crate) fn row(fs: Vec<(String, Ty)>, tail: Ty) -> Ty {
    Ty::Row(fs, Box::new(tail))
}

/// Kinds separate types from rows and key/value mappers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Type,
    Row,
    /// The four phases, `const` / `row` / `agg` / `win`.
    ///
    /// A kind of its own rather than a family of `Type` constructors: `expr`
    /// takes a phase in its first slot, and `expr int r a` must be rejected as
    /// ill-kinded rather than accepted and then found meaningless. See
    /// `docs/research/CORE-CALCULUS-V2.md` §1.2.
    Phase,
    KeyMap,
    ValueMap,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cons {
    /// `where pred`: pred is a row-phase bool expression over `row`.
    Filter { pred: Ty, row: Ty },
    /// A column read: `row` must have a field named `label` whose type is
    /// `value`.
    ///
    /// This is a **requirement**, not an equation that builds the row. A field
    /// read used to bind its row to `{ label = value | ?tail }` immediately,
    /// which fixed the column's position before the stage's subject was
    /// checked: `users & where (.age > 1)` then printed `{ age, id, name,
    /// active }` while its SQL selected `id, name, age, active`. Queuing the
    /// requirement lets the subject's closed row decide the order, and the
    /// check happens when that row is known (it can also stay open in a
    /// helper's scheme, where the requirement travels with the scheme).
    Field {
        label: String,
        value: Ty,
        row: Ty,
        /// The projection field the read sits in, when it is directly inside a
        /// record literal (`select { y = upper .id }` names `y`). Diagnostics
        /// keep both names: the field to edit and the column it reads.
        owner: Option<String>,
    },
    /// The projection stages require at least one output column.
    NonEmpty(Ty),
    /// Pointwise checking against `row (mapValue (expr grade input) output)`.
    ExprRow {
        fields: Ty,
        input: Ty,
        output: Ty,
        grade: Ty,
    },
    /// Join predicate over `join left right`.
    JoinOn { pred: Ty, left: Ty, right: Ty },
    /// Output columns of a join: left, then the right columns the left does not
    /// have, with a colliding right name renamed. `nullable`: whether the left /
    /// right columns become `maybe`.
    JoinOut {
        left: Ty,
        right: Ty,
        out: Ty,
        nullable: (bool, bool),
    },
    /// Set operations require both inputs to expose the same row.
    /// The two operands of a set operation, in **source** order.
    ///
    /// There is no `out` field: a set operation answers with its left operand's row,
    /// so the output *is* that variable rather than one unified with it. Unifying two
    /// fresh variables is ambiguous in direction — and it was the ambiguity, not the
    /// naming, that made `a & union b` report `b`'s column order while its SQL
    /// emitted `a`'s.
    Set { left: Ty, right: Ty },
    /// `(e : ty)`: `inner` must be `want`, once the row `inner` was written
    /// against is known.
    ///
    /// Deferred for the same reason [`Cons::Lit`] is: a field's type is
    /// `expr ?g ?r ?a`, and `?r` is pinned by the enclosing stage. Comparing it with
    /// the annotation immediately would reject `(.a : int)` on a program that is
    /// perfectly well typed.
    Ascribe { inner: Ty, want: Ty },
    /// A literal of scalar type `lit` used where `target` is expected, once
    /// `target` is known (int widens to float, string to date / timestamp).
    Lit { lit: &'static str, target: Ty },
    /// `omit "k"`: the stage's own rule, `input ~ { k : t | output }`. The
    /// label is a type (`symbol ?k`, bound to the literal's `Sym` at the use),
    /// so the equation travels in the definition's scheme and every use
    /// instantiates it with fresh variables. The missing-column error is
    /// reported by this constraint, which is the operation that owns it.
    Omit { label: Ty, input: Ty, output: Ty },
    /// `requirePresent .k`: the stage's own rule, `output ~ present ?k input`.
    ///
    /// Same shape as [`Cons::Omit`]: the label arrives as the signature's
    /// `columnLabel ?k` bound to the field the use site named, so the equation
    /// travels in the definition's scheme and every use instantiates it with
    /// fresh variables. A column that is absent — or present and already
    /// non-null — is reported by this constraint, which is the operation that
    /// owns it.
    Present { label: Ty, input: Ty, output: Ty },
    /// Use of an overload set at type `target`.
    Overload {
        name: String,
        module: usize,
        cands: Vec<usize>,
        target: Ty,
        origin: Origin,
    },
}

/// Where an overload's choice is recorded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Origin {
    /// Use site (see `encode`) in the definition being checked.
    Site(u32),
    /// Hole index of a generalized definition (replaced on instantiation).
    Hole(usize),
}

/// A resolved overload use: a candidate, or a hole of the enclosing
/// definition (filled differently at each of its uses).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Def(usize, usize),
    Hole(usize),
}

/// The implementation chosen for a use and its instantiated result. For a
/// hole, both pieces of evidence are supplied by the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct OverloadUse {
    pub hole: usize,
    pub choice: Choice,
    pub(crate) instance: Instance,
}

type PendingChoices = HashMap<(u32, usize), (Choice, PendingInstance)>;

/// Scalar-type mirror of a `Ty`, for the checked layer.
///
/// `Ty` is the *inference* representation: variables, rigids, schemes, and
/// open rows. Later phases need the *result* of inference instead — a closed,
/// printable scalar type — so `CheckedExpr.ty` is this type, not a `Ty`. The
/// conversion lives here because it is the only module where `Ty` is visible.
///
/// Visibility is `pub(crate)`, not `pub`: `Ty` is an implementation detail of
/// inference and the checked layer lives in this crate. `check/mod.rs`
/// re-exports these for `crate::checked`.
pub(crate) fn ty_to_scalar(t: &Ty) -> ScalarType {
    match t {
        // A variable that reaches here was never solved. "Unknown" is the
        // honest answer: the rest of the definition is already reported.
        Ty::Var(_)
        | Ty::Rigid(..)
        | Ty::Gen(_)
        | Ty::Sym(_)
        | Ty::Nat(_)
        | Ty::Poly(..)
        | Ty::Stuck(..) => ScalarType::Unknown,
        Ty::Con(name, args) => match (*name, args.len()) {
            ("int", 0) => ScalarType::Int,
            ("float", 0) => ScalarType::Float,
            ("string", 0) => ScalarType::String,
            ("bool", 0) => ScalarType::Bool,
            ("date", 0) => ScalarType::Date,
            ("timestamp", 0) => ScalarType::Timestamp,
            ("json", 0) => ScalarType::Json,
            ("decimal", 2) => match (&args[0], &args[1]) {
                (Ty::Nat(precision), Ty::Nat(scale)) => ScalarType::Decimal {
                    precision: *precision,
                    scale: *scale,
                },
                // A `decimal` whose parameters never resolved cannot be built
                // (`conv` requires two numbers), so this is a variable that is
                // still open; "unknown" is the honest answer.
                _ => ScalarType::Unknown,
            },
            ("maybe", 1) => ScalarType::maybe(ty_to_scalar(&args[0])),
            ("list", 1) => ScalarType::List(Box::new(ty_to_scalar(&args[0]))),
            _ => ScalarType::Unknown,
        },
        Ty::Fun(..) | Ty::Row(..) | Ty::Empty | Ty::MapKey(..) | Ty::KeyAffix(..) => {
            ScalarType::Unknown
        }
    }
}

/// Fields of a row type, or of the row inside `query ?r`.
///
/// The row terms a definition's scheme may still carry (`merge`, `mapValue`)
/// are reduced here rather than in the checked layer, so the checked layer
/// never has to know how the checker represents them.
pub(crate) fn ty_fields(t: &Ty) -> Vec<(String, ScalarType)> {
    match t {
        Ty::Row(fs, _) => fs
            .iter()
            .map(|(n, t)| (n.clone(), ty_to_scalar(t)))
            .collect(),
        Ty::Con("query", args) if args.len() == 1 => ty_fields(&args[0]),
        // A neutral term is read through its operands, at the closed level: the
        // columns it will produce do not depend on whether the operation has
        // been applied yet.
        Ty::Stuck(op, args) if args.len() == 2 => match op {
            // The overlay rule is the reducer's, at the closed level.
            RowOp::Merge => overlay(ty_fields(&args[0]), ty_fields(&args[1])),
            // A join keeps both sides: a shared name is *renamed*, not
            // overwritten, so this is `join_columns` and not `overlay`.
            RowOp::JoinOverlay => {
                crate::rules::join_columns(&ty_fields(&args[0]), &ty_fields(&args[1]))
            }
            // A wrapper is a label: a `Sym` names one, and an open label is not
            // known yet, so the columns are the input's until it is. The wrapping
            // itself is the mapper's own rule, at the closed level.
            RowOp::MapValue => {
                let fields = ty_fields(&args[1]);
                match value_map_of_label(&args[0]) {
                    Some(vm) => fields
                        .into_iter()
                        .map(|(n, t)| (n, vm.apply_scalar(t)))
                        .collect(),
                    None => fields,
                }
            }
            // `removeKey k r` keeps every column but `k`.
            RowOp::Remove => match &args[0] {
                Ty::Sym(k) => ty_fields(&args[1])
                    .into_iter()
                    .filter(|(n, _)| n != k)
                    .collect(),
                _ => ty_fields(&args[1]),
            },
            // `present k r` keeps every column and name; only `k`'s type changes,
            // from `maybe a` to `a`. A label that is not bound yet leaves the
            // columns as they are, exactly as the reducer waits for it.
            RowOp::Present => {
                let mut fields = ty_fields(&args[1]);
                if let Ty::Sym(k) = &args[0] {
                    for (name, value) in &mut fields {
                        if name == k {
                            if let ScalarType::Maybe(inner) = value.clone() {
                                *value = *inner;
                            }
                        }
                    }
                }
                fields
            }
        },
        _ => vec![],
    }
}

/// What a definition's scheme *is*, structurally.
///
/// `ty_fields` returns `vec![]` for every non-row type and
/// `ty_to_scalar` returns `Unknown` for every non-scalar one, so neither can
/// say "this is a function" or "this is a query". The checked layer needs that
/// distinction — asking a helper (`f = q => q & where …`) for its columns and
/// getting an empty list claims it is a query with no fields — and reading the
/// printed scheme for the word `query` gets it wrong whenever a *function*
/// mentions a query in its argument or result type.
///
/// This is the structural answer, computed where `Ty` is visible. It is the
/// only thing the checked layer should branch on.
#[derive(Debug, Clone, PartialEq)]
pub enum SchemeView {
    /// `query ?r`: a query over `r`. `fields` is `None` when `r` is still open,
    /// which is different from a query with no fields.
    Query {
        fields: Option<Vec<(String, ScalarType)>>,
    },
    /// A scalar type (`int`, `maybe string`, `list a`, …).
    Scalar(ScalarType),
    /// A function, however many arguments: `a -> b`, `query ?r -> query ?r`.
    Function,
    /// A row that is not behind `query` (a bare `{ a = int }`).
    Row { fields: Vec<(String, ScalarType)> },
    /// Anything the checker did not close: an unsolved variable, a rigid name,
    /// or a type-level term it could not reduce.
    Open,
}

/// Classify a scheme's type. See [`SchemeView`].
pub(crate) fn scheme_view(t: &Ty) -> SchemeView {
    match t {
        // A stuck row operation has no shape until it reduces, and it is not a
        // committed type yet either: `Open` is what says "not known here".
        Ty::Stuck(..) => SchemeView::Open,
        Ty::Con("query", args) if args.len() == 1 => SchemeView::Query {
            fields: closed_fields(&args[0]),
        },
        // A bare row is a row whether or not its tail is closed: the fields
        // listed are real, and an open tail only means more may follow.
        Ty::Row(fs, _) => SchemeView::Row {
            fields: fs
                .iter()
                .map(|(n, t)| (n.clone(), ty_to_scalar(t)))
                .collect(),
        },
        Ty::Fun(..) => SchemeView::Function,
        Ty::Sym(_) | Ty::Nat(_) => SchemeView::Open,
        Ty::MapKey(..) | Ty::KeyAffix(..) => {
            let fields = ty_fields(t);
            if fields.is_empty() {
                SchemeView::Open
            } else {
                SchemeView::Row { fields }
            }
        }
        Ty::Var(_) | Ty::Rigid(..) | Ty::Gen(_) | Ty::Empty | Ty::Poly(..) => SchemeView::Open,
        // `expr ?g ?r a` is the *scalar* `a` together with a phase and a row. A
        // consumer asking for the type of an expression wants `a`: the row is
        // what the column is read from and the phase is where it may be used,
        // and both are query-level facts carried elsewhere.
        //
        // Unwrapping here rather than at each call site matters because
        // `use_ty` is one of several readers. Without it, `upper .name` had the
        // recorded type `expr ?g ?r string` and every reader saw `Unknown`, since
        // `ty_to_scalar` has no `expr` case — the type was present and
        // unreadable, which is worse than absent because it looks recorded.
        Ty::Con("expr", args) if args.len() == 3 => scheme_view(&args[2]),
        Ty::Con(..) => SchemeView::Scalar(ty_to_scalar(t)),
    }
}

/// The phase a scheme's result sits in, and the scalar inside it.
///
/// `sum : expr ?g ?r int -> expr agg expr ?g ?r (maybe int)` returns an *aggregate*
/// expression, so a call to it is `CheckedExpr::agg_template`, not a scalar
/// template.
///
/// The phase is the **first argument of the `expr` constructor**, not an outer
/// head: the checker writes `expr(con("agg"), r, a)`, which prints as
/// `expr agg expr ?g ?r a`. The match on `args[0]` below is therefore against
/// `Con("agg", [])` — the *phase value*, zero arguments — and not against an
/// expression wrapped in an aggregate, which is the form that no longer exists
/// (see `docs/research/TYPE-SYSTEM-SPEC.md` §2.2).
///
/// Both spellings are `Ty::Con("agg", _)`, so a match cannot tell them apart.
/// That is why this arm stays after the old form was removed: it is what makes
/// the phase slot readable at all, not a leftover.
///
/// Returns `(phase, value)`. `None` when the result is not an expression at all
/// (a query, a function returning a function).
pub(crate) fn scheme_result_expr(t: &Ty) -> Option<(Phase, ScalarType)> {
    match t {
        Ty::Fun(_, r) => scheme_result_expr(r),
        Ty::Con("expr", args) if args.len() == 3 => {
            let phase = match &args[0] {
                Ty::Con("agg", _) => Phase::Agg,
                Ty::Con("win", _) => Phase::Win,
                // A variable phase in a polymorphic signature: the call site's
                // own phase is what matters and it is not knowable here, so
                // report row phase, which is the one every context accepts.
                _ => Phase::Col,
            };
            match scheme_view(&args[2]) {
                SchemeView::Scalar(s) => Some((phase, s)),
                SchemeView::Open => Some((phase, ScalarType::Unknown)),
                _ => None,
            }
        }
        // A bare scalar constant, e.g. `one : int = 1`.
        other => match scheme_view(other) {
            SchemeView::Scalar(s) => Some((Phase::Const, s)),
            SchemeView::Open => Some((Phase::Const, ScalarType::Unknown)),
            _ => None,
        },
    }
}

/// A definition's result type, with the arguments stripped and any `expr ?g ?r a`
/// wrapper unwrapped to `a`.
///
/// A call site needs the type the callee *returns*, and a definition's scheme
/// is where that is declared: `_>_` is
/// `expr ?g ?r a -> expr ?g ?r a -> expr ?g ?r bool`, and the call's type is the `bool`
/// inside the final `expr`.
///
/// `None` when the scheme's result is not a scalar (a query, a function
/// returning a function, an open row).
pub(crate) fn scheme_result_scalar(t: &Ty) -> Option<ScalarType> {
    scheme_result_expr(t).map(|(_, scalar)| scalar)
}

/// The fields of a row type when it is closed, or `None` when its tail is
/// still open. `None` means "not known", not "empty".
///
/// This is the *syntactic* reading used on a scheme: `Ty::Row` with a closed
/// tail, no variable chasing and no row-term reduction. The stage recorder's
/// `closed_fields` is deliberately not this function: it runs `flatten` over
/// the checker's environment, so it also closes a row whose fields only become
/// known after reduction (`keyMap`, a bound variable). Folding them together
/// would make `scheme_view` depend on inference state it does not have.
fn closed_fields(t: &Ty) -> Option<Vec<(String, ScalarType)>> {
    match t {
        Ty::Row(fs, tail) if matches!(**tail, Ty::Empty) => Some(
            fs.iter()
                .map(|(n, t)| (n.clone(), ty_to_scalar(t)))
                .collect(),
        ),
        // `query ?r` in a signature, or a row term still waiting on a variable:
        // the columns are not statically known.
        _ => None,
    }
}

impl Cons {
    pub(crate) fn map(&self, f: &mut impl FnMut(&Ty) -> Ty) -> Cons {
        match self {
            Cons::Ascribe { inner, want } => Cons::Ascribe {
                inner: f(inner),
                want: f(want),
            },
            Cons::Filter { pred, row } => Cons::Filter {
                pred: f(pred),
                row: f(row),
            },
            Cons::Field {
                label,
                value,
                row,
                owner,
            } => Cons::Field {
                label: label.clone(),
                value: f(value),
                row: f(row),
                owner: owner.clone(),
            },
            Cons::NonEmpty(r) => Cons::NonEmpty(f(r)),
            Cons::ExprRow {
                fields,
                input,
                output,
                grade,
            } => Cons::ExprRow {
                fields: f(fields),
                input: f(input),
                output: f(output),
                grade: f(grade),
            },
            Cons::JoinOn { pred, left, right } => Cons::JoinOn {
                pred: f(pred),
                left: f(left),
                right: f(right),
            },
            Cons::JoinOut {
                left,
                right,
                out,
                nullable,
            } => Cons::JoinOut {
                left: f(left),
                right: f(right),
                out: f(out),
                nullable: *nullable,
            },
            Cons::Set { left, right } => Cons::Set {
                left: f(left),
                right: f(right),
            },
            Cons::Lit { lit, target } => Cons::Lit {
                lit,
                target: f(target),
            },
            Cons::Omit {
                label,
                input,
                output,
            } => Cons::Omit {
                label: f(label),
                input: f(input),
                output: f(output),
            },
            Cons::Present {
                label,
                input,
                output,
            } => Cons::Present {
                label: f(label),
                input: f(input),
                output: f(output),
            },
            Cons::Overload {
                name,
                module,
                cands,
                target,
                origin,
            } => Cons::Overload {
                name: name.clone(),
                module: *module,
                cands: cands.clone(),
                target: f(target),
                origin: *origin,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scheme {
    pub(crate) ty: Ty,
    pub(crate) cons: Vec<Cons>,
    pub(crate) gens: Vec<GenInfo>,
    /// The stage this definition *is*, when its body is a `primitive`.
    ///
    /// The operation travels with the scheme so a use site can record which
    /// stage it applied without reading it back out of a composed result type;
    /// a helper carries `None`, and the stages it applies are the nodes
    /// recorded in its own body.
    pub(crate) stage: Option<RowStage>,
    pub(crate) combine: Option<CombineKind>,
    /// The definition has a type error: its users fail too, instead of
    /// going on with a made-up type.
    pub(crate) failed: bool,
}

/// Flags of a scheme's quantified variable, copied to each instance.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GenInfo {
    pub(crate) kind: Kind,
    pub(crate) row_or_win: bool,
    pub(crate) nonnull: bool,
    /// Signature name, for printing.
    pub(crate) name: Option<String>,
}

#[derive(Clone)]
pub(crate) struct VarInfo {
    pub(crate) bound: Option<Ty>,
    /// The kind of this type variable.
    pub(crate) kind: Kind,
    /// Phase variable of a column reference: may become `row` or `win`.
    pub(crate) row_or_win: bool,
    /// From a signature's type variable: cannot become `maybe _`.
    pub(crate) nonnull: bool,
    pub(crate) version: u64,
}

/// A module's definitions, fetched from salsa as the checker asks for them.
///
/// Reading a definition here is a dependency on *that* definition's input. That
/// is what narrows an edit to the definitions it touched: a checker handed the
/// file's parse would depend on every definition in the file, and a keystroke
/// anywhere in it would re-check all of them.
pub(crate) struct ModuleDefs<'w> {
    db: &'w dyn salsa::Database,
    input: ModuleInput,
}

impl<'w> ModuleDefs<'w> {
    pub(crate) fn new(db: &'w dyn salsa::Database, input: ModuleInput) -> Self {
        Self { db, input }
    }

    pub(crate) fn get(&self, i: usize) -> &'w ast::Def {
        let db = self.db;
        &self.input.defs(db)[i].def(db).0
    }
}

impl<'w> Checker<'w> {
    /// A checker for one definition of `input`.
    pub(crate) fn new(
        env: ModuleEnv<'w>,
        db: &'w dyn salsa::Database,
        input: ModuleInput,
        current: usize,
    ) -> Self {
        Checker {
            module: env.module,
            env,
            db,
            input,
            current,
            defs: ModuleDefs::new(db, input),
            vars: Vec::new(),
            schemes: HashMap::new(),
            failed: HashSet::new(),
            active: Vec::new(),
            recursion_reported: HashSet::new(),
            depth: 0,
            depth_reported: false,
            pending: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            join_args: HashMap::new(),
            field_spans: HashMap::new(),
            field_values: Vec::new(),
            field_uses: Vec::new(),
            field_label: None,
            unnest_args: Vec::new(),
            filter_args: Vec::new(),
            suggested: None,
            span: Span::default(),
            trail: Vec::new(),
            fit_cache: HashMap::new(),
            probe: None,
            probe_fields: None,
            uses: Vec::new(),
            resolutions: HashMap::new(),
            row_stages: Vec::new(),
            poly_next: 0,
            combines: Vec::new(),
            combine_partials: HashMap::new(),
            holes: HashMap::new(),
            choices: HashMap::new(),
            instances: HashMap::new(),
            typed_bodies: HashMap::new(),
            unify_depth: 0,
            par_ann: false,
            marker_meet: false,
            lambda_params: Vec::new(),
            param_rows: Vec::new(),
        }
    }
}

/// Where a join's parts are written, as far as the application shows them.
///
/// A piped join (`a & innerJoin b pred`) applies its right operand and the
/// predicate in one application and the left operand in the outer `&`, so a
/// partially applied join has `left: None` — which is exactly right, because the
/// fix that renames the right side never needs it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct JoinArgs {
    pub(crate) pred: Option<Span>,
    pub(crate) right: Option<Span>,
    pub(crate) left: Option<Span>,
}

pub(crate) struct Checker<'w> {
    pub(crate) env: ModuleEnv<'w>,
    /// The module being checked; other modules' schemes are given.
    pub(crate) module: usize,
    /// The database and module this definition belongs to, so a name defined
    /// above it is answered by that definition's own memoized check.
    pub(crate) db: &'w dyn salsa::Database,
    pub(crate) input: ModuleInput,
    /// This definition's index in the module: the boundary between a memoized
    /// check (a name defined above it) and an inline one (a name below it).
    pub(crate) current: usize,
    /// The module's definitions, read from salsa as the checker asks for them.
    pub(crate) defs: ModuleDefs<'w>,
    pub(crate) vars: Vec<VarInfo>,
    pub(crate) schemes: HashMap<(usize, usize), Scheme>,
    pub(crate) failed: HashSet<(usize, usize)>,
    pub(crate) active: Vec<(usize, usize)>,
    /// Cycles already reported, so a recursive use reached twice does not
    /// produce the same diagnostic twice.
    pub(crate) recursion_reported: HashSet<(usize, usize)>,
    /// The next id to give a `??r` variable. See [`Ty::Poly`].
    pub(crate) poly_next: u32,

    /// How many `def_scheme` calls are on the stack, for `MAX_DEF_DEPTH`.
    pub(crate) depth: usize,
    /// Whether the `MAX_DEF_DEPTH` diagnostic was already reported.
    pub(crate) depth_reported: bool,
    pub(crate) pending: Vec<(Cons, Span)>,
    pub(crate) errors: Vec<RawTypeError>,
    /// Advice that does not fail the build, collected in check order.
    ///
    /// Kept apart from `errors` so nothing that asks "did this definition
    /// check" has to know about severity: `warn` is only ever called on a path
    /// that is already known to be well typed.
    pub(crate) warnings: Vec<(
        Span,
        String,
        crate::workspace::DiagKind,
        Vec<crate::workspace::Suggestion>,
    )>,
    /// Location of the argument being checked (for deferred literals).
    pub(crate) span: Span,
    /// The spans of a join's arguments, keyed by the span of the primitive's
    /// application: a warning about a shared column can only offer a rename if
    /// it knows where the two operands and the predicate are written.
    pub(crate) join_args: HashMap<(u32, u32), JoinArgs>,
    /// Where each `select`/`agg`/`update` field's *value* is written, keyed by
    /// the record literal's span. The projection's types are settled
    /// by a constraint, long after the record literal is gone, and a fix that
    /// rewrites one field needs the field's own span — the same reason
    /// `join_args` keeps a join's parts.
    pub(crate) field_spans: HashMap<(u32, u32), Vec<(String, Span)>>,
    /// Every column reference's value type, paired with the row it reads.
    ///
    /// A field's value type and its type *in that row* are the same variable, so a
    /// caller can pin the column's type from the outside: `length .s` wants a
    /// non-null `string`, and binding that variable to `string` silently redeclares
    /// a `maybe string` column. The row is what the column really is, so each
    /// reference records the pair and `coerce` consults it before binding.
    pub(crate) field_values: Vec<(Ty, Ty)>,
    /// Where each column access of a given name is written, in order. A
    /// projection's refusal names the field (`field \`s\``) but the value to
    /// rewrite is the column inside it, and the field's own span covers both.
    pub(crate) field_uses: Vec<(String, Span)>,
    /// The projection field whose value is being checked. A column requirement
    /// created inside it remembers this name, so its failure can say both which
    /// output field was being built and which column it read.
    pub(crate) field_label: Option<String>,
    /// Where each `unnest`'s list argument is written. A failure inside one of
    /// these is the operation's own, not a mismatch between two `expr`s.
    pub(crate) unnest_args: Vec<Span>,
    /// The predicate span of each `where`/`whereTrue` use. Phase unification can
    /// fail while checking an overloaded operator, before the filter constraint
    /// gets to report its more useful placement-specific diagnostic.
    pub(crate) filter_args: Vec<Span>,
    /// The suggestion the failing constraint decided on, when it had a span to
    /// point at. `solve` moves it onto the diagnostic it was about.
    pub(crate) suggested: Option<crate::workspace::Suggestion>,
    /// Previous state of every variable binding, for trial unification.
    pub(crate) trail: Vec<(u32, VarInfo)>,
    pub(crate) fit_cache: HashMap<(usize, Vec<usize>, String), Vec<usize>>,
    pub(crate) holes: HashMap<(usize, usize), usize>,
    pub(crate) choices: HashMap<(usize, usize), PendingChoices>,
    pub(crate) instances: HashMap<u32, PendingInstance>,
    /// Input row of the `PROBE_FIELD` column being checked, and the definition
    /// that referenced it. The probe is text the LSP spliced in, so it can
    /// only appear in one definition; recording it once at the end would let
    /// a later definition (one whose own probe row is unknown, such as a
    /// helper over an open parameter) overwrite the answer.
    pub(crate) probe: Option<(usize, Ty)>,
    pub(crate) probe_fields: Option<Vec<(String, String)>>,
    /// Names, column references, and literals of the definition being
    /// checked, with their types there. A literal also keeps its own type,
    /// printed if the type it was lifted to stays open.
    ///
    /// The `ExprId` is carried because it is the key the rest of the checker's
    /// per-use bookkeeping uses — `choices` is keyed by `Origin::Site`, which
    /// is an `ExprId` — and because a phase that wants to build a typed tree
    /// from source must pair a syntactic node with the type it received. A span
    /// cannot do that job: two expressions can share a span, and a span is not
    /// what a choice was recorded against.
    pub(crate) uses: Vec<(ast::ExprId, Span, Ty, Option<&'static str>)>,
    /// What each module-scope name occurrence resolved to, by `ExprId`.
    ///
    /// The identity counterpart of the type recorded for a use: the type says
    /// what an expression *is*, this says what a name *referred to*. A consumer
    /// expanding a call needs the second and cannot recover it from the first,
    /// and re-deriving it by looking the name up again is a second answer
    /// waiting to disagree with this one. Read while checking — a stage
    /// application looks up its callee through it — and copied onto the typed
    /// tree, which is where readers outside the checker get it.
    pub(crate) resolutions: HashMap<(usize, u32), Resolved>,
    /// The stage applications of the definition being checked, in order.
    pub(crate) row_stages: Vec<PendingRowStage>,
    pub(crate) combines: Vec<PendingCombine>,
    pub(crate) combine_partials: HashMap<u32, (CombineKind, Ty)>,
    /// Each definition's body as a typed tree, by `(module, def)`.
    pub(crate) typed_bodies: HashMap<(usize, usize), TypedBody>,
    /// Recursion depth of `unify`, to turn a cyclic reduction into a
    /// diagnostic instead of a stack overflow.
    pub(crate) unify_depth: usize,
    /// Set while a lambda parameter's annotation is being converted.
    ///
    /// A signature's type variables are rigid: `f : ?a -> a` promises to work at
    /// every type, and `f = x => x + 1` is rejected because `a` is a string
    /// there too. A *parameter's* annotation makes no such promise — it says
    /// what this argument is — so its names are ordinary unification
    /// variables, and `(p : expr ?g ?r bool) => ...` lets the row of the argument
    /// fill in `r` instead of demanding a universal row. Without this, the most
    /// useful annotation in this language (`expr ?g ?r a`) could not be used
    /// anywhere a column is read: `r` would clash with the row of that column.
    pub(crate) par_ann: bool,
    /// Set while two **function parameters** are compared.
    ///
    /// A marker binder is alpha-equivalent to another marker binder of the same
    /// kind: a definition whose signature writes `expr col ??r string -> …` and
    /// whose body annotates the same parameter `(p : expr col ??r string)` says
    /// the same thing twice. Unification cannot tell that from the *result* case
    /// — where a marker is meaningless, because a result has no mention to
    /// freshen — so the permission is scoped to the parameter comparison in
    /// `relate`'s arrow arm and restored before the results meet. Without it, a
    /// signature could not describe a rank-2 helper at all, and an alias of one
    /// was rejected as "`??r` (written twice)".
    pub(crate) marker_meet: bool,
    /// The bare (unannotated) lambda parameters in scope, innermost last: the
    /// type variable each one is, and the name the reader wrote.
    ///
    /// A bare parameter is one variable that its first use fixes. When that use
    /// expects an expression, the variable becomes `expr row value` and the row
    /// of that use is pinned; a second use at another row (after a projection,
    /// or in the other operand of a join) then disagrees, and because the two
    /// rows have been made equal the failure surfaces at a *column* — `no
    /// column k2; available k, status` — naming neither the parameter nor the
    /// row. Inference keeps that meaning (the parameter is an expression, which
    /// is what lets callers pass a column); [`Checker::coerce`] records the row
    /// each parameter was pinned to, and `step_field` uses it to add the
    /// annotation the failure is missing.
    pub(crate) lambda_params: Vec<(u32, String)>,
    /// Each bare parameter's row, as fixed by its first expression use: the
    /// parameter's name and the row type. Only advice reads this.
    pub(crate) param_rows: Vec<(String, Ty)>,
}

pub(crate) fn missing(l: &str, have: &[(String, Ty)]) -> Fail {
    /// Above this many columns, the row is a warehouse table rather than a
    /// hand-written record, and listing all of it buries the useful part.
    const LIST_ALL_UP_TO: usize = 24;
    let avail: Vec<&str> = have.iter().map(|(k, _)| k.as_str()).collect();
    let hint = crate::suggest::did_you_mean(l, avail.iter().copied());
    let message = if avail.is_empty() {
        format!("no column `{l}`{hint}")
    } else if avail.len() <= LIST_ALL_UP_TO {
        format!("no column `{l}`; available: {}{hint}", avail.join(", "))
    } else {
        // A misnamed column in a two-hundred-column table used to answer with
        // the whole schema: two hundred names in one diagnostic, which a human
        // skims and a code-generating model pays for on every repair. The width
        // and the nearest names are what the correction is actually made from.
        let close = crate::suggest::nearest_many(l, avail.iter().copied(), 8);
        format!(
            "no column `{l}`; this row has {} columns; closest: {}{hint}",
            avail.len(),
            close.join(", ")
        )
    };
    Fail::kinded(crate::workspace::DiagKind::UnknownColumn, message)
}

/// A row's column names, for an error that lists what a query produced.
pub(crate) fn names(fields: &[(String, Ty)]) -> String {
    fields
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A failure with a message and the kind of mistake it is.
///
/// Most of the checker reports through `Result<_, Fail>` and lets the call site
/// supply the span (`at`). The kind travels with the message because the kind is
/// the diagnostic's identity and the message is only its wording: deriving the
/// identity from the text is what made rewording a message a silent change to
/// machine-readable behaviour.
///
/// `From<String>` and `From<&str>` default to [`DiagKind::Other`], so the
/// hundreds of call sites that report a one-off message need no change; a site
/// that knows its category says so with [`Fail::kinded`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fail {
    pub(crate) kind: crate::workspace::DiagKind,
    pub(crate) message: String,
    /// Where the failure really is, when the layer that produced it knows.
    ///
    /// A deferred constraint (`Cons::ExprRow`, …) is solved long
    /// after the expression that queued it is gone, so a failure that happens
    /// while solving it has no span of its own — and the enclosing `check` then
    /// attaches *its* span, which is a node one or more levels out. That is how
    /// `length .s` inside `substring 3 (length .s - 4) (.s ?? "")` came to be
    /// reported against the third argument instead of the first.
    ///
    /// Carrying the span here lets the producer say where it is, and `at` prefer
    /// that over the enclosing node.
    pub(crate) at: Option<Span>,
    /// The phase a placement failure is about, when the unifier knew it.
    ///
    /// A `where` predicate that contains an aggregate and one that contains a
    /// window function are the same kind of mistake with different advice, and
    /// the diagnosis is written later, where the message was the only record.
    /// Carrying the phase keeps the advice from depending on the wording: an
    /// edit to the sentence cannot silently change which error a reader gets.
    pub(crate) nested_phase: Option<crate::ir::Phase>,
}

impl Fail {
    /// A failure whose kind the caller knows.
    pub(crate) fn kinded(kind: crate::workspace::DiagKind, message: impl Into<String>) -> Self {
        Fail {
            kind,
            message: message.into(),
            at: None,
            nested_phase: None,
        }
    }

    /// Record the phase a placement failure is about.
    pub(crate) fn about_phase(mut self, phase: crate::ir::Phase) -> Self {
        self.nested_phase = Some(phase);
        self
    }

    /// The same failure with `prefix` written before its message.
    ///
    /// A wrapper that labels a message (`field `x` ` before a placement
    /// message) keeps the *kind*, which is the point: the label is wording, the
    /// kind is the identity.
    /// The same failure, reported at `span` rather than at the enclosing node.
    pub(crate) fn located(mut self, span: Option<Span>) -> Self {
        if span.is_some() {
            self.at = span;
        }
        self
    }

    pub(crate) fn prefixed(mut self, prefix: &str) -> Self {
        self.message = format!("{prefix}{}", self.message);
        self
    }
}

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Fail {
            kind: crate::workspace::DiagKind::Other,
            message,
            at: None,
            nested_phase: None,
        }
    }
}

impl From<&str> for Fail {
    fn from(message: &str) -> Self {
        Fail::from(message.to_string())
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Error type and helpers shared by every `Checker` module. Moved here
/// verbatim from the single `check.rs`; the split changed no logic.
pub(crate) struct TyErr {
    pub(crate) span: Span,
    pub(crate) msg: String,
    /// What kind of mistake this is; the message is only its wording.
    pub(crate) kind: crate::workspace::DiagKind,
    /// Fixes the reader can apply. A type error is a *place* in the source, and
    /// wherever the right rewrite is known at that place it is recorded here
    /// rather than left for the editor to guess.
    pub(crate) suggestions: Vec<crate::workspace::Suggestion>,
    /// The phase a placement failure is about, carried from the [`Fail`] that
    /// produced it. See [`Fail::nested_phase`].
    pub(crate) nested_phase: Option<crate::ir::Phase>,
}
pub(crate) type R<T> = Result<T, TyErr>;
pub(crate) type U = Result<(), Fail>;

/// Reclassify a phase-placement message from `rules::place`: whichever place it
/// is about, it says where an aggregate or a window may go.
pub(crate) fn placement(message: String) -> Fail {
    Fail::kinded(crate::workspace::DiagKind::AggregatePlacement, message)
}

/// The error for a `??` marker written where a value type belongs.
///
/// One function because the two conversion paths (`conv_in` and
/// `conv_with_kind`) must agree: they see the same mistake from different
/// callers, and a second wording is how the two would come to describe it
/// differently.
///
/// The marker quantifies an **index** — a row (`??r`) or a phase (`??g`) — so
/// the message names both slots it may occupy rather than only the row one.
pub(crate) fn poly_out_of_place(head: &str) -> Fail {
    Fail::from(format!(
        "`??{head}` marks a per-use index, so it stands where a row or a phase belongs \
         (`expr ?g ?? {head} int`, `query ??{head}`); this position wants a value type — write \
         `?{head}` for a type variable"
    ))
}

/// Turn a failure into a diagnostic at `span`.
///
/// Generic in the failure it accepts so both forms read the same at a call
/// site: `at(sp)` converts a [`Fail`] (the common case, from a `U`-returning
/// call), and `at(sp)(format!(...))` still works for a message that has no
/// kind of its own.
pub(crate) fn at<S: Into<Fail>>(span: Span) -> impl FnOnce(S) -> TyErr {
    move |fail| {
        let fail: Fail = fail.into();
        // A failure that knows where it is keeps that span. The one passed in is
        // the enclosing node's, which for a deferred constraint is one or more
        // levels out — see `Fail::at`.
        let span = fail.at.unwrap_or(span);
        TyErr {
            span,
            suggestions: nullable_fix(&fail.message, span),
            msg: fail.message,
            kind: fail.kind,
            nested_phase: fail.nested_phase,
        }
    }
}

/// The fix a nullable mismatch asks for, when the message says one side is
/// `maybe` and the other is not.
///
/// The mismatch is reported by unification, where the span of the value that
/// would be rewritten is long gone — but every path that turns such a message
/// into a diagnostic does so *at a span*, and that span is the value's. So the
/// suggestion is built here, from the message, with the span the diagnostic is
/// about: `maybe` → `coalesce <default> (…)`, plain → `just (…)`.
///
/// A default is a guess, and a guess that changes what a missing value means is
/// worse than no fix, so only the scalar types get one.
pub(crate) fn nullable_fix(msg: &str, span: Span) -> Vec<crate::workspace::Suggestion> {
    const HINT: &str = "only one side is nullable";
    if !msg.contains(HINT) {
        return Vec::new();
    }
    let Some(rest) = msg.split("expected ").nth(1) else {
        return Vec::new();
    };
    let Some((expected, found)) = rest.split_once(", found ") else {
        return Vec::new();
    };
    // The type can contain spaces (`maybe string`, `list int`), so the message
    // is cut at the `;` that introduces the hint, not at the first space.
    let found = found.split(';').next().unwrap_or(found).trim();
    let expected = expected.trim();
    let (title, before, after) = match (expected.starts_with("maybe "), found.starts_with("maybe "))
    {
        // The value is missing and the position wants one: say what a missing
        // value means.
        (false, true) => {
            let Some(default) = scalar_default(expected) else {
                return Vec::new();
            };
            (
                format!("Use `?? {default}`"),
                "(".to_string(),
                format!(" ?? {default})"),
            )
        }
        // The position takes a `maybe` and the value is present.
        (true, false) => (
            "Wrap in `just`".to_string(),
            "just (".to_string(),
            ")".to_string(),
        ),
        _ => return Vec::new(),
    };
    vec![crate::workspace::Suggestion {
        title,
        edits: vec![crate::workspace::SuggestionEdit::Surround {
            span,
            before,
            after,
        }],
    }]
}

/// A value a missing one can stand for, per scalar type.
fn scalar_default(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "string" => "\"\"",
        "int" => "0",
        "float" => "0.0",
        "bool" => "false",
        "date" => "currentDate",
        "timestamp" => "now",
        _ => return None,
    })
}
/// An overload's origin names the use site and which hole of the used
/// definition it is (0 for a direct use of an overload set). `site` and the
/// hole index share one `u32`, so both are bounded.
pub(crate) fn encode(site: u32, k: usize) -> Option<u32> {
    if k >= 256 || site >= (1 << 23) {
        return None;
    }
    Some((site << 8) | k as u32 | (1 << 31))
}
pub(crate) fn decode(origin: u32) -> (u32, usize) {
    if origin & (1 << 31) != 0 {
        ((origin & !(1 << 31)) >> 8, (origin & 0xff) as usize)
    } else {
        (origin, 0)
    }
}

/// The text a template's type hole substitutes.
///
/// A type hole is **text**, not a value: the template author writes the SQL the
/// spelling belongs in, and the backend parses and re-renders it like any other
/// template text. The vocabulary is ANSI (`BIGINT`, `DOUBLE PRECISION`,
/// `VARCHAR`, `BOOLEAN`, `DATE`, `TIMESTAMP`, `DECIMAL(p, s)`), which is the
/// same one the backend's cast constructors build, so the spelling names a
/// *portable* type and the dialect renderer rewrites the parsed type per
/// target.
///
/// A `Nat` prints as its digits: that is what a decimal's precision or scale
/// is, and a template such as `CAGARA_EXACT_AVG($1, $s)` needs the number.
/// Everything else that has no portable spelling — `maybe`, `list`, a row, an
/// unresolved variable — is refused rather than printed as text the target
/// cannot read.
pub(crate) fn sql_type_spelling(t: &Ty) -> Result<String, String> {
    match t {
        Ty::Nat(n) => Ok(n.to_string()),
        Ty::Con(name, args) if args.is_empty() => match *name {
            "int" => Ok("BIGINT".into()),
            "float" => Ok("DOUBLE PRECISION".into()),
            "string" => Ok("VARCHAR".into()),
            "bool" => Ok("BOOLEAN".into()),
            "date" => Ok("DATE".into()),
            "timestamp" => Ok("TIMESTAMP".into()),
            "json" => Ok("JSON".into()),
            other => Err(format!("`{other}` has no SQL type spelling")),
        },
        Ty::Con("decimal", args) if args.len() == 2 => match (&args[0], &args[1]) {
            (Ty::Nat(precision), Ty::Nat(scale)) => Ok(format!("DECIMAL({precision}, {scale})")),
            _ => Err("the precision and scale of this `decimal` are not known at this use".into()),
        },
        Ty::Con("maybe", _) => {
            Err("`maybe` has no SQL type spelling: nullability is not part of a SQL type".into())
        }
        Ty::Con("list", _) => Err("`list` has no portable SQL type spelling".into()),
        Ty::Con(name, _) => Err(format!("`{name}` has no SQL type spelling")),
        _ => Err("the type is not known at this use".into()),
    }
}

#[cfg(test)]
mod strip_expr_tests {
    use super::*;

    #[test]
    fn stripping_removes_the_expr_wrapper_and_nothing_else() {
        // `select { a = .x }`: the field is an expression over a row, and the
        // output row holds its value type.
        assert_eq!(
            strip_expr(&expr(
                con("col"),
                row(vec![("x".into(), con("int"))], Ty::Empty),
                con("int")
            )),
            Some(con("int"))
        );
        // `select { n = 1 }`: a literal field carries no row, so stripping is
        // the identity. The projection keeps it as a scalar.
        assert_eq!(strip_expr(&con("int")), Some(con("int")));
        // `select { xs = [1, 2] }` likewise.
        assert_eq!(strip_expr(&list(con("int"))), Some(list(con("int"))));
        // Anything else is not a projection field; `step_expr_row` reports it and
        // this returns `None` so no type is invented here.
        assert_eq!(strip_expr(&con("query")), None);
        assert_eq!(strip_expr(&Ty::Empty), None);
    }
}
