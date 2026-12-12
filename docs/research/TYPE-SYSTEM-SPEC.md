# The Cagara type system: implementation specification

> This is a **specification**, not a research log. It states Cagara's type system
> in dependency order.
>
> The dated records (`CORE-CALCULUS-V2.md`, `TYPE-SYSTEM-AUDIT.md`) are its
> **evidence**: every rule there has an implementation reference, measured data,
> and the argument for "this rather than that". This document states conclusions
> only.
>
> Each section ends with `↳` pointing at the evidence.

---

## 1. Kinds

```text
K ::= Type | Row | Phase | KeyMap | ValueMap | Nat
```

| Kind | Inhabitants | Role |
|---|---|---|
| `Type` | scalars, `maybe`, `list`, `expr`, `row`, `query`, functions | value types |
| `Row` | `⟨⟩`, `⟨l₁:T₁, …, lₙ:Tₙ \| r⟩`, row variables | sets of columns |
| `Phase` | `const`, `col`, `agg`, `win` | index: at which stage a value is usable |
| `KeyMap` | `id`, `prefix "s"`, `suffix "s"`, `compose f g` | type-level column renaming |
| `ValueMap` | `AsNullable`, `AsList`, `Id`, `expr g r` | pointwise mapping of field types |
| `Nat` | `0`, `1`, `2`, … | `decimal` precision/scale |

**The test**: `expr`'s three arguments require `Phase`, `Row`, `Type`
respectively. `expr int r a` is **not** well formed.

`row : Row → Type` separates a schema from the type of a record with that
schema. A mapped expression row is ordinary composition of these constructors:
`row (mapValue (expr g r) s)`. A consumer can specify a concrete phase:
`expr col r a` can be used where `expr win r a` is expected, pointwise also
in a mapped record. There is no separate phase-bound syntax.

↳ Evidence: `CORE-CALCULUS-V2.md` §1; `Kind::Phase` in `ty.rs`, classification in
`reduce.rs`'s `kind_of`.

---

## 2. Types

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s                  p, s ∈ Nat
       | maybe A
       | list A
       | expr g r A                   g : Phase, r : Row
       | row r                        record value with schema r
       | query r                      r : Row
       | A -> B

r, s ::= ⟨⟩
       | ⟨l₁:T₁, …, lₙ:Tₙ | r⟩        r is Empty or a row variable
       | merge r s                    right-biased union
       | joinOverlay r s              join output: collisions renamed on the right
       | mapValue w r                 w : ValueMap
       | removeKey k r                k : Sym
