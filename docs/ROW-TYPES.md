# Row types

Cagara keeps query schemas in the type system. Rows are ordered fields with an
optional open tail, and `query ?r` carries a row `r`. The checker reduces row
operations when their inputs are known and retains them until an open row is
resolved.

## Open rows in signatures

A row type may name the fields a helper needs and leave the rest open:

```cagara
byId : expr col { id = int | ?r } int -> query { id = int | ?r } -> query { id = int | ?r } =
  i => q => where (.id == i) q
```

`{ id = int | r }` means “a row with an `int` column `id`, plus whatever `r`
turns out to be”; a call with a wider row instantiates `r` with the remaining
columns. The bare `query ?r` form says nothing about the row's fields, so a
helper that reads `.id` cannot be annotated with it — the checker reports “no
column `id`” because `r` is unconstrained. Name the field instead.

## Records of projection fields

`row` turns a schema into a record type. `mapValue (expr ?g ?r) ?s` keeps
`?s`'s labels and order and maps each value type `a` to `expr ?g ?r a`.
For instance, `row (mapValue (expr col ?r) { name = string })` is just
`row { name = expr col ?r string }`. The mapper is just a constructor missing
its final value argument: `mapValue list { id = int }` likewise reduces to
`{ id = list int }`. No `fields` constructor or type-level lambda is needed.

When checking a record against that map, the checker infers a common input
row and the least common phase of the fields (`const` for an empty record).
An ordinary scalar operation on a column needs `col`; adding a window raises
the record to `win`. Aggregates and ungrouped columns have no common phase.
A stage parameter instead gives the phase at which it checks its argument.
`win` here means a window is *allowed*, not that a window is *used*: both
`{ x = upper .name }` and `{ x = upper .name, n = rowNumber {} }` fit the
same parameter, without giving `upper .name` a different phase. The stage
also requires a nonempty result:

```cagara-fragment
update : row (mapValue (expr win ?r) ?s) -> query ?r -> query (merge ?r ?s)
```

For example, given input `{ id = int, active = bool }`, the argument of
`update { id = "redacted", old_id = .id }` produces the patch row
`{ id = string, old_id = int }`. Both expressions see the original input.
The result type `query (merge ?r ?s)` becomes
`query { id = string, active = bool, old_id = int }`.

`expr col ?r (row ?s)` denotes one expression returning a record. It is
not interchangeable with a record whose individual fields are expressions.

A column reference (`.age`) is a **requirement on a row**, not a rule that
builds one. It contributes a deferred `Cons::Field { label, value, row }` saying
"this row has a column named `age` whose type is this value", and the subject's
closed row decides both the position and the type. This is why
`users & where (.age > 1)` keeps the table's column order even though the
predicate is checked before the subject, and why a helper like
`adult = .age >= 18` carries the requirement in its scheme: the printed type
shows `{ age = ?b | ?c }` so a caller can see what the helper reads.

## Operations

| Type term | Meaning |
|---|---|
| `keyMap m r` | Apply a key mapper to every field name in `r` |
| `removeKey ?k ?r` | Drop the field named `k` from `r`; `k` is a label type (`symbol ?k`) |
| `present ?k ?r` | Change the `maybe a` field `k` of `r` to `a`; `k` is a label type |
| `mapValue w r` | Apply a value wrapper to every field type in `r` |
| `merge ?r ?s` | Overlay `s` on `r`; right-hand fields replace same-name fields |
| `joinOverlay ?r ?s` | The row a join produces: `r`'s columns, then `s`'s that `r` does not have; a colliding `s` name becomes `right_<name>` |

`removeKey` takes its label as a type. A signature names it with `symbol ?k`,
which the call site binds to the literal: `omit "name"` binds `k` to `"name"`,
so `omit : symbol ?k -> query ?r -> query (removeKey ?k ?r)` gives the output row
with that column removed. A missing column is still reported by the `omit`
stage's constraint (`Cons::Omit`), not by the reducer.

`present` is the refinement of one field, and it is where a `maybe` stops being
one. `requirePresent : columnLabel ?k (maybe ?a) -> query ?r -> query (present ?k
?r)` names its column with a **`columnLabel`**, not a `symbol`: the label is read
from the field reference at the use site (`requirePresent .email`), so `k` binds
to `"email"` and the reference is required to be `maybe ?a`. The string spelling
would let a name and the field the reader sees disagree, and a `symbol ?k`
parameter would put the label in a second argument the reader has to keep in
step by hand. The stage's constraint (`Cons::Present`) reports both ways the
operation cannot apply — no such column, or a column that is already non-null —
and the reducer answers "not yet" for anything still open.

`prefix` and `suffix` use the same label parameter, and their result names the
label-driven mapper built from it:

```cagara-fragment
prefix : symbol k -> query r -> query (keyMap (prependSym k) r)
suffix : symbol k -> query r -> query (keyMap (appendSym k) r)
```

