# The typed core and the normalizer

This document states the language's compile-time semantics: what a program
means before any SQL exists. It is the reference for normalization, the
relational arena's constructors, and the parts of SQL semantics that the
language deliberately adopts.

Code references are to `crates/cagara-hir/src/`. The formal type-system definition is
[`research/EFFECT-SYSTEM.md`](research/EFFECT-SYSTEM.md); the implementation-oriented
specification is [`research/TYPE-SYSTEM-SPEC.md`](research/TYPE-SYSTEM-SPEC.md).

## The typing intuition

An expression is indexed by **phase**, **row**, and **scalar value type**:

```text
Expr phase row value
```

The row is the one environment read by the whole expression. Field access
introduces an open row requirement, while a literal is row-free:

```text
Γ ⊢ .amount : Expr row { amount : A | ρ } A
Γ ⊢ 3        : Expr const {} int
```

Scalar operations combine expressions pointwise over the same row. Their phases
combine only when the phase join is defined; this admits constants with row
expressions and aggregate expressions with aggregate expressions, but rejects
mixing a row-level value into an aggregate. A schematic binary operation is:

```text
(⊗) : Expr p r A → Expr q r B → Expr (p ⊔ q) r C
```

where `p ⊔ q` is a partial join. This is Reader-like because fields read a shared
row environment, but it is not a Reader monad: there is no general bind that
flattens a function returning another `Expr`. Literals are lifted at expression
positions, and `&` is ordinary reverse application (`x & f = f x`), not bind.
These rules let `.amount + .tax` work without writing `r => ...` while keeping
the row dependency explicit in the inferred type.

Keep three mechanisms distinct when reasoning about this implicit lifting:

1. `.amount` introduces an open row requirement; it does not insert a row lambda.
2. A scalar literal can enter an expression position as a row-free `const`
   expression, then be used at a compatible phase.
3. A scalar operation combines its expression operands pointwise, requiring one
   shared row and a defined phase join.

Do not treat a failed function application as a request to lift the function
implicitly. A scalar function, an aggregate, and a query stage have different
semantics even when their surface types look similar. The full rules and their
boundaries are specified in [`research/EFFECT-SYSTEM.md`](research/EFFECT-SYSTEM.md).

The SQL library is deliberately not part of the semantic core. The parser,
lambdas, application, records, row inference, and phase checking define the
language; `prelude/core.cagara` adds only general function combinators. Query
stages, SQL operators, aggregates, windows, null helpers, and domain functions
are ordinary definitions in the rest of `prelude/` — `query.cagara`,
`join.cagara`, `aggregate.cagara`, `scalar.cagara`, `text.cagara`, `math.cagara`,
`cast.cagara` and `date.cagara` — with compiler primitives
only at the SQL boundary. The files are joined in a fixed order
(`cagara_syntax::PRELUDE_SRC`) and checked as one module.

## 1. The pipeline

```text
source
  │  parse + resolve name occurrences
  ▼
resolve
  │  bidirectional type checking, one typed node per expression
  ▼
typed core          check/typed.rs: TypedBody, TypedExpr
  │  one compile-time normalizer
  ▼
normalization       normalize/: β-reduction, aliases, overloads, helpers
  │  query primitives construct relational nodes at saturation
  ▼
typed relational arena   normalize/arena.rs: CompiledQuery
  │  structural erasure
  ▼
Rel                 ir.rs: Rel, a backend-facing tree with no type metadata
  │  schema.schema (defensive), then SQL lowering and dialect rewriting
  ▼
SQL                 cagara-sql
```

The production boundary is `compile.rs::compile_definition`: it shares the
checker gate in `elaborate.rs::prepare_query_definition`, calls
`normalize::route::lower`, validates the erased relation, and records the
relation or its classified fault.

The pipeline golden snapshot pins the production relation, fault class,
diagnostics, and source locations.

## 2. The reduction rules

`normalize/mod.rs` holds the value domain; `normalize/value.rs` the two functions that
reduce it. `Normalizer::value` matches on the *expression*, `Normalizer::apply` on
the *value*. Nothing dispatches on the shape of an enclosing expression to
decide what an operation means.