```

### 2.1 One representation

`expr :: Phase → Row → Type → Type`

**Three slots, none optional**: there is no "omit the phase, use two slots"
second form. One existed once and was measured to be dead code (turning the
two-slot path into `panic!` and running the full suite triggered it zero times), so
it was deleted. `is_row_free` now `debug_assert!`s `ea.len() == 3`.

**`agg` and `win` are not separate types.** An aggregate expression *is*
`expr agg r a`. Two different things must be kept apart:

| Form | Meaning | Is it a type |
|---|---|---|
| `expr(con("agg"), r, a)` | an aggregate expression | ✅ the only representation |
| `con("agg")` = `Con("agg", [])` | **the phase value itself** (first slot) | ❌ an index, not a type |
| `Con("agg", [inner])` | the old form: the whole aggregate expression | ❌ **eliminated** |

The first two are easy to confuse because both are called `agg`. The third is
history, see §2.2.

### 2.2 Two representations once coexisted (eliminated)

`expr(agg, r, a)` and `Con("agg", [inner])` used to coexist: one concept, two paths
producing two types, so every downstream reader needed two branches. Unified on the
former (`prim_type` now builds `expr(con("agg"), r, a)`).

**One trap worth knowing**: the `Con("agg", _)` branch in `scheme_result_expr` is
**not** a leftover. It matches `Con("agg", [])` — **zero arguments**, which is the
phase value itself (the first slot of `expr`), not the old form. Pattern matching
cannot tell the two apart (both are written `Con("agg", _)`), so the branch must
stay and be commented clearly.

↳ Evidence: `CORE-CALCULUS-V2.md` §2, §11.

### 2.3 Row operations: one neutral term

The theory is in `EFFECT-SYSTEM.md` §7 (four functions, neutral terms,
commutativity). This section records the implementation's shape.

**A neutral term has one shape**:

```text
Neutral ::= stuck(op, [operand…])        op ∈ {merge, joinOverlay, mapValue, removeKey}
```

**Not** one `Ty` variant per operation. That distinction has a cost: three variants
once coexisted, each reader needed three branches, and the result was that `zonk`
re-reduced only `merge` while the other two **never reduced** — a deferred wrapper

```cagara-fragment
mv = w => q => q & mapValue w
a = users & mv "nullable"
```

type-checked correctly but **printed** as `query (mapValue "nullable" {…})` instead
of the row it computes. The cause was two hand-written dispatch tables for the same
set of operations. There is now one, `apply_row_op`.

**The constructor is the reduction**: each operation has a smart constructor
(`merge_rows`, `join_overlay`, `map_value`, `remove_key`) that reduces when it can
and returns the neutral term only when it cannot.

**Reduction entry points**:

| Function | Called from | Effect |
|---|---|---|
| `apply_row_op(op, args)` | `whnf`, `zonk` | apply once more; reduce if possible |
| `whnf` | `coerce`, `unify` | weak head normal form before comparing |
| `zonk` | printing, `--types`, stage checks | substitute and reduce before recording |

**Two ways to be irreducible**:

- an operand is still a variable → wait
- an operand will **never** be known (missing column / unknown wrapper) → the
  stage that owns the operation reports it (`step_omit`, `step_map_value`); a
  comparison treats it as "not known" rather than "failed"

↳ Evidence: `CORE-CALCULUS-V2.md` §5; `RowOp`/`apply_row_op` in `ty.rs`,
`whnf`/`zonk` in `unify.rs`, `Row::of_ty` in `row.rs`.

---

## 3. Phase algebra (implementation view)

The full statement is in `EFFECT-SYSTEM.md` §3: `mix` is the partial least upper
bound of a partial order, `const ≤ row ≤ win`, `const ≤ agg`, and `agg` and `win`
are both maximal and incomparable. This section records **how the implementation
carries it**.

### 3.1 One definition, three references

`place`, `mix` and `nested` used to be three separately written tables describing
the same four points. There is now one relation, `Phase::is_below`, and all three
derive from it:

| Rule | Definition | Implementation |
|---|---|---|
| `place(position, p)` | `p ≤ cap(position)` | `rules::place` |
| `mix p q` | `p ⊔ q` | `rules::mix` |
| `nested p` | `p ≤ row` | `rules::nested` |

`cap` is the highest phase a position accepts:

| Position | `cap` |
|---|---|
| `where` | `col` |
| sort key / partition key | `col` |
| join predicate | `col` |
| `select` | `win` |
| `agg` | `agg` |

`where`, sort keys and join predicates have the **same** `cap`, but they are
different positions — the messages differ, because only `where` can point at "use
an `agg` stage" as the fix.

**The message is not derived from the order.** The order decides **whether** it is
an error; the message is decided by what the position means, because each position
has a different fix. "Phase too high" is not a fix.

The two undefined cases get different messages:

| Undefined | Message |
|---|---|
| `row ⊔ agg` | "aggregates cannot mix with ungrouped columns" |
| `agg ⊔ win` | "use `agg` first, then `select` the window" |

**`over` is not an edge of the order.** `over : winspec ?r -> expr agg ?r a ->
expr win ?r a` is a function that turns an `agg` into a `win`; it does not imply
`agg ≤ win` (measured: a `win` still cannot appear where only `agg` is accepted).
See `EFFECT-SYSTEM.md` §9 for what remains open on this point.

↳ Evidence: `CORE-CALCULUS-V2.md` §3; measured over all 16 cells: 0 asymmetric,
0 non-associative. Messages compared verbatim before and after the rewrite: identical.

---

## 4. Expressions

```text
Γ, (r.l : A) ⊢ e : expr ?g g r A
────────────────────────────── (Field)
Γ ⊢ .l : expr ?g g r A


Γ ⊢ e₁ : expr ?g g r A    Γ ⊢ e₂ : expr ?g g r A    A has Num
────────────────────────────────────────────────────── (Arith)
Γ ⊢ e₁ + e₂ : expr ?g g r A


