//! A diagnostic points at the expression that is wrong.
//!
//! The reader's question is "what do I change". A span one or more levels out —
//! the enclosing `select`, a sibling argument — answers a different question and
//! costs a search. These cases are the shapes where the answer used to be wrong.

use cagara_hir::Workspace;

/// Every error, as `(line, col, text at that position)`.
///
/// The text is taken from the source at the reported position, so a test can say
/// "the caret is on `length`" instead of asserting a column number that a
/// formatting change would move.
fn errors(src: &str) -> Vec<(u32, u32, String)> {
    let ws = Workspace::from_source(src);
    let tc = cagara_hir::check(&ws);
    let lines: Vec<&str> = src.lines().collect();
    tc.errors()
        .iter()
        .map(|e| {
            let line = lines.get(e.diag.line - 1).copied().unwrap_or_default();
            let at = line.get(e.diag.col - 1..).unwrap_or_default();
            (
                e.diag.line as u32,
                e.diag.col as u32,
                at.chars().take(24).collect(),
            )
        })
        .collect()
}

fn only(src: &str) -> (u32, u32, String) {
    let all = errors(src);
    assert_eq!(all.len(), 1, "expected one error, got {all:?}");
    all.into_iter().next().expect("one")
}

const T: &str = "t : query { s = maybe string, n = int } = table \"s\" \"t\"\n";

/// The failing expression is the argument of a *constant* neighbour, so nothing
/// else in the call can be blamed.
#[test]
fn a_failing_argument_is_the_one_named() {
    let (_, _, at) = only(&format!("{T}q = t & update {{ x = length .s }}\n"));
    // The column is what the fix wraps; the enclosing call is just where it is
    // read, and `length` itself is written correctly.
    assert!(at.starts_with(".s"), "reported at {at:?}, not the argument");
}

/// The reported shape: the failing expression is nested inside another call's
/// argument list, with a sibling argument that is well typed.
///
/// `length .s` wants a non-null `string` and `.s` is a `maybe string`, so that is
/// where the caret belongs — not on `.s ?? ""`, the third argument of
/// `substring`, which is written correctly.
#[test]
fn a_failing_expression_nested_in_arguments_is_named() {
    let (_, _, at) = only(&format!(
        "{T}q = t & update {{ x = substring 3 (length .s - 4) (.s ?? \"\") }}\n"
    ));
    // `.s` is the thing to change (it needs `?? ""`), and it is inside `length .s`.
    // Naming the column rather than the enclosing call is the useful answer: the
    // caret lands on the operand the fix goes around.
    assert!(
        at.starts_with(".s"),
        "reported at {at:?}; the wrong part is the `.s` inside `length .s`"
    );
}

/// The same nesting one level deeper: the reader has to reach the innermost
/// expression that is actually wrong.
#[test]
fn a_failing_expression_two_calls_deep_is_named() {
    let (_, _, at) = only(&format!(
        "{T}q = t & select {{ x = concat (toString (length .s)) \"x\" }}\n"
    ));
    assert!(at.starts_with(".s"), "reported at {at:?}");
}

/// A projection field whose whole expression is wrong still points at the field's
/// value, not at the `select` keyword. This is the case fixed already; it stays
/// here so a later change to the machinery cannot undo it.
#[test]
fn a_field_failure_points_at_the_value() {
    let (_, _, at) = only(&format!("{T}q = t & select {{ n2 = length .s }}\n"));
    assert!(at.starts_with(".s"), "reported at {at:?}");
}

/// A `where` predicate is the same question: the caret belongs on the comparison
/// that mixes a nullable column with a present literal.
#[test]
fn a_predicate_failure_points_at_the_comparison() {
    let (_, _, at) = only(&format!(
        "{T}q = t & where (.s == \"x\") & select {{ .n }}\n"
    ));
    assert!(
        at.starts_with(".s") || at.starts_with("(.s"),
        "reported at {at:?}"
    );
}