```text
normalize (Field)        = a checked column
normalize (Lit str/int)  = a Label — the consuming operation says whether it is an
                      affix, a column name, a count, or a constant
normalize (Lit other)    = a checked literal
normalize (Name/Proj)    = a local binding, or the body of the definition it
                      resolved to
normalize (Lambda p… e)  = a closure over the environment
normalize (Case)         = a searched CASE template
normalize (Record/List)  = the arguments' values, with the record's field names
normalize (Sql s)        = a template awaiting its arguments
normalize (App h a…)     = foldl apply (normalize h) (map normalize-argument a…)

apply (Closure, v)          = bind the next parameter; normalize the body when
                              it was the last one
apply (Template, v)         = accumulate; build the checked expression when
                              saturated
apply (Stage s, v)          = accumulate; build the relational node when
                              saturated
apply (Join|Set c, v)       = accumulate; build the node when saturated
apply (Direction, v)        = a sort key
apply (Group, v)            = a grouping key
apply (Membership, v)       = accumulate; build `in` when saturated
apply (Table|Label, v)      = a table leaf, or a symbol argument
apply (Values, v)           = a leaf of literal rows
```

A local binding block `{ name = value; ...; body }` is parsed as nested
`(name => body) value` applications, so it is ordinary closure application: it
beta-reduces here and never reaches SQL. Local bindings are therefore
monomorphic, unlike generalized top-level definitions.

**A literal is a label until an operation says otherwise**
(`normalize/value.rs`, `value_at`). A string in a `symbol` position names an affix or
a removed column, an int in a count position is a count, and either in an
expression position is a constant. The reduction produces one value — `Label` —
and `scalar_of` turns it back into a checked expression where an expression is
wanted. That is why `prefix "u_"` and `limit 2` reduce without a rule of their
own.

**β-reduction with environments** (`normalize/env.rs`). An `Env` is a chain of frames,
innermost last; a closure captures the environment it was created in. Applying a
closure binds one more parameter, and the body is normalized when the last one
arrives. Nothing is ever substituted into syntax, so capture is impossible by
representation.

**Call by name, never memoized.** Each argument is normalized at the use site it
was written at (`Normalizer::argument`), so it keeps that site's typed node — its
type, row, origin and overload choices. Two uses of one definition therefore
produce two stage chains with two sites, which is what the checker recorded for
each.

**Sites.** `Normalizer` keeps a `Site` stack (`normalize/mod.rs`): every node of the
typed core the reduction is currently inside, outermost first, with the module,
definition and `ExprId` it came from. An expression that is another's *argument*
pushes a frame that is not `named`, so a stage record the checker made for a
lambda body is not mistaken for the enclosing application's. `stage_site` reads
the stack to stamp a constructed node with the application it belongs to.

**Aliases.** A name normalizes the body of the definition the checker resolved it
to (`Normalizer::name` → `Normalizer::definition`). An alias *is* its target, so
following it is that call rather than a separate `follow_alias` walk.

**Overload selection** (`Normalizer::name`). The checker records a `Choice` per
use site (`TypedExpr::choices`). A concrete choice names the definition to
normalize. A hole refers to an overload argument in the enclosing definition's
environment: each caller fills those slots, and closures capture them. The
chosen implementation carries its instantiated scalar type arguments, so a
template can still read a decimal scale inside a polymorphic helper. The
normalizer never picks a SQL template by trying candidates in source order.

**Helpers.** A helper is an ordinary definition, so applying one is β-reduction:
its parameters are bound in the environment and its body is normalized under the
caller's context. Nothing copies a sub-graph into a caller: every use normalizes
the helper again, and all uses construct nodes in the same arena.

**Query primitives construct nodes at saturation.** A definition whose body is
`primitive "…"` normalizes to a *function value* — a stage accumulating its
arguments, a join or set accumulating its operands, a template accumulating its
expressions. When the last argument arrives, `apply` calls the arena
constructor, and that is the only place a relational node is made.

**Identity.** `id : ?a -> ?a = x => x` needs no rule of its own. Where it is
applied, β-reduction removes it. Where it is a *value* — the right operand of a
composition — the composition is itself an ordinary lambda: `_>>>_` is
`f => g => x => g (f x)` (`prelude/core.cagara`), so `trim >>> id` reduces to a
closure that applies `id`, and applying it is the same β-reduction. There is no
syntactic identity clause to keep in step with that definition.

## 3. The relational arena

`normalize/arena.rs`. Every query is a graph of `RelNode`s. A node records its kind
(the operation, not the spelling), its site (`NodeRef`: the definition and
expression that applied it, stable across inlining), its origin, its children in
operand order, its **row computed by the constructor**, and exactly one payload
shape for its kind. Erasure (`CompiledQuery::erase`) walks the graph emitting
`Rel`, stamping each node with `Rel::At(origin)`; it re-checks nothing.

The constructors are the single statement of relational validity:

