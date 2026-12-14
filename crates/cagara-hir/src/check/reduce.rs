//! Reduction of row terms (`keyMap`, `mapValue`, `merge`) plus the
//! constructor and kind tables that describe them.
//!
//! Split out of the single `check.rs` for readability only: whole items and
//! whole `Checker` methods were moved, and no logic was changed.

use super::*;

use crate::ir::Phase;

/// Reduce a MapKey term when the row and the mapper are both known.
/// Returns None if either is open (contains a variable) — the term is then
/// *retained*, which is what makes `prefix p` usable for a lambda parameter.
pub(crate) fn reduce_mapkey(km: &Ty, row: &Ty) -> Option<Ty> {
    // A variable mapper cannot be applied: there is no closed transformation
    // yet. The caller retains `keyMap ?m ?r` and tries again after binding.
    let km = KeyMap::of_ty(km)?;
    match row {
        Ty::Empty => Some(Ty::Empty),
        Ty::Row(fields, tail) => {
            // Check if tail is closed
            match tail.as_ref() {
                Ty::Empty => {
                    // Closed row: apply the mapper to each field name
                    let new_fields: Vec<(String, Ty)> = fields
                        .iter()
                        .map(|(name, ty)| (km.apply(name), ty.clone()))
                        .collect();

                    // Validate: no empty names, no collisions
                    for (name, _) in &new_fields {
                        if name.is_empty() {
                            // Empty name error - for now, just defer (return None)
                            // The constraint solver will catch this properly
                            return None;
                        }
                    }

                    // Check for collisions
                    let mut seen = std::collections::HashSet::new();
                    for (name, _) in &new_fields {
                        if !seen.insert(name) {
                            // Collision detected - defer to constraint solver for proper error
                            return None;
                        }
                    }

                    Some(Ty::Row(new_fields, Box::new(Ty::Empty)))
                }
                Ty::Var(_) | Ty::Rigid(..) => None, // Open tail: defer
                Ty::MapKey(inner_km, inner_row) => {
                    // Nested MapKey: compose and reduce. `inner_km` runs first
                    // because it maps the row `inner_row` already produced.
                    let composed =
                        Ty::Con("KeyMapCompose", vec![inner_km.as_ref().clone(), km.to_ty()]);
                    reduce_mapkey(&composed, inner_row)
                }
                _ => None, // Unexpected tail shape
            }
        }
        Ty::Var(_) | Ty::Rigid(..) => None, // Open row: defer
        Ty::MapKey(inner_km, inner_row) => {
            // Nested MapKey: compose and try to reduce
            let composed = Ty::Con("KeyMapCompose", vec![inner_km.as_ref().clone(), km.to_ty()]);
            reduce_mapkey(&composed, inner_row)
        }
        _ => None, // Not a row
    }
}

/// Reduce a merge when the resulting field positions and types are known.
/// Implements the rule: merge old new = old fields with collisions replaced by
/// new, plus new fields not in old (appended at end).
pub(crate) fn reduce_merge(left: &Ty, right: &Ty) -> Option<Ty> {
    // A nested neutral term has to be reduced first, or `merge (merge a b) c`
    // is treated as an unknown operand even when `a` and `b` are known rows.
    // The recursion is on subterms strictly smaller than the input, so it
    // terminates; a term that stays stuck returns `None` as before.
    if let Some(reduced) = reduce_inner(left) {
        return reduce_merge(&reduced, right);
    }
    if let Some(reduced) = reduce_inner(right) {
        return reduce_merge(left, &reduced);
    }

    match (left, right) {
        (Ty::Empty, r) | (r, Ty::Empty) => Some(r.clone()),
        (Ty::Row(l, lt), Ty::Row(r, rt))
            if **rt == Ty::Empty
                && (**lt == Ty::Empty || r.iter().all(|(k, _)| l.iter().any(|(n, _)| n == k))) =>
        {
            Some(Ty::Row(overlay(l.clone(), r.clone()), lt.clone()))
        }
        // A tail can still contain a colliding name. Appending a known right
        // field ahead of the left tail would lose its position (or duplicate it).
        _ => None,
    }
}