Γ ⊢ p : expr ?g g r bool   Γ ⊢ a : expr ?g g r A   Γ ⊢ b : expr ?g g r A
─────────────────────────────────────────────────────────────── (If)
Γ ⊢ if p then a else b : expr ?g g r A


Γ ⊢ e : expr ?g row r A
───────────────────── (Agg)
Γ ⊢ agg e : expr agg r A
```

### 4.1 Phase polymorphism

A signature writes the phase as `expr`'s **first argument**, so there are exactly
two cases and no inference rule:

| Written | Meaning |
|---|---|
| `expr ?g ?r A` | a **variable**: the use site picks the phase |
| `expr col ?r A` / `agg` / `win` / `const` | that phase, fixed |

There is no third form. The shape-driven rule this section used to describe — a
bare `expr ?r A` recovering `g` from where the `expr` appeared — was deleted with
the change that made the phase explicit (`OVERTURNED.md` §11.10). It existed
only to undo an omission.

**Measured**:

```
expr ?g  ?r int  →  where/select ✅   agg ✅   (the variable takes either)
expr agg ?r int  →  where/select ❌   agg ✅   (agg ≰ col)
```

`?g` is a signature variable (`Ty::Rigid`), so `∀g. expr g r A` is the positioning
of the *definition*; `?g` is what makes a helper work in every stage.

**Known limit**: because `?g` is rigid, a definition whose body fixes the phase
cannot serve a different one at a use. Passing an aggregate-phase result to such a
helper — `inc (coalesce 0 (sum .x))` — is refused at normalization with "aggregates
cannot nest" although nothing is nested. Recorded in
`check::tests::a_scalar_template_over_an_aggregate_is_an_aggregate`.

↳ Evidence: `OVERTURNED.md` §11.10 / §11.11; implementation `infer.rs`.

### 4.2 Index polymorphism: `??r` and `??g`

`??` marks a **per-use index**, and both indices have one. `?` and `??` are two
mechanisms:

| Spelling | Type | Behaviour |
|---|---|---|
| `?r` / `?g` | `Var`/`Rigid` | one index, shared by every mention |
| `??r` / `??g` | `Ty::Poly(id, name, kind)` | never unifies with a concrete index; `freshen_poly` replaces **every** mention (following bindings first) with a fresh variable of `kind` |

`Poly` carries the `Kind` it quantifies — `Kind::Row` for `??r`, `Kind::Phase` for
`??g` — and `kind_of` reads it from the marker.

**Its use** (the only one): let a parameter read a different row at each use —
which joins need.

```cagara-fragment
q = (p : expr ?g ??r string) =>
  (x & where (.pt_dt == p)) & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)
