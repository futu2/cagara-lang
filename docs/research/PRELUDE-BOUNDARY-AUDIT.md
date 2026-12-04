# The Rust/prelude boundary, second audit

> Dated record, 2026-12-04, measured on `608aa1e` ("Make the prelude carry its
> logic"). It asks the question the previous round asked, of what is left: what is
> in Rust because the language cannot say it, and what is in Rust because writing
> it there was easier? The first audit moved `semiJoin`/`antiJoin`, `nullsLast`,
> the join rows, 23 dead type rules, and about forty template bodies into the
> prelude or out of the compiler. This one records what remains, what can still
> move, and what cannot.

## 1. Measurement

Current tree (`prelude/*.cagara`, top-level definition sites):

| | count |
|---|---|
| definition sites | 329 |
| distinct names | 237 |
| whole-body `sql "…"` templates | 192 |
| equations (`= expr`, lambdas, records) | 84 |
| `primitive "…"` definitions | 53 |
| distinct primitives | 44 |
| primitives with a stage contract | 10 |
| `CAGARA_*` intrinsics in Rust | 45 |

The shape is the point: the SQL vocabulary is already a library. Every definition
is either a term of the core language or a typed SQL spelling; there is no third
kind. The remaining Rust is the 44 primitives, the type-level row algebra the
prelude's signatures use, and the dialect intrinsics.

## 2. The criterion

A definition belongs in the prelude iff it denotes a term of the core calculus.
It **must** stay in the core iff one of these holds:

| | reason | examples |
|---|---|---|
| **C1** | it constructs a relational node, or consumes a query as a value | `table`, `where`, `select`, joins, sets, `unnest` |
| **C2** | it changes a phase or eliminates a type former | `group`, `rollup`, `cube`, `in`, `lift` |
| **C3** | it is a higher-order form whose argument must reach SQL as SQL | `filtered`, `distinctAgg`, `over`, `arrayAggBy`, `lift` |
| **C4** | it packages a value type existentially | `sortkey` |
| **C5** | it is a target- or type-determined SQL spelling | the `CAGARA_*` intrinsics |

Anything outside C1–C5 is a prelude equation waiting to be written. The rest of
this note applies the criterion to every one of the 44.

## 3. The 44, classified

Notation: **core** = no term of the core denotes it; **move** = a prelude equation
(or ordinary data) denotes it today; **move?** = expressible but at a stated cost.

### 3.1 Relational constructors (C1): 24

`table`, `where`, `select`, `update`, `agg`, `order`, `limit`, `offset`,
`distinct`, `unnest`, `omit`, `rename`, `prefix`, `suffix`, `mapValue`,
`innerJoin`, `leftJoin`, `rightJoin`, `fullJoin`, `markExists`, `union`,
`unionAll`, `intersect`, `except`.

These build `Rel` nodes. A query is a value only in the core, because only the
core owns the relational arena (`normalize/arena.rs`); a prelude definition cannot
construct `Rel::Select` without a term that means it.

Three notes:

* The four joins are not four operations at the type level. They are one rule
  parameterised by which sides become nullable, and the parameter is part of the
  primitive's *identity* rather than an argument — `nullable` in
  `check::infer::prim_type` reads the variant. A single `join "left"` would need
  the kind at type level, so dependent types or four names. Four names is cheaper.
* The four set operations have the *same* type rule (equal columns, left operand's
  order), so they could be one primitive with a kind argument. They are kept as
  four because their bag semantics differ — `UNION` removes duplicates and
  `UNION ALL` does not — and the emitted SQL must not conflate them. The tag would
  be data, not a type, so no rule gets shorter; only the name table does.
* `omit`, `rename`, `prefix`, `suffix`, `mapValue` are row algebra, not SQL
  spellings: they compute a row type from a row type. That computation lives in
  the checker's type-level row functions (`check/reduce.rs`), which is why they
  cannot be prelude definitions — see §6.5.

### 3.2 Expression formers and eliminators (C2, C3, C4): 12

| primitive | class | why a term cannot denote it |
|---|---|---|
| `in` | C2 | consumes a `list` **value** and splices its elements into a SQL `IN` list. A prelude fold would need list elimination at the term level; the language has no variadic splice. |
| `lift` | C2/C3 | the only safe `maybe` eliminator: it applies a compile-time function to the *inner* expression and re-wraps. It is `fmap` for `maybe` at the SQL boundary. A surface `fromMaybe` would make nullability unprovable. |
| `group` | C2 | `expr col → expr agg`; a phase coercion, not a function. |
| `rollup`, `cube` | C2 | phase coercion plus a nullability change (`maybe a`); the result type is the operation. |
| `filtered` | C3 | takes an **aggregate term** and wraps its input in `CASE`. The prelude cannot see the SQL of its argument. |
| `distinctAgg` | C3 | same; rewrites the aggregate call to `DISTINCT`. |
| `over` | C3/C1 | consumes a window spec (data) and an aggregate term, and moves it to the `win` phase. |
| `arrayAggBy` | C3 | carries an ordered key list *inside* the aggregate call; keys and value are separate arguments with different types. |
| `asc`, `desc` | C4 | inject a column expression into `sortkey ?r`. The type is existential over the key's value type, which is what lets one list hold `.x : int` and `.name : string`. |
| `nullsFirst` | C4 | consumes the existential package and flips one bit. |
| `sortkey`'s `?r` | C4 | the existential itself. |

### 3.3 Window frame data (move): 8

`rows`, `range`, `groups`, `unboundedPreceding`, `unboundedFollowing`,
`currentRow`, `preceding`, `following`.

These are the only primitives that are **data**, not operations: they build a
`Frame`/`Bound` value that `over` validates and the backend reads. There is no
reason for the core to own the constructors. This is §4.

## 4. Frames are data — the one real move

### 4.1 What they cost today

Eight primitives, two opaque base types (`frame`, `bound`), one normalizer module,
and three `Value` variants exist only to build frame data:

| location | what |
|---|---|
| `cagara-hir/src/primitive.rs:64–73,123–130,161–172` | the eight variants, names, arities |
| `cagara-hir/src/normalize/frame.rs` (129 lines) | `Frame`/`Bound` constructors and the `Fold` accumulator |
| `cagara-hir/src/normalize/mod.rs:247–256` | `Value::Frame`, `Value::Bound`, `Value::Fold` |
| `cagara-hir/src/check/reduce.rs:327–328` | `frame`, `bound` type constructors |
| `prelude/aggregate.cagara` | eight `primitive` definitions |

`frame` and `bound` are also the only compile-time-only base *types* in the
language that denote data. `sortkey` is compile-time-only too, but it packages an
expression (C4). A frame has no expression inside it: its parts are a unit name
and integer offsets. That is a record.

### 4.2 Proposed representation

```cagara
-- A bound is which edge it is and, for the two offset forms, how far.
unboundedPreceding : { at = string, offset = int } =
  { at = "unboundedPreceding", offset = 0 }

currentRow : { at = string, offset = int } = { at = "currentRow", offset = 0 }

preceding : int -> { at = string, offset = int } = n => { at = "preceding", offset = n }

following : int -> { at = string, offset = int } = n => { at = "following", offset = n }

rows : { at = string, offset = int }
    -> { at = string, offset = int }
    -> { unit = string, start = { at = string, offset = int },
         end   = { at = string, offset = int } } = start => end =>
  { unit = "rows", start = start, end = end }
```

`range` and `groups` are the same equation with a different `unit` word.
`unboundedFollowing` is `{ at = "unboundedFollowing", offset = 0 }`.

The signature is verbose because the language has no type abbreviations. That is
the honest price; the alternative is keeping two opaque types so that eight
signatures are short. Verbosity in a library is cheaper than a constructor in the
kernel.

### 4.3 What the core keeps

The core keeps exactly the **validation** and the **interpretation**:

```text
Frame  ::= ROWS | RANGE | GROUPS  ×  Bound × Bound
Bound  ::= unboundedPreceding | unboundedFollowing | currentRow
         | preceding n | following n
wf     : Frame → Prop          -- start ≠ unboundedFollowing,
                               -- end ≠ unboundedPreceding
```

`wf` is `checked::frame`; it runs when `over` reads the record. A malformed frame
is a `Control::Program` error at the window spec, not a compiler fault. The IR
`Frame`/`Bound` types remain — the backend needs them — but they are now an
*interpretation* of a prelude value, not a surface constructor.

### 4.4 Theorem worth stating

> **Frames are data.** There is no frame former in the core. A window frame is a
> closed value of an ordinary record type; `over` accepts it iff `wf` holds; every
> frame operation (`rows`, `range`, `groups`, the five bounds) is a prelude
> equation. The only frame rule in the core is the interpretation at the window
> boundary.

This is the shape a minimal core should have: constructors for *semantic* things
(phases, relations, existentials) and data for *shapes*.

### 4.5 Consequences

* Primitive count: 44 → 36 (−18%).
* Type constructors: `frame` and `bound` leave `CONS`.
* `normalize/frame.rs` and the `Fold` accumulator are deleted.
* Frame offsets become value-typed `int`s instead of `expr ?g ?r int`, so
  "a frame offset takes an int literal" (`normalize/frame.rs:110`) becomes a type
  error rather than a normalizer refusal — an earlier and better diagnostic.
* SQL is unchanged if the interpreter builds the same `Frame` value.
* The checker gains one function that types the frame record in `winspec`, and the
  normalizer gains one that reads it. Both are the boundary rules, not
  constructors.

### 4.6 Test surface

* `check/tests.rs`: a frame with a non-literal offset, a frame with a wrong field,
  `rows 1 2` (an `int` where a bound is expected), an impossible frame.
* `cagara-sql/src/tests.rs`: all three units and the five bounds still lower to
  the same SQL (`3300`-range tests, `running_total_frame`).
* `cagara-cli/tests/docs_are_true.rs:300` lists `frame`/`bound` among type names;
  that list shrinks.
* `docs/LEARN.md` §“Frames” is unchanged in *surface* syntax — the names and
  argument order stay exactly as written today.

## 5. What is not movable

### 5.1 `lift`

The implementation (`normalize/value.rs::saturated_lift`) re-types the inner
expression from `maybe a` to `a`, applies the function, and wraps the result with
`CASE WHEN x IS NULL THEN NULL ELSE f(x) END`. This is the only place a `maybe`
is eliminated, and it is sound because the result is immediately re-wrapped.

A prelude definition would need a `fromMaybe : maybe a -> a`. Adding one would let
any expression claim non-nullability, which is the one property the type system
exists to keep. `lift` is not a function over values; it is a functor map at the
SQL boundary. Core.

### 5.2 `in`

`in [1, 2, 3] .x` consumes a **list value** and turns its elements into the
syntactic argument list of `IN`. The prelude can build a list, but it cannot
splice one into an operator's arity. This is list elimination at the SQL
boundary, and the same limitation that keeps `listMap`/`listFilter` out of the
language (`docs/PLAN.md`). Core.

### 5.3 `filtered`, `distinctAgg`, `over`, `arrayAggBy`

Each takes an **aggregate term** and changes how that term is emitted:
`SUM(x)` becomes `SUM(CASE WHEN p THEN x END)`, `SUM(DISTINCT x)`, a window call,
or `ARRAY_AGG(x ORDER BY …)`. The prelude has no operation that receives another
definition's SQL template and rewrites it — a template's body is opaque text to
the checker (`CORE.md` §5), and a Cagara function receives its argument as a
value, not as SQL. These are the aggregate-layer binders; the core must own them.

### 5.4 `group`, `rollup`, `cube`

A phase coercion and, for the latter two, a nullability rule (`maybe a` because a
subtotal row has no key). A prelude function cannot change a phase or a type
constructor; that is what the checker is for. Core.

### 5.5 The `KeyMap`/`ValueMap` type-level algebra

`prefix`, `suffix`, `omit`, `rename` and `mapValue` are assigned types by row
functions written in Rust: `keyMap (prependSym ?k) ?r`, `removeKey ?k ?r`,
`mapValue ?w ?r`, with `KeyMap`/`ValueMap` kinds and a reducer
(`check/reduce.rs`, `Ty::MapKey`, `Ty::KeyAffix`, `Ty::Stuck`). This is the largest
piece of Rust that exists to serve *prelude signatures*, and it is worth being
explicit about it in the paper.

It cannot move to the prelude, because the prelude has no type-level functions and
the language deliberately has no user type declarations. The alternatives are
worse:

* make the output row opaque (`query ?r'`) and check it with a constraint: later
  `.column` accesses lose their type until the constraint solves, so errors move
  away from the stage that caused them;
* add type-level functions to the surface language: a much larger core, for four
  library definitions.

The honest claim is: **the label algebra is the price of precise column typing
through renaming stages.** It is a core feature because the library's signatures
use it, and the library cannot express it.

### 5.6 The intrinsics

Forty-five `CAGARA_*` names in `cagara-sql/src/intrinsics.rs`. They are not
language logic; they are the FFI to the target. The test for "could this be a
prelude equation" is semantic: does replacing the intrinsic with a definition
change a result, a type, or the set of targets that accept the query?

* `CAGARA_LOG2`/`LOG10`/`LOGBASE` *could* be `ln x / ln b`. That would change
  precision (and, for `logBase`, the argument order work done upstream). The
  current intrinsic is the operation SQL names; the equation is a different
  function that happens to agree on some inputs.
* `CAGARA_ADD_DATE_YEAR` could be `addMonths (n * 12)`. Measured equal on the
  engines used here, but it changes emitted SQL and needs a per-target run before
  it can be claimed; it is a candidate, not a result.
* `CAGARA_TRUNC_INT`, `CAGARA_ROUND`, `CAGARA_LOGBASE` are type-driven rather
  than dialect-driven (PostgreSQL's `numeric`-only signatures). A prelude equation
  would have to reproduce a type-level choice; the intrinsic is the shorter
  spelling of that choice.
* The rest are spelling differences (`LENGTH`/`CHAR_LENGTH`, `INSTR`/`POSITION`,
  `LEFT` with negative lengths, `TRY_CAST` vs `CAST`, array functions). Not logic.

## 6. Secondary candidates (measured, not recommended yet)

* **`whereTrue`.** It is `__where` with a `maybe bool` signature; the emitted SQL
  is the predicate itself. A prelude definition would be `p => where (isTrue p)`,
  which is extensionally the same filter but emits `COALESCE(p, false)`. It would
  trade a duplicated primitive *use* for worse SQL, so it stays.
* **Set operations 4 → 1.** Same type rule, different bag semantics. A tag
  argument would move the distinction into data; the SQL still needs the four
  spellings. No rule gets shorter.
* **Sort keys 3 → 2.** `asc`/`desc` could be one `sortKey (asc : bool)`, with
  `nullsFirst` still a modifier. It saves one name and makes direction data. The
  existential `sortkey ?r` remains either way, so this is cosmetic.
* **`addYears` = `addMonths (n * 12)`.** The same derivation as `addWeeks` and
  `addQuarters`, which are already prelude equations. Worth a dialect run; until
  then it is a candidate, not a finding.
* **`quarter` = `(monthOfYear d + 2) / 3`.** Exact arithmetic, but `EXTRACT` is the
  SQL name for the field; this is the "spelling vs composition" line, and the
  prelude's rule is to keep the spelling.

## 7. The paper framing

The boundary is not "what is convenient to write in Rust". It is:

1. **Terms denote operations; data denotes shapes.** Frames are data and belong to
   the library. Relations, phase changes, and existential packages are operations
   and belong to the kernel.
2. **A template is a spelling, not a definition.** The prelude uses `sql` only
   where SQL has a name for the operation; anything whose meaning is a composition
   is an equation (the first audit's rule, `CHANGELOG.md`).
3. **An intrinsic is an FFI declaration.** It may be moved only when the equation
   denotes the same function on every target, not merely on the measured ones.

The minimal core that results is small enough to write down:

```text
terms     variables, lambdas, application, let, records, lists, case, literals,
          sql templates
types     base scalars, decimal p s, maybe, list, rows, expr phase row a,
          query row, sortkey row, winspec row
kinds     Type, Row, Phase, KeyMap, ValueMap, Nat
relations table, filter, project (select/update/agg), join (4), set (4),
          order, limit/offset, distinct, unnest, markExists
phases    const ≤ col ≤ win, const ≤ agg, partial join
```

`frame` and `bound` leave this list. That is the concrete result this audit can
offer: one opaque family fewer, eight primitives fewer, and a theorem that says
why.