/// Reduce `joinOverlay left right` when both sides are closed.
///
/// The row a join produces: the left's columns in place, then the right's that
/// the left does not have, with a colliding right name renamed. Unlike
/// [`reduce_merge`], which takes the right's *type* on a collision, this keeps
/// both columns — the left under its own name, the right under `right_<name>` —
/// so it is a different function, not a flag on one.
pub(crate) fn reduce_overlay(left: &Ty, right: &Ty) -> Option<Ty> {
    // A nested neutral term has to be reduced first, for the same reason
    // `reduce_merge` does it: `join a (merge b c)` must see through the merge
    // before deciding whether the sides are known. Every recursive call is on a
    // strictly smaller term, so this terminates.
    if let Some(reduced) = reduce_inner(left) {
        return reduce_overlay(&reduced, right);
    }
    if let Some(reduced) = reduce_inner(right) {
        return reduce_overlay(left, &reduced);
    }
    let (lf, lt) = match left {
        Ty::Empty => (vec![], &Ty::Empty),
        Ty::Row(fs, t) => (fs.clone(), t.as_ref()),
        _ => return None,
    };
    let (rf, rt) = match right {
        Ty::Empty => (vec![], &Ty::Empty),
        Ty::Row(fs, t) => (fs.clone(), t.as_ref()),
        _ => return None,
    };
    // Both tails have to be closed for the collision set to be final.
    if !matches!(lt, Ty::Empty) || !matches!(rt, Ty::Empty) {
        return None;
    }
    Some(Ty::Row(
        crate::rules::join_columns(&lf, &rf),
        Box::new(Ty::Empty),
    ))
}

/// Reduce a stuck row operation at the top of `t`, if its operands allow it.
///
/// Only `merge` needs this eager retry: it is the one whose operands are
/// themselves rows that can be stuck, so `merge (merge a b) c` has to look
/// inside its left operand. The others are reduced by their smart
/// constructors, which the callers already go through.
fn reduce_inner(t: &Ty) -> Option<Ty> {
    match t {
        Ty::Stuck(crate::check::ty::RowOp::Merge, args) if args.len() == 2 => {
            reduce_merge(&args[0], &args[1])
        }
        _ => None,
    }
}

/// Overlay `right` on `left`: the left keeps its positions, a collision takes
/// the right's value, and a name only the right has is appended, in the right's
/// order.
///
/// One rule, in one place. The row reducer needs it at the type level and the
/// scheme reader needs it at the closed level, and two spellings of "right
/// wins" is how a signature and a query could come to disagree about which
/// column a join or an `update` produces.
pub(crate) fn overlay<T>(left: Vec<(String, T)>, right: Vec<(String, T)>) -> Vec<(String, T)> {
    let mut out = left;
    for (name, value) in right {
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = value,
            None => out.push((name, value)),
        }
    }
    out
}

/// The wrapper a `mapValue` label names, if it names one.
///
/// One table, read by the stage step that decodes the label and by the stage
/// node that checks its own row. A second copy would be a second answer waiting
/// to disagree.
pub(crate) fn value_map_of(name: &str) -> Option<ValueMap> {
    match name {
        "nullable" => Some(ValueMap::AsNullable),
        "list" => Some(ValueMap::AsList),
        "id" => Some(ValueMap::Id),
        _ => None,
    }
}

/// The wrapper a *label* names, if it names one.
///
/// A label is a `Sym` once the use site has bound it; an open label (a variable)
/// names nothing yet, which is the deferred case rather than an error.
pub(crate) fn value_map_of_label(label: &Ty) -> Option<ValueMap> {
    match label {
        Ty::Sym(name) => value_map_of(name),
        _ => None,
    }
}