```

| Annotation | Result |
|---|---|
| `??r` | ✅ accepted |
| `?r` | ❌ refused (one row cannot be two rows) |

**What a marker accepts is an index-free argument.** A marker means "a fresh
index at each mention", so a value that carries an index of its own cannot be
passed: a column (or any expression that reads a row) is refused for `??r`, and a
column or aggregate is refused for `??g`. Accepted are:

| Argument | `??r` | `??g` |
|---|---|---|
| a literal, or an expression built only from literals | ✅ (row-free) | ✅ (`const`) |
| the empty row `{}` / the `const` phase | ✅ | ✅ |
| an uncommitted variable (a bare parameter with no use yet) | ✅ — this is how a wrapper *infers* a marker | ✅ |
| another marker's mention (a `??r`/`??g` parameter) | ✅ | ✅ |
| a concrete row, a column read, a column/aggregate expression | ❌ | ❌ |

The inference row is the one that matters in practice: `h = q => two q` has
nothing but the call to say what `q` is, and its inferred type is
`expr col ??r string -> …`. The marker is then a real part of the definition's
type, printed as `??r`, and its uses obey the same rule.

**The `??g` consequence, measured**: because a value's phase is part of its
meaning, `??g` accepts only phase-free arguments (literals / `const` values). A
column or an aggregate is refused — including `s (sum .x)` — so `??g` is not the
"per-call phase" a signature example once suggested. A scalar helper that must
take a column at whatever phase the call site is in writes `?g`; a helper that
wraps a stage writes that stage's phase (`col`, `win`, or `agg`).

**The limit applies to both**: a marker **cannot appear in a result position** — a
result has no mention to freshen. Two markers never unify with each other either,
so a signature cannot relate a parameter's phase to its result's:

```cagara-fragment
toF : expr ??g ?r float -> expr ??h ?r float   -- `??g` and `??h` cannot unify
```

That is what the marker *is*, not a gap in its support.

↳ Evidence: `EFFECT-SYSTEM.md` §7.3; implementation `ty.rs` (`Poly`),
`infer.rs` (`freshen_poly`), `unify.rs` (`poly_into_var`, `marker_needs_index_free`).

---

## 5. Implicit coercions

Let `a` be the actual type and `e` the expected type, both after `resolve`.

> This section is the **implementation view**: it lists `coerce`'s arms, including
> slots and function calls. `EFFECT-SYSTEM.md` §5 is the **theory view**: the same
> arms grouped into A/B/C/D, each a rule and its consequences. Both describe one
> function; read this one to find the code, that one to understand why.

| # | From | To | Precondition | Effect |
|---|---|---|---|---|
| 1 | record | `row (mapValue (expr g r) s)` | — | unify the field input rows with `r`, join their phases for `g`, collect their values in `s` |
| 3 | scalar `s` | `expr g r s` | `s ∈ SCALARS` | `lift(s, ea[2])` |
| 4 | scalar `s` | scalar `e` | `s ∈ SCALARS` | `lift(s, e)` |
| 5 | `list a` | `expr g r (list a)` | `ea.len()==3` | unify the value slot |
| 6 | `expr g r a` | `a` | **`g ≤ row` and `r` unbound** | unify the value slot (drop the wrapper) |
| 7 | `expr row r (maybe bool)` | `expr row r bool` | `r` is a `join` | unify phase and row only; **the value is unchanged** |
| 8 | `expr` | `sortkey` | — | error: a sort key must state its direction |
| 9 | `Row` | `winspec` | — | convert to `winspec` |
| 10 | `list a` | `list b` | `a ⟹ b` | recurse |
| 11 | any | any | — | check the nullability clash first, then `unify` |

`SCALARS = {int, float, string, bool, date, timestamp}`.

### 5.1 Why arm 6 is legitimate, and why it is conservative

Arm 6 drops the `expr` wrapper. It is **not** standard subsumption; it holds
because an expression that reads no row does not depend on any row when evaluated,
so it simply *is* a value.

**The condition has two halves, both required**:

| Half | What it excludes | Without it |
|---|---|---|
| `g ≤ row` | aggregates | `sum .v`'s row is free, so it would be taken for a constant |
| `r` unbound | expressions that really read a row | `.a`'s grade is `col`, so it would be taken for a constant |

`is_row_free` checks both, so an expression that really reads a row is never
mistaken for a constant.

**"`r` unbound" is not "`r` empty"**: an expression whose `r` has been bound to a
concrete row **read** that row, even if the row happens to be empty. Measured:
`(1 : expr {} int)` cannot be used as `int`.

**This once failed on one path**: an ascription's type *is* the annotation, so
`(x : int)` used to turn a row-reading expression into a bare value while the SQL
still read the column. Fixed (see `OVERTURNED.md` §11.2).

↳ Evidence: `CORE-CALCULUS-V2.md` §15.3; implementation `is_row_free`.

### 5.2 Arm 7 is the bridge to SQL's three-valued logic

SQL already says `NULL = anything` is never true, so loosening `maybe bool → bool`
is semantically **correct**. Without it, a three-table left join whose second key
had gone nullable could not be written at all.

The alternative, `?? 0`, emits `COALESCE(key, 0)` — matching a NULL-extended row
to a **real row whose key is 0**. **Arm 7 is more correct than the suggestion it
replaced.**

↳ Evidence: `CORE-CALCULUS-V2.md` §15.4.

---

## 6. Literal widening

```text
──────────────────────── (Lit)
Γ ⊢ n : int          (n is an integer literal)

