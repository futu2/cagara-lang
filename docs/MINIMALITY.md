# The minimal core: what a feature must earn

Cagara is mostly library, and its claim to elegance is a small kernel: a handful
of primitive rules, with everything else — stages, operators, null helpers,
dates, strings — written as equations in `prelude/`. This page is the test a new
feature has to pass, the current budget, and what has been removed under it.

It is a **living document**: when the kernel or the surface changes, this page
changes with it. The dated research that argues the theory is in
[`research/`](research/); this page states the rule the implementation follows.

## The three tests

A language feature is a **rule**, not a name. Before adding one, ask:

1. **Expressive power.** Does it let a program express a relation that no
   existing construct expresses? If not, it is a spelling — and a second spelling
   is a second grammar to parse, format, document and keep in step. It fails.
2. **Unreachability.** Can it be a prelude equation, an alias, or a `sql`
   template? Then it is library, not kernel. [`KERNEL.md`](KERNEL.md) is the
   ledger of what is left, with the reason each row cannot move.
3. **Single rule.** Does it share its arity and type rule with an existing
   primitive? Then the difference is **data**, not a variant: a tag
   (`primitive "__set:union"`) or a label (`sortKey "asc"`) belongs in the one
   rule, not in a second one.

Two corollaries the code already follows:

- **Shapes are data; operations are constructors.** A window frame is an
  ordinary record, not a primitive. A set operation's word is a tag.
- **A stage is a function value.** It takes its subject last, so `q & where p`
  is ordinary application. Nothing needs a special pipeline form.

## The budget

Counted from the source; the guardrails below keep the important ones visible.

| Surface | Count | Where it lives |
|---|---|---|
| kernel primitives | **31** | `crates/cagara-hir/src/primitive.rs` (`PRIMS`) |
| contract primitives (typed by the checker) | **10** | `Prim::contract` |
| row stages (recorded for diagnostics/lowering) | **14** | `Prim::stage` |
| infix operators | **20** | `crates/cagara-syntax/src/ops.rs` (`FIXITY`) |
| signature type constructors | **34** | `crates/cagara-hir/src/check/reduce.rs` (`CONS`) |
| deferred constraints | **12** | `check/ty.rs` (`Cons`) |
| prelude files | **9** | `crates/cagara-syntax/src/lib.rs` (`PRELUDE_SRC`) |

The difference between the two stage counts is the point: every stage is
*recorded*, so diagnostics and lowering can find it, but only the eight stages
whose row rule cannot be written as a signature are *typed* by the checker — the
other six (`unnest`, `rename`, `order`, `limit`, `offset`, `distinct`) get their
rows from their prelude signatures. The two combines (join and set) are typed by
constraints as well, which is why the contract count is ten while the typed
stages are eight. Keeping the two classifications apart is what lets the contract
table stay small.

## Removed under this rule

### The operator aliases (14 operators, 0 rules)

`&?`, `&=`, `&+`, `&*`, `&.`, `&-`, `&|`, `&!`, `&^`, `&~` and the join symbols
`?`, `<?`, `?>`, `<?>` were second spellings of named stages. They added no rule:
each was a prelude wrapper around the named definition, and the join symbols
reached the same term. They did add a grammar: fourteen table rows, a prelude
file, formatter cases, documentation tables and tests whose only job was to keep
the spellings equal to the named stages.

The evidence for removal was measured on the author's 736-file port: eleven uses
of the ten stage aliases, and none of the four join symbols, against 379 named stage
links. A migration is one edit per site (`q &? p` becomes `q & where p`).
The named stage is now the only spelling, and `&` is the only pipeline link.

### The `mapValue` stage (1 primitive, 1 constraint, 1 arena payload)

`mapValue "nullable"` / `"list"` / `"id"` applied a value wrapper to every column
of a finished query. The *type former* `mapValue ?w ?r` is load-bearing — it is
the row in `select`/`update`/`agg`'s signatures and in a join's null-extended
side — but the **stage** was a second thing with the same name:

- it had no uses in the 736-file port;
- `"id"` was the identity, `"nullable"` restated what an outer join already
  produces, and `"list"` wrapped each column in a singleton array, a type-level
  demonstration with no query behind it;
- it cost a primitive, a `Cons` variant, a row stage, an arena payload, the
  `valueLabel` type constructor and a special erasure arm.

`mapValue` now denotes exactly one thing: the type-level row former. The
stage's removal also deleted the `valueLabel` type constructor; the
`valuemapper` binder stays, because it quantifies the mapper variable that
former takes.

## Considered, and kept

- **The four joins, now one tagged primitive.** They already shared one
  constructor (`Builder::join`), one IR node (`Rel::Join` + `JoinKind`), one
  lowering arm and one checker rule that reads a `(bool, bool)` nullability pair
  from the kind, so the four table rows became one `__join` row with the word as
  a tag (`inner`, `left`, `right`, `full`). The type rule still branches on the
  kind; the tag moved the *word*, not the rule.
- **`grouping` (rollup/cube), `arrayAggBy`, `nullsFirst`, `markExists`, `list`.**
  None is used in the port, but each adds a capability the language cannot
  otherwise express: subtotal rows, an ordered array aggregate, NULL placement,
  existence as a column, array columns. Unused is not redundant.
- **`nullsLast`.** It is `id`. It stays as a name because the default it restates
  is otherwise invisible; a name that costs one line and documents a rule is
  cheaper than the rule being rediscovered.
- **`values`.** A query source whose rows are written out. No other construct
  builds a relation from data: `arrayAgg` makes a list from a group, a set
  operation combines two queries, and a table declaration names a physical
  table. The backend's spelling (`SELECT … UNION ALL`) is a lowering detail, not
  a second language feature.
- **`omit`'s `Cons`.** The row equation could be read off the signature, but the
  constraint is what turns a missing column into the stage's own diagnostic at
  the use site. It is a rule, not a spelling.

## What is still not minimal

Both items this page used to list are fixed.

**A row requirement no longer permutes the row type.** `users & where (.age > 1)`
prints the subject's order (`id, name, age, active`), matching the SQL. A column
read is a deferred `Cons::Field` requirement rather than an immediate
`{ field | ?tail }` binding; the subject's closed row decides the order, and the
requirement travels in a helper's scheme (rendered onto the row variable when
`--types` prints it). `a_column_read_keeps_the_subjects_order` pins the cases.

**A contract is one table.** `Prim::contract()` returns a `Contract` value, the
one list that says which primitives the checker types itself, and `prim_type`
matches that value exhaustively. `has_stage_contract` is derived from it, so a
new contract primitive cannot be added to one list and missed in the other.

The two names this page considered removing were evaluated and kept:
`nullsLast` is `id`, and it stays because a name that states an otherwise
invisible default is cheaper than rediscovering the rule; `valuemapper` is not a
spelling at all — it is the kind that lets `mapValue ?w ?r` quantify the wrapper,
and removing it would delete the kind discipline rather than a word.

## Guardrails

- `the_kernel_ledger_lists_every_primitive` (`primitive.rs`) fails when `PRIMS`
  and [`KERNEL.md`](KERNEL.md) disagree, in either direction.
- `every_contract_is_a_stage_or_a_combine` (`primitive.rs`) keeps the two stage
  classifications honest.
- `the_prelude_parses_against_the_fixed_table` (`ops.rs`) and the operator
  table's own tests mean an operator cannot parse without a fixity, and a fixity
  cannot exist without the prelude defining its meaning.
- The manual's code blocks are compiled (`cagara-cli/tests/doc_blocks.rs`), so a
  removed feature cannot survive in an example.