/// Apply the missing final argument of an already kind-checked constructor.
///
/// `maybe` is idempotent here exactly as it is in [`ValueMap::apply`]:
/// `maybe (maybe t)` is `maybe t`. The two spellings have to agree — this one is
/// what unifying a `mapValue` term *backwards* uses, so a second, non-idempotent
/// rule would let the checker invent a narrower row than the signature states.
/// A left join over an already-nullable column is where that showed: inverting
/// `mapValue (AsNullable)` over `maybe string` has to answer `maybe string`, and
/// answering `string` reported a type mismatch on a program that is well typed.
pub(crate) fn apply_constructor(head: &'static str, prefix: &[Ty], value: Ty) -> Ty {
    if head == "maybe" && prefix.is_empty() {
        return match value {
            Ty::Con("maybe", _) => value,
            other => crate::check::ty::maybe(other),
        };
    }
    let args = prefix
        .iter()
        .cloned()
        .chain(std::iter::once(value))
        .collect();
    Ty::Con(head, args)
}

/// Once the schema is closed, apply the mapper at each field. Keeping an open
/// map intact also preserves its indices for checking a record introduction.
pub(crate) fn reduce_mapvalues(label: &Ty, row: &Ty) -> Option<Ty> {
    if let Ty::Con(head, args) = label {
        mapper_parameters(head, args.len())?;
        return map_closed_fields(row, |v| apply_constructor(head, args, v));
    }
    reduce_mapvalue(&value_map_of_label(label)?, row)
}

pub(crate) fn reduce_mapvalue(mapper: &ValueMap, row: &Ty) -> Option<Ty> {
    map_closed_fields(row, |v| mapper.apply(v))
}

fn map_closed_fields(row: &Ty, f: impl Fn(Ty) -> Ty) -> Option<Ty> {
    match row {
        Ty::Empty => Some(Ty::Empty),
        Ty::Row(fs, tail) if **tail == Ty::Empty => Some(Ty::Row(
            fs.iter().map(|(k, v)| (k.clone(), f(v.clone()))).collect(),
            tail.clone(),
        )),
        _ => None,
    }
}

/// The string a type-position literal denotes, if it is one.
///
/// Used for the affix of `(prefix "u_")` / `(suffix "_v2")`. A mapper's string
/// has to be a literal because it decides the output row's labels, so a
/// variable here is an error the caller reports.
pub(crate) fn string_literal_of(t: &TypeExpr) -> Option<String> {
    match t {
        TypeExpr::Str(s, _) => Some(s.clone()),
        _ => None,
    }
}

/// Compute the kind of a type. Variables and rigid variables look up their
/// kind in the `vars` vector (passed separately to avoid borrowing issues).
pub(crate) fn kind_of(t: &Ty, vars: &[VarInfo]) -> Kind {
    match t {
        Ty::Var(v) => vars[*v as usize].kind,
        Ty::Rigid(v, _) => vars[*v as usize].kind,
        // `??r` is a row and `??g` a phase: the marker is instantiated to a
        // variable of the kind it carries, at each use.
        Ty::Poly(_, _, kind) => *kind,
        Ty::Gen(_) => Kind::Type, // schemes handle their own kinding
        // A literal type is an ordinary type: it unifies only with itself.
        Ty::Sym(_) => Kind::Type,
        // A type-level number is not a type of anything; it is a parameter.
        Ty::Nat(_) => Kind::Type,
        // The four phases. `const` is one of them — it is the unit of `mix`, not
        // the absence of a phase — and all four occupy `expr`'s first slot.
        Ty::Con("const" | "col" | "agg" | "win", args) if args.is_empty() => Kind::Phase,
        Ty::Con("expr", args) if args.len() == 3 => Kind::Type,
        Ty::Con(
            "KeyMapId" | "KeyMapCompose" | "KeyMapRename" | "labelPrefix" | "labelSuffix"
            | "labelRename",
            _,
        ) => Kind::KeyMap,
        Ty::Con(head, args) if mapper_parameters(head, args.len()).is_some() => Kind::ValueMap,
        Ty::Con(_, _) => Kind::Type,
        Ty::Fun(_, _) => Kind::Type,
        Ty::Row(_, _) => Kind::Row,
        Ty::Empty => Kind::Row,
        // A stuck row operation is a row: `merge`/`mapValue`/`removeKey` all
        // produce rows, and a term waiting to reduce does not change its result's
        // kind.
        Ty::Stuck(..) => Kind::Row,
        Ty::MapKey(_, _) => Kind::Row,
        // A key affix is a `KeyMap`-kinded symbol: the argument of `keyMap`.
        Ty::KeyAffix(_, _) => Kind::KeyMap,
    }
}