Γ ⊢ n : int   ⟹   Γ ⊢ n : float
Γ ⊢ n : int   ⟹   Γ ⊢ n : decimal p s
Γ ⊢ s : string ⟹  Γ ⊢ s : date
Γ ⊢ s : string ⟹  Γ ⊢ s : timestamp
```

**No rule for `bool`**: `true` cannot be an `int`.
**No rule from `float` to `decimal`**: that needs an explicit `toDecimal`.

`lift` applies to **literals only** (all three call sites pass the result of
`lit_name`); it is **not** a general type conversion.

| Conversion | Implicit | Explicit | Why |
|---|---|---|---|
| `int → float` | ✅ | ✅ | exact |
| `int → decimal` | ✅ | ✅ | exact |
| `float → decimal` | ❌ | `toDecimal p s x` | may lose precision |
| `string → date` | ✅ | ✅ | date-shaped |

An `int`/`string` going to an unknown type attaches `Cons::Lit`, defaulted during
solving.

↳ Evidence: `CORE-CALCULUS-V2.md` §4.3, §15.7–15.8; implementation `infer.rs`,
`reduce.rs`.

---

## 7. Queries

```text
Γ ⊢ q : query r      Γ ⊢ e : row (mapValue (expr g r) s)     g ≤ win     s ≠ {}
──────────────────────────────────────── (Select)
Γ ⊢ q & select e : query s

Γ ⊢ q : query r      Γ ⊢ p : expr ?g row r bool
────────────────────────────────────────── (Where)
Γ ⊢ q & where p : query r

Γ ⊢ q : query r      Γ ⊢ f : row (mapValue (expr g r) s)     g ≤ win     s ≠ {}
────────────────────────────────────────────── (Update)
Γ ⊢ q & update f : query (merge r s)
```

**`update` uses `merge` (right wins); a join uses `joinOverlay` (collisions
renamed).** The reason is in §2.3.

There is **no query-level `merge` primitive**: `merge ?r ?s` computes a row *type*
for `update`, and two queries are combined by a join or a set operation. An
unregistered `primitive "..."` name is rejected at its definition, even if never
used.

---

## 8. Constraint system

### 8.1 The form

```text
C ::= Overload(name, cands, target)   |  Filter(pred, row)
    | ExprRow(fields, grade, in, out) |  NonEmpty(out)
    | JoinOn(l, r, pred)              |  Set(kind, l, r)
    | Lit(literal, target)            |  Ascribe(expr, type)
    | Within(fields, row)             |  Omit(row, key)
    | MapValue(mapper, row, out)      |  JoinOut(side)
```

`NonEmpty` belongs to a stage, not to `mapValue`: mapping over `{}` produces `{}`.

### 8.2 Generation and solving

**Constraints are generated once, during inference**, by `overload_type`,
`prim_type`, `ascribe`/`within` and so on.

**Solving is elimination**:

```text
solve: loop
  for each pending constraint c:
    step(c) = Solved → discard
    step(c) = Wait   → keep
    step(c) = Fail   → return the error
  if no constraint was Solved this pass → return (fixed point)
