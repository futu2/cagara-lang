//! Phase and join-side rules shared by the type checker (on phase types)
//! and the IR validator (on IR phases), so both accept the same programs
//! and report them the same way.

use crate::ir::Phase;
use std::collections::HashSet;

/// A join-side column (`.<x`, `.>x`) outside a join predicate.
pub const JOIN_ONLY: &str =
    "`.<x` and `.>x` refer to the inputs of a join and can only be used in a join predicate";

/// Fields of a window spec record (`{ partition = [..], order = [..], frame = .. }`).
/// The checker and source elaborator share these names.
pub mod winspec {
    pub const PARTITION: &str = "partition";
    pub const ORDER: &str = "order";
    pub const FRAME: &str = "frame";

    /// Every field, in the order diagnostics list them.
    pub const ALL: &[&str] = &[PARTITION, ORDER, FRAME];

    /// `partition, order, frame`, for an error message.
    pub fn names() -> String {
        ALL.join(", ")
    }

    /// Is `name` a window spec field?
    #[cfg(test)]
    pub(crate) fn is_field(name: &str) -> bool {
        ALL.contains(&name)
    }
}

/// Is `name` — the `_op_` spelling an operator desugars to — one of the
/// pipeline stage shorthands? A stage built with one of these is located at
/// its argument (the stage) rather than at the whole pipeline, so a
/// diagnostic points at the stage that failed.
///
/// Which operators are stages is not listed here: an operator is a stage when
/// its fixity equals `&`'s in the fixed table, so the table, not this file,
/// decides which spellings are shorthands.
#[cfg(test)]
pub(crate) fn is_pipe_name(name: &str) -> bool {
    cagara_syntax::ops().is_stage_name(name)
}

/// A plain column (`.x`) in a join predicate.
pub fn needs_side(n: &str) -> String {
    format!("join predicates must say which input a column comes from: `.<{n}` (left) or `.>{n}` (right)")
}

/// Where an expression is used by a query stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Where,
    /// A field of `select`.
    Select,
    /// A field of `agg`.
    Agg,
    /// A sort key, or a window's partition / order key.
    Key,
    JoinOn,
}

impl Place {
    /// The highest phase this position accepts.
    ///
    /// A position is not a rule about phases, it is an upper bound: an
    /// expression of phase `p` belongs here exactly when `p ≤ cap`. That is why
    /// there is no table of (place, phase) pairs — see [`place`].
    ///
    /// * `where`, a sort/partition key, and a join predicate read one row, so
    ///   they accept up to `row`. They are *not* the same position — the
    ///   diagnostic for an aggregate differs, because only a `where` has an
    ///   `agg` stage to point at as the fix — but they share a bound.
    /// * `select` accepts `win`: that is where a window is computed, and a row
    ///   expression is also fine there.
    /// * `agg` accepts only `agg`, because everything it produces is one.
    pub fn cap(self) -> Phase {
        match self {
            Place::Where | Place::Key | Place::JoinOn => Phase::Col,
            Place::Select => Phase::Win,
            Place::Agg => Phase::Agg,
        }
    }
}

/// May an expression of phase `p` be used at `place`? Messages for
/// `select` / `agg` fields follow the field's label (`field `x` ...`).
///
/// One rule: `p ≤ cap(place)`. The message is *not* derived from the order —
/// each pair has its own rewrite, and a phase error that only said "too high"
/// would leave the reader to work out which stage to move the expression to.
/// The order decides *whether* it is an error; this decides what to say.
pub fn place(place: Place, p: Phase) -> Result<(), String> {
    use Phase::*;
    if p.is_below(place.cap()) {
        return Ok(());
    }
    let msg = match (place, p) {
        (Place::Where, Agg) => {
            "`where` cannot filter on an aggregate; filter the output of an `agg` stage instead"
        }
        (Place::Where, Win) => {
            "`where` cannot filter on a window function; `select` it first, then filter the new column"
        }
        (Place::Select | Place::Agg, _) => return Err(field_phase_mismatch(p, place.cap())),
        (Place::Key, Agg | Win) => {
            "sort and partition keys must be plain column expressions; \
             compute aggregates or windows in an earlier stage"
        }
        (Place::JoinOn, Agg | Win) => {
            "join predicates cannot contain aggregates or window functions"
        }
        // `agg` accepting nothing above `agg` is the only remaining pair, and the
        // order above already refuses it, so this arm is the unreachable half of
        // the match: keeping it would be a second copy of the rule.
        (_, _) => unreachable!("`place` accepts everything below its cap"),
    };
    Err(msg.into())
}