pub(crate) const SCALARS: &[&str] = &[
    "int",
    "float",
    "string",
    "bool",
    "date",
    "timestamp",
    "json",
];

/// Type constructors usable in signatures, with their arities.
pub(crate) const CONS: &[(&str, usize)] = &[
    ("int", 0),
    ("float", 0),
    ("string", 0),
    ("bool", 0),
    ("date", 0),
    ("timestamp", 0),
    ("json", 0),
    // `decimal p s`: both arguments are `TypeExpr::Nat`, and the checker reads
    // them as the precision and the scale. The widest portable family is 38
    // digits (Trino, Spark, DuckDB and MySQL all cap there), so the language
    // states that rather than either engine's best.
    ("decimal", 2),
    ("maybe", 1),
    ("list", 1),
    ("query", 1),
    ("expr", 3),
    ("row", 1),
    ("const", 0),
    ("join", 2),
    // `col`, `agg` and `win` are **phases**, not constructors: they appear as
    // `expr`'s first argument and nowhere else. They are listed because a
    // signature writes them as bare names, and the closed-type-name rule would
    // otherwise reject them.
    ("col", 0),
    ("agg", 0),
    ("win", 0),
    ("winspec", 1),
    ("sortkey", 1),
    // `keyMap ?m ?r` — the row term for a key mapping. `keymapper ?m` binds a
    // mapper variable of kind KeyMap.
    ("keyMap", 2),
    ("keymapper", 1),
    // The key-parameter markers. A key stage reads its key from the
    // application, where the literal still is, so its parameter carries a
    // marker instead of a value type; `key_stage` recognises it and records the
    // literal in the stage's constraint or witness.
    // `merge ?r ?s` — right-biased union, the row former `update` produces.
    ("merge", 2),
    // `joinOverlay ?l ?r` — the row a join produces: a name both sides have is
    // renamed in the right operand rather than shadowed. Its own constructor
    // because which names collide depends on the left, so it is not `merge`.
    ("joinOverlay", 2),
    // `mapValue ?w r` — the row term for a uniform type wrapper. `w` is the
    // wrapper marker, read at the application like a key.
    ("mapValue", 2),
    ("valuemapper", 1),
    // `symbol ?k` — a column label, read at the application like a key. The
    // literal name is what `omit`/`prefix`/`suffix` take as their argument.
    ("symbol", 1),
    // `removeKey ?k ?r` — the row former for dropping one column. `k` is a
    // label type (`Sym` or a `symbol` variable); see `reduce_removekey`.
    ("removeKey", 2),
    // `present ?k ?r` — the row former for making one nullable column non-null.
    // `k` is a label type, as `removeKey's is; see `reduce_present`.
    ("present", 2),
    // `columnLabel ?k ?e` — a column parameter: the label is read from the field
    // reference at the use site, and `?e` is the `expr` the reference must have
    // (`expr col ?r (maybe ?a)`). The row travels inside `?e` and is unified
    // there, so the reference is checked against the *whole* expression type —
    // not just its value, which is what a bare `maybe ?a` slot would do and
    // which a column reference can never equal. See `requirePresent`.
    ("columnLabel", 2),
    // `prependSym k` / `appendSym k` — label-driven prefix and suffix mappers.
    ("prependSym", 1),
    ("appendSym", 1),
    ("labelPrefix", 1),
    ("labelSuffix", 1),
];

/// Returns the expected kinds for each type constructor's arguments.
/// Most take Type arguments, but query/winspec/sortkey take Row arguments.
pub(crate) fn expected_arg_kinds(con: &str) -> &'static [Kind] {
    match con {
        "query" => &[Kind::Row],
        "join" => &[Kind::Row, Kind::Row],
        "winspec" => &[Kind::Row],
        "sortkey" => &[Kind::Row],
        "expr" => &[Kind::Phase, Kind::Row, Kind::Type],
        "maybe" | "list" => &[Kind::Type],
        "present" => &[Kind::Type, Kind::Row],
        "columnLabel" => &[Kind::Type, Kind::Type],
        _ => &[],
    }
}