The `k` bound at the call site is the same variable the result's mapper carries,
so the mapping cannot come from an unrelated witness. `prependSym k` /
`appendSym k` decode into an ordinary `prefix "s"` / `suffix "s"` mapper
(`labelPrefix`/`labelSuffix` in the type representation) once `k` is bound; while
`k` is still open — inside a helper — the term is retained exactly as a variable
mapper is.

A `symbol` position lifts a string literal to `Ty::Sym` rather than to
`string`, so a helper's parameter is generalized with its label intact and the
literal binds that same label at the use site — which is what lets the helper
stay polymorphic in both its affix and its row.

The stage a definition *is* comes from its own body, not from its result type:
each stage primitive's definition records its operation in the scheme it
publishes (`Scheme::stage`), so a use site names the operation it applied
without inspecting the type it produced. Recovering the stage from the result
is what used to break a body with two key stages; see
[`PLAN.md`](PLAN.md) under *Current boundaries*.

`Cons::Omit` is the source of the missing-column error: it is the `omit`
definition's own obligation, instantiated per use, and the reducer tells it
"not yet" (an open row or an unbound label) from "not there" (a known label over
a closed row).

Key mappers are first-order witnesses: `id`, `prefix "x"`, `suffix "x"`,
composition, and `rename "to" "from"`. `prefix` and `suffix` read their literal
argument at the call site, so a helper can remain polymorphic in its mapper and row:

```cagara
addPrefix = p => q => q & prefix p
```

The **type former** `mapValue ?w r` supports three wrapper labels. There is no
query stage that applies a wrapper to a finished row — the labels are decoded by
one table (`check/reduce.rs`, `value_map_of`) and appear in signatures:

| Wrapper | Effect |
|---|---|
| `"nullable"` | Wrap every field type in `maybe` |
| `"list"` | Wrap every field type in `list` |
| `"id"` | The identity mapper — no change |

`"nullable"` is the one outer joins use, to make the missing side's columns
nullable. The wrappers are deliberately first-order; Cagara does not expose
higher-kinded type-level functions.

Two formers look alike and differ on collisions, which is why they have separate
names:

- **`merge ?r ?s`** keeps the left row's field positions, replaces collisions with
  the right row's types, and appends right-only fields. This is the row rule for
  `update` and for the `merge ?r ?s` term itself.
- **`joinOverlay ?r ?s`** keeps the left row's columns and *renames* a collision
  to `right_<name>` rather than replacing it, so both values stay readable. It is
  `rules::join_columns`, the same function the checker, the row type and the SQL
  take the join's output from — and it is what every join's signature says, so
  the declared row, the computed row and the emitted `AS` are one rule.

These are *type-level* row operations: the checker reduces them during
inference, and the row they build is what the enclosing stage's own constructors
read.

`keyMap` and `merge` have no stage spelling at all. `merge ?r ?s` is the row former
that `update` uses: fields in `?s` replace fields of the same name in `?r`.
Joins use `joinOverlay`, whose collision rule is the opposite one — it retains both
columns. Neither row computation is itself an operation on queries.

`mapValue ?w ?r` is a **type** former only: `select`/`update`/`agg` take a row of
`expr` values, and a join widens its nullable side with `mapValue (AsNullable) ?s`.
There is no query stage that applies a wrapper to a finished row; a query that
needs new types says so through the stage that produces them.

The user-facing spelling of `keyMap` is `prefix` / `suffix` / `rename`, and the
spelling of the *row former* `merge` is `update` — all of them are stages;
`keyMap` and `merge` themselves are not.

`rename` is the one mapper whose result depends on *which* key it sees, which is
what `KeyMap::apply` is handed: `age` becomes `years` and every other name comes
back unchanged. It is expressed as a mapper rather than a row former because a
former that removed one key and added another carrying its type has no spelling in
this type language — there is no "the type of column `k` in row `r`" term.

## Constraints

Rows are kinded separately from ordinary types. `keyMap`, `mapValue`, and
`merge` produce rows; their inputs must therefore be rows (and key/value
mapper arguments must have the matching kind). Reduction uses the same schema
functions as IR validation, so type checking and SQL lowering cannot disagree
about names, order, or value wrappers.

Key and mapper arguments must be literals when the operation needs a concrete
witness. Name rewrites are injective, so a mapped row cannot collide with
itself, and an empty affix renames nothing rather than failing; the name error
to expect from these stages is `omit`'s missing column. Open rows defer the
operation until their tail is known; no guessed columns are introduced.

The user-facing row operations are documented in [`LEARN.md`](LEARN.md) —
`prefix`, `suffix`, `rename` and `update` cover what `keyMap` and `merge` do;
the `mapValue` former appears only inside a stage signature, and `omit` and
`requirePresent` spell the two per-field rows, `removeKey` and `present`. The type
implementation lives in `crates/cagara-hir/src/check/`: `row.rs` owns the row
algebra and its single reducer, `stage.rs` the typed stage nodes, `infer.rs` the
operations, `reduce.rs` the kind rules and the first-order reducers, and `ty.rs`
the representation.