/// Explain a failed phase check without assuming which function consumed the record.
pub(crate) fn field_phase_mismatch(actual: Phase, expected: Phase) -> String {
    use Phase::*;
    match (actual, expected) {
        (Agg, Win) => "is an aggregate; aggregates belong in `agg`, not `select`".into(),
        (Col, Agg) => {
            "uses a column that is not grouped; wrap it in `group` or aggregate it".into()
        }
        (Win, Agg) => "is a window function; compute it in a `select` stage after `agg`".into(),
        _ => format!(
            "has phase {}; expected at most {}",
            actual.name(),
            expected.name()
        ),
    }
}

/// Phase of an expression built from parts of phases `a` and `b`.
///
/// The partial join of the phase order ([`Phase::join`]). `const` is the unit;
/// an uncovered pair is a clash whose wording is [`clash`]'s.
pub fn mix(a: Phase, b: Phase) -> Result<Phase, String> {
    match a.join(b) {
        Some(p) => Ok(p),
        None => Err(clash(a, b)),
    }
}

/// Why parts of phases `a` and `b` cannot be combined.
pub fn clash(a: Phase, b: Phase) -> String {
    use Phase::*;
    match (a, b) {
        (Agg, Win) | (Win, Agg) => {
            "mixes an aggregate with a window function; use `agg` first, then `select` the window"
                .into()
        }
        (Agg, _) | (_, Agg) => "aggregates cannot nest or mix with ungrouped columns; wrap \
                                columns in `group`, or aggregate in an earlier `agg` stage"
            .into(),
        _ => "window functions cannot nest; compute the inner window in an earlier `select` stage"
            .into(),
    }
}

/// An argument of an aggregate, group key, or window function (`what`)
/// must be a row expression: aggregates and windows do not nest.
///
/// The bound is `row`, the same upper bound [`Place::Where`] uses, and the
/// reason is the same: such an argument is read once per row.
pub fn nested(what: &str, p: Phase) -> Result<(), String> {
    if p.is_below(Phase::Col) {
        return Ok(());
    }
    Err(match p {
        Phase::Agg => format!(
            "{what} contains an aggregate; aggregates cannot nest (aggregate in an earlier `agg` stage)"
        ),
        _ => format!(
            "{what} contains a window function; windows cannot nest (compute it in an earlier `select` stage)"
        ),
    })
}

/// Output columns of a join: the left input's, then the right input's that
/// the left does not have (the left one wins on a name collision).
pub fn join_columns<T: Clone>(left: &[(String, T)], right: &[(String, T)]) -> Vec<(String, T)> {
    let mut out = left.to_vec();
    let mut taken: HashSet<String> = left.iter().map(|(name, _)| name.clone()).collect();
    for (name, ty) in right {
        // A name both sides have is **renamed**, not dropped.
        //
        // Dropping it made the right column unreachable: `.<x`/`.>x` name the
        // inputs only inside the predicate, so after the join there was no way to
        // ask for it, and `.id` silently meant the left one. A warning was the
        // previous answer, and a warning does not stop a wrong answer.
        //
        // Renaming loses nothing and needs no diagnostic: the column is there
        // under a name that says where it came from. `right_` is the prefix the
        // old warning suggested, so a reader following that advice and a reader
        // letting the compiler do it get the same query.
        let name = if taken.contains(name.as_str()) {
            renamed(name, &taken)
        } else {
            name.clone()
        };
        taken.insert(name.clone());
        out.push((name, ty.clone()));
    }
    out
}