/// A constructor with just its final value argument missing is a value mapper.
pub(crate) fn mapper_parameters(
    head: &str,
    supplied: usize,
) -> Option<(&'static str, &'static [Kind])> {
    let (last, prefix) = expected_arg_kinds(head).split_last()?;
    if *last != Kind::Type || prefix.len() != supplied {
        return None;
    }
    CONS.iter()
        .find(|(name, _)| *name == head)
        .map(|(name, _)| (*name, prefix))
}

pub(crate) const NULLABLE: &str = "expected a non-null value, found a `maybe`; use `x ?? default` \
                        (or `isNull` / `isNotNull` to test it)";

/// A `maybe bool` where a plain `bool` is wanted, **as a condition**.
///
/// The generic [`NULLABLE`] advice is wrong here: `x ?? default` answers "NULL
/// means `default`", which for a predicate decides which rows survive. A filter
/// over a nullable condition is `whereTrue`, and `isTrue` makes the same choice on
/// the value, so those are what the message offers.
pub(crate) const NULLABLE_CONDITION: &str =
    "a condition must be a non-null `bool`; this one is a `maybe bool`. \
     Use `whereTrue p` to keep the rows where `p` is TRUE (a NULL condition drops \
     the row), or `isTrue p` to read NULL as false on the value";

/// An aggregate reaching a phase that must be row or window: next to a
/// plain column, or as a `select` field.
pub(crate) const UNGROUPED: &str =
    "aggregates cannot mix with ungrouped columns or be `select` fields; \
                         aggregate in `agg`, with columns wrapped in `group`";

/// How many forward-referenced definitions one scheme may resolve before the
/// checker reports the chain instead of overflowing the native stack. A
/// `def_scheme` level costs tens of kilobytes of stack, and a checker runs on
/// threads as small as a 2 MB test or embedder thread, so this stays well
/// under that. Real code defines a name before the definitions that use it.
pub(crate) const MAX_DEF_DEPTH: usize = 24;

/// The IR phase a phase type stands for, once it is known.
pub(crate) fn phase_of(t: &Ty) -> Option<Phase> {
    match t {
        Ty::Con("const", _) => Some(Phase::Const),
        Ty::Con("col", _) => Some(Phase::Col),
        Ty::Con("agg", _) => Some(Phase::Agg),
        Ty::Con("win", _) => Some(Phase::Win),
        _ => None,
    }
}

pub(crate) fn row_or_tail(fs: Vec<(String, Ty)>, tail: Ty) -> Ty {
    if fs.is_empty() {
        tail
    } else {
        row(fs, tail)
    }
}

/// The default type a literal's value has, when it has one.
///
/// `nothing` is `None`: its type is `maybe ?a`, which is not a scalar name, and
/// it is the one literal that is not *lifted* from a plain value — see
/// `infer_lit`.
pub(crate) fn lit_name(l: &ast::Lit) -> Option<&'static str> {
    match l {
        ast::Lit::Int(_) => Some("int"),
        ast::Lit::Float(_) => Some("float"),
        ast::Lit::Str(_) => Some("string"),
        ast::Lit::Bool(_) => Some("bool"),
        ast::Lit::Null => None,
    }
}

/// The spelling an operator name stands for: `_+_` → `+`.
///
/// The inverse of `cagara_syntax::op_name`, and the same unwrapping
/// `cagara_syntax::ops::op_spelling` does (that one is private to the syntax
/// crate). `None` when `n` is not an underscore-wrapped name.
pub(crate) fn op_spelling(n: &str) -> Option<&str> {
    n.strip_prefix('_')?.strip_suffix('_')
}

/// `_+_` → `+` in messages.
pub(crate) fn op_name(n: &str) -> &str {
    match op_spelling(n) {
        Some(op) if !op.is_empty() => op,
        _ => n,
    }
}

pub(crate) fn is_join(t: &Ty) -> bool {
    matches!(t, Ty::Con("join", _))
}

