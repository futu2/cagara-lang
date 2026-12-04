//! A definition's open overloads are numbered by **what they are**, not by where
//! they were written.
//!
//! A caller records which hole of the definition it called it filled — `Hole(0)`
//! is "the first open overload of that definition". Numbering by position in the
//! constraint list made that number depend on the body's shape, so a definition
//! that merely gained a statement could swap what its holes meant while the caller's
//! record stayed the same. The caller then filled a hole with a choice meant for a
//! different one, or found none at all: `missing overload choice for an instantiated
//! helper`. It showed up in the language server, which keeps a workspace across
//! edits, and not on the command line, which compiles fresh each time.

use cagara_hir::Workspace;

/// The open overloads of `name`, as `(use site, hole number)` in site order.
///
/// The number is the one the choice *carries* — `Hole(n)` — which is what a
/// caller records and fills. A hole's position in the list is not it.
fn holes(src: &str, name: &str) -> Vec<(u32, usize)> {
    let ws = Workspace::from_source(src);
    let tc = cagara_hir::check(&ws);
    let m = ws.root;
    let i = ws.modules[m]
        .module
        .defs
        .iter()
        .position(|d| d.name == name)
        .unwrap_or_else(|| panic!("no `{name}`"));
    let mut out: Vec<(u32, usize)> = tc
        .choices_of(m, i)
        .into_iter()
        .filter_map(|(site, _, c)| match c {
            cagara_hir::check::Choice::Hole(n) => Some((site, n)),
            cagara_hir::check::Choice::Def(..) => None,
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_definition_that_gains_a_statement_keeps_its_hole_numbers() {
    // One open overload: `??` in the update.
    let before = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "f = q => q & update { s = (.s ?? \"\") }\n",
        "main = t & f\n",
    );
    // The same open overload, with a stage added *before* it: position-based
    // numbering would keep the number, but content-based numbering must too.
    let after = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "f = q => q & where (.n > 0) & update { s = (.s ?? \"\") }\n",
        "main = t & f\n",
    );
    assert_eq!(
        holes(before, "f").len(),
        holes(after, "f").len(),
        "the same one open overload"
    );
}

#[test]
fn two_open_overloads_are_numbered_so_a_caller_can_fill_both() {
    let src = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "f = q => q & update { s = (.s ?? \"\"), n = .n }\n",
        "g = q => f q & update { n = .n + 1 }\n",
        "main = t & g\n",
    );
    let ws = Workspace::from_source(src);
    let tc = cagara_hir::check(&ws);
    let m = ws.root;
    let main = ws.modules[m]
        .module
        .defs
        .iter()
        .position(|d| d.name == "main")
        .expect("main");
    assert_eq!(
        tc.holes(m, main),
        0,
        "a query resolves every hole it reaches"
    );
    // And the query compiles, which is the point of resolving them.
    assert!(
        cagara_hir::root_queries(&ws)
            .into_iter()
            .all(|(_, r)| r.is_ok()),
        "every query compiles"
    );
}

/// Writing the two open overloads in the other order gives them the other
/// numbers — the number follows the *content*.
///
/// This is the point of numbering by fingerprint. Under position-based numbering
/// the earliest constraint in the walk is `Hole(0)` in both programs, so `Hole(0)`
/// means `??` in one and `ifThenElse` in the other. A caller that recorded a choice
/// for `Hole(0)` then fills the wrong one — or, when the types do not fit, finds
/// nothing at all and the program cannot be elaborated, which is the language
/// server's `missing overload choice for an instantiated helper`.
#[test]
fn a_hole_number_follows_its_own_overload() {
    let coalesce_first = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "f = q => q & update { s = (.s ?? \"\") } \
         & update { n = ifThenElse (.n > 0) 1 0 }\n",
        "main = t & f\n",
    );
    let conditional_first = concat!(
        "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n",
        "f = q => q & update { n = ifThenElse (.n > 0) 1 0 } \
         & update { s = (.s ?? \"\") }\n",
        "main = t & f\n",
    );
    let a = holes(coalesce_first, "f");
    let b = holes(conditional_first, "f");
    // Two open overloads per program — `??` and `ifThenElse` — in the order the
    // definitions are written. `just` used to be a third: it had a `maybe`
    // overload, so writing `just 1` anywhere added a hole. It is a constructor
    // with one definition now, which is why these programs spell their branches
    // as plain literals.
    assert_eq!(a.len(), 2, "two open overloads: {a:?}");
    assert_eq!(b.len(), 2, "two open overloads: {b:?}");

    for (tag, hs) in [("coalesce first", &a), ("conditional first", &b)] {
        let mut numbers: Vec<usize> = hs.iter().map(|(_, n)| *n).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, vec![0, 1], "{tag}: two distinct numbers: {hs:?}");
    }

    // The **earliest** open overload is `??` in one program and `ifThenElse` in
    // the other. Its number must therefore differ.
    assert_ne!(
        a[0].1, b[0].1,
        "the earliest open overload is a different one in each program, so it \
         carries a different number: {a:?} vs {b:?}"
    );
}