/// `id` → `right_id`, and `right_id` → `right_right_id` if that is taken too.
///
/// A fixed prefix rather than a counter: `id_2` says nothing about *why*, and the
/// number depends on how many joins came before, which is not something a reader
/// can predict from the query in front of them. Repeated prefixing terminates
/// because each round adds a name that was not there, and a schema cannot have
/// infinitely many columns.
fn renamed(name: &str, taken: &HashSet<String>) -> String {
    let mut candidate = format!("right_{name}");
    while taken.contains(candidate.as_str()) {
        candidate = format!("right_{candidate}");
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pair of phases, in one place: the tests below are all statements
    /// about this matrix, and a phase added later should fail them rather than
    /// slip through a match arm nobody wrote.
    const PHASES: [Phase; 4] = [Phase::Const, Phase::Col, Phase::Agg, Phase::Win];

    #[test]
    fn the_phase_order_is_a_partial_order() {
        for a in PHASES {
            // Reflexive.
            assert!(a.is_below(a), "{a:?} should be below itself");
            for b in PHASES {
                // Antisymmetric: `a ≤ b` and `b ≤ a` only when they are equal.
                if a.is_below(b) && b.is_below(a) {
                    assert_eq!(a, b, "{a:?} and {b:?} cannot each be below the other");
                }
                for c in PHASES {
                    // Transitive.
                    if a.is_below(b) && b.is_below(c) {
                        assert!(a.is_below(c), "{a:?} ≤ {b:?} ≤ {c:?} but not {a:?} ≤ {c:?}");
                    }
                }
            }
        }
        // `const` is the unique bottom. There is no unique top: `agg` and `win`
        // are both maximal, and that is exactly the incomparability the two
        // missing joins describe — an aggregate and a window are not two amounts
        // of the same thing, they are different things.
        for p in PHASES {
            assert!(Phase::Const.is_below(p), "`const` is below every phase");
        }
        let maximal: Vec<Phase> = PHASES
            .into_iter()
            .filter(|&p| PHASES.iter().all(|&q| !p.is_below(q) || p == q))
            .collect();
        assert_eq!(maximal, vec![Phase::Agg, Phase::Win], "two maximal phases");
        // The two pairs with no join, stated as a fact rather than left implicit
        // in `join`'s match: these are the semantic gaps, and a reader should be
        // able to find them without decoding an exhaustive match.
        assert!(!Phase::Col.is_below(Phase::Agg) && !Phase::Agg.is_below(Phase::Col));
        assert!(!Phase::Win.is_below(Phase::Agg) && !Phase::Agg.is_below(Phase::Win));
    }

    #[test]
    fn the_join_is_the_least_upper_bound_of_the_order() {
        for a in PHASES {
            for b in PHASES {
                match a.join(b) {
                    Some(j) => {
                        // A real upper bound, and the *least* one: nothing below
                        // `j` that is also above both operands may be smaller.
                        assert!(a.is_below(j) && b.is_below(j), "{a:?} ⊔ {b:?} = {j:?}");
                        for c in PHASES {
                            if a.is_below(c) && b.is_below(c) {
                                assert!(
                                    j.is_below(c),
                                    "{j:?} is not the least bound of {a:?}, {b:?}"
                                );
                            }
                        }
                        // Commutative.
                        assert_eq!(Some(j), b.join(a), "join must be commutative");
                    }
                    None => {
                        // No phase is above both: that is what "no join" means.
                        for c in PHASES {
                            assert!(
                                !(a.is_below(c) && b.is_below(c)),
                                "{a:?}, {b:?} do have a bound {c:?} after all"
                            );
                        }
                    }
                }
            }
        }
    }

    /// `place` is `p ≤ cap`, and nothing else. This is the property the
    /// rewrite put in place; before it, the accepted pairs were an eight-arm
    /// match and the bound existed only in the prose.
    #[test]
    fn phase_join_is_associative_where_defined_and_const_is_the_unit() {
        for a in PHASES {
            assert_eq!(
                a.join(Phase::Const),
                Some(a),
                "const should be the unit for {a:?}"
            );
            for b in PHASES {
                for c in PHASES {
                    // Partial associativity includes definedness: if either
                    // grouping has a join, the other must have the same one.
                    let left = a.join(b).and_then(|ab| ab.join(c));
                    let right = b.join(c).and_then(|bc| a.join(bc));
                    assert_eq!(left, right, "({a:?} ⊔ {b:?}) ⊔ {c:?}");
                }
            }
        }
    }

    #[test]
    fn a_place_accepts_exactly_the_phases_below_its_cap() {
        let places = [
            Place::Where,
            Place::Select,
            Place::Agg,
            Place::Key,
            Place::JoinOn,
        ];
        for at in places {
            for p in PHASES {
                assert_eq!(
                    place(at, p).is_ok(),
                    p.is_below(at.cap()),
                    "{at:?} with {p:?}"
                );
            }
        }
        // The caps themselves, spelled out: `select` is where a window is
        // computed, `agg` accepts only aggregates, and the row-reading positions
        // stop at `row`.
        assert_eq!(Place::Where.cap(), Phase::Col);
        assert_eq!(Place::Key.cap(), Phase::Col);
        assert_eq!(Place::JoinOn.cap(), Phase::Col);
        assert_eq!(Place::Select.cap(), Phase::Win);
        assert_eq!(Place::Agg.cap(), Phase::Agg);
    }

    /// Every refusal still says what to do about it. The order decides *whether*
    /// a pair is an error; it must not be used to word the message, because the
    /// rewrite differs per position.
    #[test]
    fn every_refused_placement_names_a_rewrite() {
        let places = [
            Place::Where,
            Place::Select,
            Place::Agg,
            Place::Key,
            Place::JoinOn,
        ];
        for at in places {
            for p in PHASES {
                let Err(msg) = place(at, p) else {
                    continue;
                };
                assert!(!msg.is_empty(), "{at:?}/{p:?} has an empty message");
                // Each message names the construct and at least one of the ways
                // out — a stage to move to, or a wrapper to add.
                assert!(
                    msg.contains("agg") || msg.contains("window") || msg.contains("group"),
                    "{at:?}/{p:?} does not say what is wrong: {msg}"
                );
            }
        }
    }

    /// The names used by the checker and source elaborator.
    #[test]
    fn shared_names_are_the_ones_the_prelude_uses() {
        assert_eq!(winspec::ALL, ["partition", "order", "frame"]);
        assert!(winspec::is_field("partition"));
        assert!(!winspec::is_field("qualify"));
        assert_eq!(winspec::names(), "partition, order, frame");
    }

    /// The pipeline is the one stage operator, and the prelude defines it.
    ///
    /// There used to be eleven: `&?`, `&=`, `&+`, `&*`, `&.`, `&-`, `&|`, `&!`,
    /// `&^`, `&~`, and `&` itself. A corpus of real queries used the shorthands
    /// eleven times against 341 named stages, so they were removed — a second
    /// spelling for every stage made every example harder to read, and the
    /// table only had to keep them in step.
    #[test]
    fn every_stage_shorthand_is_the_stage_it_spells() {
        let prelude = concat!(
            include_str!("../../../prelude/core.cagara"),
            include_str!("../../../prelude/std.cagara")
        );
        let ops = cagara_syntax::ops();
        // Every level-1 operator is a stage, and every one of them has a
        // definition: a spelling that parsed into nothing would be a name error
        // at the first use, so pin the two lists together.
        for spelling in ops.stages() {
            let name = cagara_syntax::op_name(spelling);
            assert!(
                prelude.contains(&format!("{name} :")),
                "`{spelling}` is a stage operator but `{name}` is not defined"
            );
            assert!(is_pipe_name(&name), "`{name}` must be recognised as a pipe");
        }
        // The join shorthands are operators but not stage links: they sit at
        // their own level, so `q & orders ? on` keeps the join on the right.
        for name in ["_?_", "_<?_", "_?>_", "_<?>_"] {
            assert!(!is_pipe_name(name), "`{name}` is a join, not a stage");
        }
        // And a plain operator is not a stage however it is spelled.
        for name in ["_+_", "_&&_", "_<<<_", "_$_"] {
            assert!(!is_pipe_name(name), "`{name}` is not a stage");
        }
    }
}