/// Reduce `removeKey ?k row` when `row` is closed. Removes the field named `k`
/// and keeps the order of the rest. Returns `None` while the row is open, or
/// when `k` is absent: the caller reports that as a missing column.
pub(crate) fn reduce_removekey(label: &Ty, row: &Ty) -> Option<Ty> {
    // The label is a type-level literal. A variable label is not known yet,
    // so the term waits.
    let Ty::Sym(k) = label else {
        return None;
    };
    match row {
        Ty::Empty => None,
        Ty::Row(fields, tail) if matches!(tail.as_ref(), Ty::Empty) => {
            if !fields.iter().any(|(n, _)| n == k) {
                return None;
            }
            let kept: Vec<(String, Ty)> = fields.iter().filter(|(n, _)| n != k).cloned().collect();
            // A row with no fields *is* the empty row, and the empty row has one
            // spelling: `Ty::Empty`. Building `Row([], Empty)` instead was a
            // second spelling of it, and the stage check compared the two for
            // equality — so `t & omit "c"` over a one-column table panicked in
            // `row_stage_agrees` with "did not produce its output row from its
            // input row" for a program that is otherwise well typed.
            Some(row_or_tail(kept, Ty::Empty))
        }
        _ => None,
    }
}

/// Why `present k r` could not reduce, when it is the program's fault rather
/// than an operand that is still open.
///
/// The two cases are distinguished because they need different advice, and
/// because both are decidable the moment the row closes: the field is there and
/// is not nullable (`requirePresent .id`), or the field is not there at all
/// (`requirePresent .missing`). Anything else — an unbound label, a row with an
/// open tail — is a wait, and [`reduce_present`] answers `Ok(None)` for it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PresentError {
    /// The column exists and its type is not `maybe`.
    NotNullable { label: String, found: Ty },
    /// The row is closed and has no such column.
    MissingLabel {
        label: String,
        fields: Vec<(String, Ty)>,
    },
}

/// Reduce `present key row`: the field `k` goes from `maybe a` to `a`.
///
/// `Err` when the row is closed and the operation cannot apply, `Ok(None)` while
/// an operand is still open. Only the caller that owns the operation reports the
/// error; a comparison met through the term treats both as "not yet", which is
/// why the two are not one `Option`.
pub(crate) fn reduce_present(label: &Ty, row: &Ty) -> Result<Option<Ty>, PresentError> {
    let Ty::Sym(key) = label else {
        return Ok(None);
    };
    let Ty::Row(fields, tail) = row else {
        return Ok(None);
    };
    // An open tail may still turn out to carry the column.
    if !matches!(tail.as_ref(), Ty::Empty) {
        return Ok(None);
    }
    let Some((_, value)) = fields.iter().find(|(name, _)| name == key) else {
        return Err(PresentError::MissingLabel {
            label: key.clone(),
            fields: fields.clone(),
        });
    };
    let Ty::Con("maybe", inner) = value else {
        // The column's *type* may still be a variable — the row closed before
        // the column did, which is the ordinary order for a pipeline. That is a
        // wait; only a resolved non-nullable type is the stage's error.
        if matches!(value, Ty::Var(_) | Ty::Rigid(..)) {
            return Ok(None);
        }
        return Err(PresentError::NotNullable {
            label: key.clone(),
            found: value.clone(),
        });
    };
    let refined = fields
        .iter()
        .map(|(name, ty)| {
            if name == key {
                (name.clone(), inner[0].clone())
            } else {
                (name.clone(), ty.clone())
            }
        })
        .collect();
    Ok(Some(Ty::Row(refined, tail.clone())))
}

#[cfg(test)]
mod removekey_tests {
    use super::*;

    fn row3() -> Ty {
        row_or_tail(
            vec![
                ("a".into(), con("int")),
                ("b".into(), con("string")),
                ("c".into(), con("float")),
            ],
            Ty::Empty,
        )
    }