| Constructor | Rule it enforces | Output row |
|---|---|---|
| `Builder::table` | closed columns with concrete SQL value types | the table's columns |
| `Builder::values` | closed columns with concrete SQL value types; every field is a constant with the column's type | the values' columns |
| `Builder::rewrite` (`prefix`, `suffix`, `omit`, `mapValue`) | the affix/column/wrapper applies; `omit` of a missing column is a program error | computed by the operation from the input row |
| `rename "to" "from"` | no rule of its own: it desugars to `project(Update)` then `rewrite(Omit)`, so its SQL needs no new lowering | the two stages' rows |
| `Builder::keep_row` (`where`, `order`, `limit`, `offset`, `distinct`) | predicates are `bool` and row-phase and read only input columns; keys are row-phase and read only input columns; counts are non-negative | the input's row |
| `Builder::project` (`select`, `update`, `agg`) | fields placed by phase (`rules::Place`); `update` merges over the input row (right-wins); `agg` rejects `win`-phase fields | computed from the fields |
| `Builder::join` | side-qualified columns only (`rules::needs_side`), each present on its side; the predicate is row-phase `bool` | left columns, then the right's — a shared name keeps the left and the right becomes `right_<name>` (`rules::join_columns`); nullable sides wrapped in `maybe` |
| `Builder::set` | both inputs expose the same columns, with the same types — matched by name, so the orders may differ, and the right input is projected into the left's order | the left input's row |

There is no query-level `merge` primitive: `merge ?r ?s` computes a row *type* for
`update`. A join or a set operation combines two queries. The checker rejects an
unregistered `primitive "..."` name at its definition, even if it is never used.

Row formers are `core.rs::RowType` (`rename_all`, `omit`,
`map_value_nullable`, `overwrite`, `merge`); phase and side rules come from `rules.rs`, which the
checker's types and the IR validator already share, so a program cannot be
accepted by one and refused by the other. `schema.rs::schema` remains a
defensive validator over `Rel` for relations assembled outside the compiler; it
is not a second source of type information.

## 4. Semantics SQL makes observable

These are part of the language, not of the backend.

**Bag semantics.** Every relation is a bag. Stages map one-to-one over rows at
most (`where` filters, `order` reorders, projections map each row once), so no
stage deduplicates. `distinct` is the only deduplicator, and it deduplicates the
whole row.

Set operations (`ir::SetKind`, `cagara-sql/src/lower.rs::lower_set`):

| `SetKind` | SQL | duplicates |
|---|---|---|
| `Union` | `UNION` | removed |
| `UnionAll` | `UNION ALL` | preserved |
| `Intersect` | `INTERSECT` | removed |
| `Except` | `EXCEPT` | removed |

All four are **one primitive**, `Prim::Set`, and the kind is a **tag** on the
definition that names it — `union = primitive "__set:union"`. The four share one
type rule and one arity; only the SQL word differs, so the word is data checked
against a closed table (`primitive::tags`) rather than a variant. Keeping the tag
on the body form is what lets the checker record the stage from the definition
itself, exactly as it does for a tagless primitive.

