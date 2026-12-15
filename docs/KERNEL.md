# The compiler kernel

Cagara is meant to be mostly library. This page is the ledger of what is **not**
a library: the primitives the Rust compiler implements, and the rule that
decides whether something new belongs in the kernel or in `prelude/`.

## The rule

A feature is kernel when it needs at least one of:

- a new primitive (`primitive "..."` in the prelude),
- a new type constructor or reduction rule (`check/ty.rs`, `check/reduce.rs`),
- a new checker constraint (`check/infer.rs`).

A signature, an overload, an equation (`f x = g x`), an alias or a `sql`
template is prelude. Everything a prelude equation can express belongs there:
`semiJoin` is `markExists` plus a filter and an `omit`; `antiJoin` is the same
with the condition negated; `crossJoin` is `innerJoin s true`; `nullsLast` is
`id`; `asc`/`desc` and `rollup`/`cube` are one-line equations over a primitive
that takes the word as a label.

Adding a primitive costs more than a prelude definition: a row in the table
below, an IR node or payload, a normalizer arm, a schema rule, a lowering arm, a
dialect decision, and a regression. Every row is a promise.

## The primitives

| primitive | what it is | why it cannot be a prelude equation |
|---|---|---|
| `__table` | the leaf: a schema and a table name, with the row closed by the signature | nothing else produces a row from a name |
| `__param` | an external value, named by a string and typed by the ascription at its use | the value is not in the program: only the primitive can turn a run-supplied literal (or a host placeholder) into an expression of a stated type |
| `__values` | a table made of literal rows | SQL's table-valued `VALUES` is not portable (sqlglot models it only as an `INSERT` source), and no prelude equation can turn data into a relation |
| `__where` | keep the rows where a `bool` holds | a filter is the smallest relational operation; `select` projects, it cannot drop rows |
| `__lift` | apply a function inside `maybe`, keeping `nothing` | it takes a lambda; a `sql` template takes values, not functions |
| `__unnest` | one row per element of a `list` column | it needs a lateral relation, and no stage composes one |
| `__select` | project a row | the output row is built from expressions, not from the input's keys |
| `__update` | project and merge over the input row | same, plus the left-biased row merge |
| `__omit` | drop one column named by a label | the column is known only at the call; this is a row former with a label |
| `__requirePresent` | keep the rows where one nullable column is present, and make it non-null | the column and its nullability are known only at the call; this is a row refinement with a label |
| `__prefix` | rename every column by a prefix | same row-level map, over key names |
| `__suffix` | rename every column by a suffix | same |
| `__agg` | group and aggregate | `group` is a binder; no scalar expression can open the phase |
| `__order` | sort by a list of sort keys | keys are a dedicated type and the clause is SQL syntax |
| `__limit` | keep the first `n` rows | paging decides which rows exist, not what a value is |
| `__offset` | skip the first `n` rows | same |
| `__distinct` | deduplicate whole rows | the key is "every column", which a prelude equation cannot name |
| `__in` | membership of a value in a list | SQL `IN`/array semantics; a dialect without a list type can still do this |
| `__filtered` | the aggregate over the rows a predicate keeps | the predicate is an argument of the aggregate, and `FILTER` versus `CASE` is the backend's choice |
| `__distinctAgg` | the aggregate over distinct arguments | it modifies the aggregate call, not its result |
| `__over` | the aggregate as a window function | it needs a window specification and a phase change |
| `__join` | join the two inputs with a predicate over both sides; the kind (`inner`, `left`, `right`, `full`) is a tag | two relations and a predicate over their joined row; the surviving side is part of the type rule, and the word is data |
| `__markExists` | the row plus an `exists` column | a correlated existence test as a value; no stage composes one |
| `__set` | a set operation, with the word as a tag | operand order and dedupe are positional; the operands' rows are compared, not merged |
| `__group` | a grouping key inside `agg` | a binder; a scalar expression cannot name a group |
| `__grouping` | a grouping set key (`rollup`, `cube`) | it changes which rows exist; the word is a label |
| `__sortKey` | a sort key with its direction | it builds a value of the `sortkey` type; the direction is a label |
| `__nullsFirst` | put NULLs first in a sort key | the default (last) is not spellable on a key, and this modifies a value rather than an expression |
| `__arrayAggBy` | an array aggregate with sort keys inside the call | SQL's `ARRAY_AGG(x ORDER BY k)` shape is an argument of the call |
| `__rename` | rename one column | a key-level rename; `select` drops the rest and `update` appends |
| `__list` | `__list:map` / `:filter` / `:flatMap`: apply a function to every element | the function is a compile-time value applied to a symbolic element; a `sql` template receives values, not functions, and the lambda/subquery spelling is the backend's |

## What is deliberately not here

**Spelling and dialect.** A dialect rule lives in `cagara-sql` — `dialect.rs`
for capabilities and rewrites, `intrinsics/` (by family) for the operations whose SQL
shape differs per target, `emulate.rs` for a construct a target cannot express
directly. A prelude template writes ANSI; the backend spells it for the target.
The `CAGARA_*` names are an internal vocabulary, never user-facing.

**Types.** A user cannot declare a type, so the type constructors (`expr`,
`query`, `row`, `maybe`, `list`, `decimal`, `winspec`, `sortkey`, …) and their
reduction rules are kernel. That is a property of the language, not a place to
move definitions; the prelude uses those constructors, it does not own them.

**The operator table.** Precedence has to be known before a file is parsed, so
the fixities live in `cagara-syntax` (`ops.rs`). The *meanings* of the operators
are prelude definitions.

## Keeping it small

The rule a feature has to pass, the current surface budget, and every feature
removed under it are in [`MINIMALITY.md`](MINIMALITY.md).

- `the_kernel_ledger_lists_every_primitive` in `crates/cagara-hir/src/primitive.rs`
  fails when the `PRIMS` table changes without this page. Adding a primitive is
  a deliberate edit to both.
- Before adding one, try, in order: a prelude equation, a `sql` template, a
  label or tag on an existing primitive, and only then a new primitive.
- A tag is the first choice when a new spelling has the same arity and a shared
  type rule — that is why the set operations and the four joins are one primitive
  each.
