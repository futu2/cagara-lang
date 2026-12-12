# Research records

These are **dated records, not documentation**. Each was written while deciding what
Cagara should become, and each is kept unedited — including the parts that turned out to
be wrong, because a survey that has been quietly corrected is no longer evidence of what
was known at the time.

| record | what it is |
|---|---|
| [`CORE-CALCULUS.md`](CORE-CALCULUS.md) | the core calculus: semantics layers, row types, phases, `maybe`, the stage boundary |
| [`CORE-CALCULUS-V2.md`](CORE-CALCULUS-V2.md) | the calculus rewritten kinds-first from the implementation audit; its proposal was adopted, so its `expr ?r a` quotations are the pre-change syntax it argued against |
| [`TYPE-SYSTEM-AUDIT.md`](TYPE-SYSTEM-AUDIT.md) | the rules that actually run in the implementation, each traced to a file and a line, and where each diverges from the draft |
| [`QUERY-ALGEBRA.md`](QUERY-ALGEBRA.md) | candidate relational algebras, and the orthogonal decomposition that was chosen |
| [`SQL-LOGIC-RESEARCH.md`](SQL-LOGIC-RESEARCH.md) | SQL's logic across seven layers, from relational calculus to U-semiring and structural recursion |
| [`TYPE-SYSTEM-RESEARCH.md`](TYPE-SYSTEM-RESEARCH.md) | `ReaderT rowShape`, sugar-free expressions, and what stays checkable |
| [`PURE-FP-DSL.md`](PURE-FP-DSL.md) | the argument for a total, lawful, deep-embedded Haskell-style DSL |
| [`EXPRESSING-SQL.md`](EXPRESSING-SQL.md) | the same theory expressed as writable code, construct by construct |
| [`DESIGN-REVIEW.md`](DESIGN-REVIEW.md) | a review of the 0.3.2 code, with its findings and proposals |
| [`OVERTURNED.md`](OVERTURNED.md) | the judgements the effect calculus made and later overturned, with the measurements that overturned them |
| [`TYPE-INFERENCE-AUDIT-2026-12.md`](TYPE-INFERENCE-AUDIT-2026-12.md) | an audit of one parameter used at several mentions: `??r`/`??g` freshness, definition signatures, and the diagnostics that hid the cause |

## Living specifications

Two documents here are **not** frozen records — they state what the type system *is*,
and they are kept current. Where one of them and a record disagree, the specification
is right (and the record is kept unedited as evidence of what was believed earlier).

| specification | what it defines |
|---|---|
| [`EFFECT-SYSTEM.md`](EFFECT-SYSTEM.md) | the calculus itself: kinds, the applicative/pointwise effect-indexed calculus over `Expr`, `Phase` as an effect grade with its subeffecting order, the four families of implicit coercion, rows as a closed function set, qualified types |
| [`TYPE-SYSTEM-SPEC.md`](TYPE-SYSTEM-SPEC.md) | how the implementation realises it: every rule traced to a line, plus where the two diverge |
| [`../MINIMALITY.md`](../MINIMALITY.md) | the test a feature has to pass, the surface budget, and what has been removed under it |

When the two specifications disagree, `EFFECT-SYSTEM.md` is the definition and
`TYPE-SYSTEM-SPEC.md` §13 lists the places where the implementation has not caught up.

**Read the records for the reasoning, not for the rules.** The documents that track the code
are one level up: [`../LEARN.md`](../LEARN.md) (a guide), [`../CORE.md`](../CORE.md)
(compile-time semantics), [`../NULLABILITY.md`](../NULLABILITY.md),
[`../ROW-TYPES.md`](../ROW-TYPES.md), [`../SQL-DIALECTS.md`](../SQL-DIALECTS.md),
[`../ARCHITECTURE.md`](../ARCHITECTURE.md), [`../ENGINE-TESTS.md`](../ENGINE-TESTS.md),
[`../PERFORMANCE.md`](../PERFORMANCE.md) and [`../PLAN.md`](../PLAN.md) (the current
boundaries and what is left). Where a record and a tracking document disagree, the tracking document is
right.

Their ```` ```cagara ```` examples are still compiled by
`crates/cagara-cli/tests/docs_are_true.rs`, so a record that quotes syntax the language
no longer accepts fails the build like any other document. That is deliberate: the prose
is frozen, but a stale *example* is a defect rather than a record.