```

### 8.3 Termination

**Proposition 8.1**: `solve()` terminates.

**Proof**: the measure is `|pending|`.

1. All 12 `step_*` functions **generate no constraints** (enumerated over every
   body: `pending.push` occurs 0 times, `self.solve()` occurs 0 times).
2. Each pass either settles at least one (so `|pending|` strictly decreases) or
   keeps them all, in which case it returns.
3. `|pending|` is a non-negative integer, so there are at most `k₀ + 1`
   iterations. ∎

**This property comes from the architecture**: constraints are all generated
during inference and the solver only eliminates. It is a *constraint solver*, not
*constraint propagation*.

**Measured**: instrumentation counted zero pushes during solving over the ported
code.

**Boundaries** (a paper must distinguish these):

| Mechanism | Property |
|---|---|
| `solve()` | **converges** (proven) |
| `check_def` recursion | bounded refusal (`active` stack; cycles are refused) |
| `unify` depth | bounded refusal (`MAX_UNIFY_DEPTH = 512`) |
| `normalize` budget | bounded refusal (`MAX_DEPTH`/`MAX_WORK`) |

↳ Evidence: `CORE-CALCULUS-V2.md` §12, §16.

---

## 9. Overload selection

Three layers:

1. **`fitting`**: try unification and keep what fits. **Exact**, no heuristics.
2. **`prefer`**: when more than one fits, score with `match_score` and take the
   highest.
3. **A deferral condition**: a unique highest score is **not enough** —
   `ranked_on_resolved_arguments` must also be true (the argument types being
   compared are resolved). Otherwise the whole decision is deferred to
   arbitration.

**Equal scores mean ambiguity**; a declaration order is never silently preferred.

### 9.1 Transitivity

**Proposition 9.1**: for fixed arguments, `match_score` yields a scalar, so its
ordering is transitive.

Summing over several arguments is still a scalar; `(expr, Con)` and `(Con, expr)`
each score 2 against `(expr, expr)`, which is judged ambiguous rather than
silently chosen.

**So the scoring does not need to be replaced with a partial order.** What is
needed is to make the "resolved" test precise (today `any_resolved_argument`
checks whether the value type is a `Var`, which is an approximation).

↳ Evidence: `CORE-CALCULUS-V2.md` §14.

---

## 10. Recursion and order

```text
defined above and already checked  → use its memoized scheme
defined below (forward reference)  → check inline
currently being checked            → error: "refers to itself; recursion is not supported"
```

**No `fix`, no `letrec`**: recursion is refused explicitly, which keeps type
checking within HM's decidability.

↳ Evidence: `TYPE-SYSTEM-AUDIT.md` §11; implementation `infer.rs`, `active` stack.

---

## 11. Open questions

Listed honestly:

1. **Decidability**: is the whole check (not just solving) polynomial time? Only
   "solving converges" and "recursion is refused" are known; no complexity class.
2. ~~**Principal types**: do deferred constraints break uniqueness of the most
   general type?~~ — **measured: no**, see §11.1. Constraints are quantified with
   the scheme and re-solved at each use. The only thing still unproven is
   "globally unique principal type", for which no counterexample was found.
3. **Completeness**: is there a constraint set that has a solution but cannot be
   solved? Unproven.
4. **Conservativity of arm 6**: `is_row_free` is a sufficient condition, but
   necessity was never proved.
5. **The meaning of `float → decimal`**: it is required to be explicit, but "loss
   of precision" has not been given a formal criterion.

### 11.1 Principal types: deferred constraints do not break them

A definition is generalised into a scheme with qualifiers:

```text
generalize(τ, C) = ∀a. C a => τ
```

`Scheme` carries both `ty` and `cons` (`generalize`), and `instantiate` replaces
both together. So a deferred constraint is not "dropped" — it is **quantified with
the type** and re-solved at each use. This is the standard shape of a qualified
type.

**The most persuasive evidence** is a helper whose constraint cannot possibly be
solved at its own definition:

```text
a = x => x & omit "id"
a : query ?a -> query (removeKey "id" ?a)
```

`?a` is unknown, so the constraint stays *as a constraint*, quantified along with
`?a`.

**Literals behave the same way**: `k = 1` prints as `int`, but `Cons::Lit` travels
in the scheme and the use site decides again — the same `k` can serve `int`,
`float` and `decimal`. `default_lits` decides only "what is shown with no context",
not what types the definition can be used at.

**Differential measurement**: 80 random permutations of definition and use order
(including join, mapValue, omit, capture) plus 48 with unrelated definitions
interleaved produced **zero differences** in `--types` output; negative cases
confirm that a scheme's constraints are enforced at the use site.

**Unproven**: globally unique principal types. No counterexample, but Wright's
proof was not carried out.

---

## 12. Index of proofs and measurements

| Claim | Kind | Where |
|---|---|---|
| `≤` on phases is a partial order; `mix` is its partial least upper bound | proposition + measured (16 cells) | §3 |
| the phase order has no unique maximum (`agg`, `win` both maximal) | proposition | §3 |
| `place`/`mix`/`nested` are three readings of one order | definition + measured (20+16 cells) | §3.1 |
| row operations are four functions and one neutral term | definition | §2.3 |
| `merge` ≠ `joinOverlay` (overwrite vs rename) | definition + measured | §2.3, §7 |
| phase polymorphism = `∀g` | observation + measured | §4.1 |
| deferred constraints are quantified with the scheme and re-solved at each use | measured (128 permutations, 0 differences) | §11.1 |
| a literal definition stays widenable at its uses | measured | §11.1 |
| globally unique principal types | **unproven**, no counterexample | §11.1 |
| `??r` = a hand-written ∀-elimination | definition + measured | §4.2 |
| 11 coercion arms | definition | §5 |
| the solver terminates | **proof** | §8.3 |
| overload scoring is transitive | **proof** | §9.1 |
| solving is linear in practice | measured | `CORE-CALCULUS-V2.md` §12.5 |

**Nothing here is "probably"**: every line is marked as proven, measured, or
observed.

> The `↳` references resolve into `CORE-CALCULUS-V2.md`'s sections — that document
> is where the arguments and measurements live. This document's own sections are
> §1–§13.

---

## 13. Divergences from `EFFECT-SYSTEM.md`

`EFFECT-SYSTEM.md` is the **definition**; this document is the **implementation**.
Only places where the implementation has not caught up are listed, together with
why none of them should be resolved by changing the definition.

| # | Definition (`EFFECT-SYSTEM.md`) | Implementation | Verdict |
|---|---|---|---|
| 1 | §4 `Expr` is **applicative**, not a monad (`join` has no inhabitant) | behaviour agrees; rejecting `agg` inside `col` follows from `mix` being undefined | ✅ agrees (this row once said "graded monad", **corrected**) |
| 2 | §5 the coercions split into A/B/C/D | **split into four functions**: `coerce_record_slot` / `coerce_value` / `coerce_sql_bridge` / `coerce_stage_entry` | ✅ done |
| 3 | §5.5 in class D only `sortkey`/`winspec`/the fallback are not type rules | present as `coerce` arms, labelled D | not type rules, but removing them costs more than it gains |
| 3b | §5.5.1 field expressions and output values are distinct | `row (mapValue (expr g input) values)` introduces a pointwise obligation at the record | ✅ agrees |
| 4 | §5.4 the SQL bridge is a **theorem** (derived from SQL semantics) | the comments say the same | ✅ agrees |
| 5 | §5.2 `Expr` is a functor over the value index and preserves the grade | spread across arms 3/5/10 | equivalent, but the sameness is not visible |
| 6 | §7.3 `??r` is **rank-2 row polymorphism at the parameter** | agrees with the definition | ✅ agrees (this row once said "implementation gap", **corrected**, see below) |
| 7 | §7.3 `??` is meaningful only in row positions | was accepted in value positions; now fixed | ✅ agrees |
| 8 | §11.4 `(k a) & (k a)` is a **genuine** infinite type | class correct; message made actionable | ✅ agrees |
| 9 | §5.3 (Drop) needs the "reads no row" condition on **every erasure path** | the ascription path skipped it, so a row-reading expression could be taken for a bare value (the SQL still read the column) | ✅ fixed |

**How row 1 relates to §11.1**: §11.1 measured that "deferred constraints do not
break principal types", a conclusion about the *constraint layer*; row 1 is an
observation about the *effect structure*. They do not conflict.

**Row 6 was wrong and the correction is kept**: I once wrote "`??r` is
theoretically redundant; standard row polymorphism should replace it, the
implementation just has not caught up". **That was wrong.**

The mistake was treating **HM's lambda-parameter monomorphism** as an
implementation defect. HM generalises at `let`, not at `λ`: a parameter's `?r` is
bound at its first use inside the body, so a second use must be the same row. To
let one parameter be used at two different rows, its type must be **rank-2**
quantified:

```text
two = (p : expr ?g ?r date) => (x & where (.d == p)) & leftJoin (y & where (.d == p)) …
-- error: no column `id`                                  ← standard HM, correct
two = (p : expr ?g ??r date) => …                            ← accepted
```

`??r` is the hand-written form of that rank-2 quantification (`Ty::Poly` never
unifies with a concrete index; each mention gets a fresh variable, and a
parameter position may carry the same binder in a signature and in its body —
§4.2). It implements a **defining property**, not a patch. The ported code needing
it is right.

The precise limit: `??r` makes the **row** index rank-2, not the value type —
`(p : expr ?g ??r date)` cannot be used as `date` in one place and `string` in
another. So it is "rank-2 in the row index", not full rank-2.