`Intersect` and `Except` are the standard, duplicate-removing forms: there is no
`INTERSECT ALL` or `EXCEPT ALL` in the language. Both operands must have the
same *columns* — the same names with the same types, matched by name, so the
orders may differ — and the result keeps the left operand's columns and order
(`Builder::set`; the right input is projected into the left's order). The left
operand is the one written first in the source, which `&` makes the second
parameter: `a & union b` answers in `a`'s order.

**Nullability.** `maybe a` is a value that may be `NULL` (see
[`NULLABILITY.md`](NULLABILITY.md)). Type variables in signatures mean non-null,
so `expr ?g ?r a` does not accept `expr ?g ?r (maybe a)`. Where nullability arises:

- a column declared `maybe`; the nullable side of a left/right/full join, whose
  types the checker writes as `mapValue (AsNullable) s` and the arena as
  `RowType::map_value_nullable`;
- `sum`, `avg`, `min`, `max`, `lag`, `lead`, `firstValue`, `lastValue` and an
  `over` of a `maybe`-returning aggregate return `maybe`, because SQL returns
  `NULL` for an empty or all-null input (or at the window's edge); a window over
  `count` and the rank functions (`rowNumber`, `rank`, `denseRank`, `ntile`)
  return non-null `int`, and `percentRank`/`cumeDist` return `float`.
  `count`/`countOf`/`countDistinct` accepts a nullable column and returns
  non-null `int`.
  `filtered` keeps the result type of the aggregate it modifies.

A filtered aggregate carries its predicate in the IR, and the backend picks the
spelling: `SUM(x) FILTER (WHERE p)` on a target that has the clause, and
`SUM(CASE WHEN p THEN x END)` where it does not. Omitting `ELSE` is what
preserves `FILTER`'s empty-group behaviour (`NULL` for the value aggregates, `0`
for the counts), so both spellings mean the same thing.

**Comparing against the literal `nothing` is emitted as `IS NULL`**, because SQL
has no value equality with NULL: `x = NULL` is NULL for every row, so a
predicate on it would keep nothing — the opposite of what `where (.m != nothing)`
reads as. This is the one rule about the *emitted* SQL, and it lives in the SQL
backend (`cagara-sql/src/stage.rs::rewrite_null_comparison`), where the `=`
spelling is read and three-valued logic is the target's business: the kernel
normalizes `x == nothing` to the `_==_` template with the `nothing` literal as
its argument, exactly as written. The sentinel is the language's **literal**
(`ast::Lit::Null`, then `ir::Lit::Null`), so an alias (`n = nothing`) is the same
value, and the signature's `maybe bool` result stays sound because the rewritten
value is a `bool` that is never NULL. `nothing == nothing` is left as
`NULL = NULL` (unknown), which is honest.

Nullable values are not silently coerced. The prelude provides the operators:
`coalesce d x` (`sql "COALESCE($2, $1)"`) and infix `x ?? d`, `just`,
`nullIf`, `isNull`/`isNotNull`, `isTrue` (treats a nullable `NULL` as false),
`eqMaybe` (two `NULL`s count as equal). A `where` takes a non-null `bool`;
`whereTrue` takes the `maybe bool`, and its `NULL` condition drops the row, which
is SQL's own filter. The choice is explicit because it decides which rows survive. These are
ordinary templates, so their null behaviour is the SQL they name. A plain
comparison requires non-null operands, and the ordinary aggregate signatures do
too; the nullable overloads of `sum`/`avg`/`min`/`max` opt a nullable input
into SQL's null-skipping behaviour under the same name, so the query still states
where a `NULL` is allowed to flow.

**Phases.** `ir::Phase` is `Const | Row | Agg | Win`. `rules::mix` combines two
phases (`Agg` with anything but `Const`/`Agg` is a clash; `Win` combines with
`Row`/`Const` only) and `rules::nested` states the depth-1 rule for aggregate and
window arguments. Placement is `rules::place`: `where` predicates are `Row`;
`select` fields are `Row` or `Win` (a window may be computed in a `select`);
`agg` fields are `Agg` or `Const` — a `Win` field is refused, because the window
belongs in a `select` after the aggregation; `order` keys and window
partition/order keys are row-phase. The checker's types and the arena apply the
same rules, so aggregates cannot nest and windows cannot nest.

**Ordering.** `order [asc .x, desc .y]` takes `sortkey r` values. The direction
is a **label**: `sortKey "asc" e` is the one primitive, and `asc`/`desc` are
one-line equations over it, so an operator spelling or an alias is resolved by
the equation it denotes. `NULL`s sort last in either direction
(`cagara-sql/src/lower.rs::lower_order` sets `nulls_first: Some(false)`; window
order keys spell `ASC NULLS LAST` / `DESC NULLS LAST` in
`cagara-sql/src/stage.rs`). A constant key sorts nothing and is dropped.
`limit`/`offset` do not themselves order: a paged query is deterministic only if
it also says what order it is in, which the checker does not enforce.

**Windows.** A window function is a template (`winspec ?r -> expr ?g ?r a -> expr win ?r ?a`) applied to a
window specification record (`{ partition = [..], order = [..], frame = .. }`) and
then to its expression arguments; the spec is the first argument and is consumed
by the template application in `normalize/scalar.rs`. **A frame is data, not a
constructor**: the prelude's `rows`/`range`/`groups` and the five bounds build
ordinary records (`{ unit, start, end }` with bounds `{ at, offset }`), the
checker types that record at the spec's `frame` field, and `normalize/scalar.rs`
interprets it into `ir::Frame`. The only frame rule the kernel keeps is
well-formedness (`checked::frame`: `start` is not `UNBOUNDED FOLLOWING`, `end` is
not `UNBOUNDED PRECEDING`, and `start` is not after `end`), plus the decoder that
rejects a word that names no unit or bound. `Frame.unit` carries which unit was
chosen, because the emitted clause differs: `ROWS` counts rows, `RANGE` counts
distance in the sort key, and `GROUPS` counts peer groups. Two targets cannot take all
three and the backend refuses rather than emitting SQL they reject — see
[`SQL-DIALECTS.md`](SQL-DIALECTS.md).

## 5. The `sql` escape hatch

A definition whose body is `sql "…"` is the only way to write SQL that the
compiler does not construct. What is checked
(`elaborate.rs::validate_template_definition` → `check_placeholders`, and
`normalize::scalar::resolve_type_holes` at saturation):

- **value placeholders** `$1`…`$n` are 1-based and stand alone (not inside a
  name or a string literal), are neither missing nor past the declared arity;
- **type holes** `$name` name a variable of the declared signature — `$s` is the
  variable written `?s` — and are substituted with the type that variable got at
  the use, spelled as ANSI SQL: `BIGINT`, `DOUBLE PRECISION`, `VARCHAR`,
  `BOOLEAN`, `DATE`, `TIMESTAMP`, `DECIMAL(p, s)`, and, for a `decimal`'s
  parameter, its digits. A row, phase, or mapper variable has no spelling and is
  a program error at the template, as is a type outside that vocabulary
  (`maybe`, `list`). The substitution is a *read* of the checker's recorded
  instantiation (`check::Instance`), not a second inference;
- the declared signature fixes the arity and the result kind
  (`check::core_facts::declared_template_kind`, re-exported as
  `check::declared_template_kind`), which decides whether the template becomes a
  scalar, aggregate, or window expression.

What is **not** checked is the SQL body: no parsing, no type inference, no
dialect check beyond the rewrite the backend performs. A template is trusted
text with typed holes. That is a deliberate trade: the prelude is written this
way so that adding a function needs no Rust, and a template that names a
nonexistent SQL function fails at the database, not in the checker.

### The Rust/prelude boundary

A definition belongs in the prelude exactly when it denotes a term of the core
calculus. It **must** stay in the core when one of the following holds:

- **C1** — it constructs a relational node, or consumes a query as a value
  (`table`, `values`, the stages, the joins, the set operation, `unnest`, `markExists`);
- **C2** — it changes a phase or eliminates a type former (`group`, `grouping`,
  `in`, `lift`);
- **C3** — it is a higher-order form whose argument must reach SQL as SQL
  (`filtered`, `distinctAgg`, `over`, `arrayAggBy`);
- **C4** — it packages a value type existentially (`sortKey`, `sortkey ?r`,
  `nullsFirst`);
- **C5** — it is a target- or type-determined SQL spelling (the `CAGARA_*`
  intrinsics).

Two corollaries the language uses. First, a primitive **variant** that only
selects a SQL word and shares the type rule is data, so it belongs in a label or
a tag — `grouping "rollup"`, `sortKey "asc"`, `primitive "__set:union"`. Second,
*shapes* are data while *operations* are constructors: a window frame is an
ordinary record, not a primitive. The one large piece of Rust that cannot move is
the label algebra — the type-level row functions (`keyMap`, `merge`,
`joinOverlay`, `mapValue`, `removeKey`) that `prefix`, `suffix`, `omit`,
`rename` and `mapValue` are typed with; the library cannot express a type-level
function, so it is a core feature rather than library logic.

## 6. Failure modes

`normalize/mod.rs::Control` is the normalizer's only refusal, and its fault class is
what a caller reports:

- `Control::Unsupported { origin, what }` — no rule for an accepted construct.
  In total production this is a *compiler* fault
  (`Fault::Compiler`, reported as `internal error in …`).
- `Control::Program(Error)` — the rule applied and refused what it was given: a
  table whose columns the checker could not close, `omit` of a missing column,
  a non-boolean predicate, mismatched set-operation rows, a negative `limit`.
  That is a *program* diagnostic, blamed on the expression.

`normalize/budget.rs` bounds two shapes: `MAX_DEPTH = 64` definitions on one
normalization path, and `MAX_WORK = 200_000` visited nodes. Erasing the arena is
charged against the same `MAX_WORK` count: the arena is a graph, while `Rel` is
a tree, so a value shared in the arena is copied once per use and can multiply
past the reduction's own charge. Exceeding either is `Control::Program` (the
limit diagnostic): the program is well-typed, but the compiler will not build a
query from a definition that deep or that large.

A cycle is a different verdict, and a cheaper one: the active-definition path is
checked when a definition is entered, so `a = b b = a` is refused before the
depth bound can be reached, as `Control::Program` — "`a` refers to itself;
recursion is not supported" (`check/infer.rs` catches it at the type level too).
The depth bound's own message is "this definition expands through more than 64
definitions; that is deeper than the compiler can build a query from".

Work is charged for each node the reduction enters, before the operation that
node heads is applied, and each normalization owns its arena, so a refused
normalization discards that arena whole instead of returning a prefix of one.