    #[test]
    fn removes_the_named_field_and_keeps_order() {
        let out = reduce_removekey(&Ty::Sym("b".into()), &row3()).expect("b is present");
        let (fs, tail) = match out {
            Ty::Row(fs, tail) => (fs, *tail),
            other => panic!("expected a row, got {other:?}"),
        };
        let names: Vec<&str> = fs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["a", "c"]);
        assert_eq!(tail, Ty::Empty);
    }

    #[test]
    fn absent_field_does_not_reduce() {
        assert!(reduce_removekey(&Ty::Sym("zz".into()), &row3()).is_none());
    }

    #[test]
    fn open_row_does_not_reduce() {
        let open = row_or_tail(vec![("a".into(), con("int"))], Ty::Rigid(0, "t".into()));
        assert!(reduce_removekey(&Ty::Sym("a".into()), &open).is_none());
    }

    #[test]
    fn variable_label_does_not_reduce() {
        // The label is still unknown, so the term must wait for it.
        let var_label = Ty::Rigid(0, "k".into());
        assert!(reduce_removekey(&var_label, &row3()).is_none());
    }
}

#[cfg(test)]
mod keymap_baseline_tests {
    use super::*;

    fn row2() -> Ty {
        row_or_tail(
            vec![("id".into(), con("int")), ("name".into(), con("string"))],
            Ty::Empty,
        )
    }

    /// A rename mapper renames one key and leaves the rest.
    ///
    /// It is the first `KeyMap` whose result depends on *which* key it sees, so
    /// it is also the test that `apply` is called per field rather than once for
    /// the row.
    #[test]
    fn a_rename_mapper_touches_one_key() {
        let km = KeyMap::Rename("name".into(), "label".into()).to_ty();
        let out = reduce_mapkey(&km, &row2()).expect("a closed row reduces");
        assert_eq!(
            names(&out),
            vec!["id".to_string(), "label".to_string()],
            "`name` became `label`, and `id` is untouched"
        );
        // The two spellings it round-trips through: the closed form a stored
        // term carries, and the open form a signature carries.
        assert_eq!(
            KeyMap::of_ty(&Ty::Con(
                "KeyMapRename",
                vec![
                    Ty::KeyAffix("KeyAffix", "name".into()),
                    Ty::KeyAffix("KeyAffix", "label".into()),
                ]
            )),
            Some(KeyMap::Rename("name".into(), "label".into()))
        );
        assert_eq!(
            KeyMap::of_label_ty(&Ty::Con(
                "labelRename",
                vec![Ty::Sym("name".into()), Ty::Sym("label".into())]
            )),
            Some(KeyMap::Rename("name".into(), "label".into()))
        );
    }

    fn names(t: &Ty) -> Vec<String> {
        match t {
            Ty::Row(fs, _) => fs.iter().map(|(n, _)| n.clone()).collect(),
            other => panic!("expected a row, got {other:?}"),
        }
    }

    #[test]
    fn prefix_renames_every_field_in_order() {
        let km = KeyMap::Prefix("u_".into()).to_ty();
        let out = reduce_mapkey(&km, &row2()).expect("closed row reduces");
        assert_eq!(names(&out), vec!["u_id", "u_name"]);
    }

    #[test]
    fn suffix_renames_every_field_in_order() {
        let km = KeyMap::Suffix("_v2".into()).to_ty();
        let out = reduce_mapkey(&km, &row2()).expect("closed row reduces");
        assert_eq!(names(&out), vec!["id_v2", "name_v2"]);
    }

    #[test]
    fn variable_mapper_does_not_reduce() {
        let km = Ty::Rigid(0, "m".into());
        assert!(reduce_mapkey(&km, &row2()).is_none());
    }
}

#[cfg(test)]
mod label_mapper_tests {
    use super::*;

    #[test]
    fn bound_label_decodes_to_prefix() {
        let t = Ty::Con("labelPrefix", vec![Ty::Sym("u_".into())]);
        assert_eq!(KeyMap::of_label_ty(&t), Some(KeyMap::Prefix("u_".into())));
    }

    #[test]
    fn bound_label_decodes_to_suffix() {
        let t = Ty::Con("labelSuffix", vec![Ty::Sym("_v2".into())]);
        assert_eq!(KeyMap::of_label_ty(&t), Some(KeyMap::Suffix("_v2".into())));
    }

    #[test]
    fn open_label_does_not_decode() {
        let t = Ty::Con("labelPrefix", vec![Ty::Rigid(0, "k".into())]);
        assert_eq!(KeyMap::of_label_ty(&t), None);
    }
}
