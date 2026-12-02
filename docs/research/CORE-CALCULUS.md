# SQL-λ: The Core Calculus of Cagara (Draft v0.1)

> This is the first step of the "big picture" research: **the core calculus only** — no
> implementation and no formal proofs.
> The goal is to pin down the layering of semantics, the structure of types, the
> representation, the stage boundary and equivalence, all in one pass.
>
> Scope: the static fragment `SPJ + UNION ALL/UNION/DISTINCT + GROUP BY/aggregates/HAVING +
> ORDER BY/LIMIT/OFFSET`, plus the row types, phases, Maybe, parameters and dialect
> constraints that serve it.
> Windows, outer joins and recursion are listed as **extensions** and are not folded into the
> core.

---

## 0. Design principles

1. **SQL is an interpreter, not a syntax template.** The core term has its own semantics; SQL
   is one of its backends.
2. **The four layers cannot be merged**: relation (bag/semiring), fold (monoid), presentation
   (order/comonad), value (option). Crossing a layer must change the type.
3. **Static shape**: the structure of a query must not depend on row data; `do`/the initial
   algebra records the structure, and normalisation is responsible for producing one SQL
   statement or rejecting the query.
4. **Types are the boundary**: rows, phases, parameters, dialects, precision, non-null and
   non-zero all enter the types; there is no run-time "missing column / nesting / lost
   parameter / unverified dialect".
5. **No sugar**: the core has only `pure`/`>>=`/`>>>`/`map`/`filter`/`unionAll`/`distinct`/
   `groupBy`/`fold1`/`orderBy`/`page`/`field`/records/`if`/`let`;
   there is no `summarize`/`window`/`select`/`update` and no symbolic shorthand.
6. **total**: no `undefined`/exceptions/silent overflow; partial functions return
   `Maybe`/`NonEmpty`.

---

## 1. Kinds

```text
K ::= Type | Row | Phase | Card | Dialect | Weight
```

- `Phase`: `Row | Agg | Win`;
- `Card`: `One | Many` (an optional extension; the core of this document uses `Rel` first and
  treats cardinality as an extension);
- `Weight`: `Bag | Bool | Prov` (optional; the core uses bags first);
- `Dialect`: the target dialect (a backend constraint, not part of the core semantics).

---

## 2. Types

```text
A, B ::= Int | Bool | String | Date | Timestamp
       | Decimal (p :: Nat) (s :: Nat)
       | Maybe A
       | A × B
       | { l : A, ... }              -- record
       | Expr (g :: Phase) r A
       | Query r s
       | Group r
       | Ordered r
       | Param A
       | Code (Expr g r A)

Rows:
  r, s ::= { l : A, ... } | r1 ∪ r2 | r \ l | ρ
```

Derived:

```text
Rel r       = Query () r              -- closed relation (bag of r)
Expr r A    = Expr Row r A            -- row-phase expression
-- Group r is the group's own non-empty bag; query output rows are written (k, Group r)
```

- `Expr g r A`: an expression over the row environment `r`, at phase `g`;
- `Query r s`: the **indexed relation** from input rows `r` to output rows `s`;
  [Superseded: `Query` is not an indexed monad and `&` is not its bind; `&` is plain
  function application (`x & f = f x`), and pipelines compose because a stage's output
  schema matches the next stage's input schema. See EFFECT-SYSTEM.md §4.6.]
- `Group r`: a **non-empty** bag of `r` (the interior of a group);
- `Ordered r`: ordered presentation (a sorting witness);
- `Param A`: a host/compile-time parameter;
- `Code (Expr ...)`: a quoted expression (parameters/anti-quotation).

---

## 3. Terms

### 3.1 The relation layer

```text
q ::= table T                       -- Table r -> Query () r
    | pure                         -- Query r r (identity relation)
    | q >>= k                      -- Query r s -> (s -> Query s t) -> Query r t
    | q1 >>> q2                    -- Query r s -> Query s t -> Query r t（Category）
    | map e                        -- Expr Row r s -> Query r s
    | filter p                     -- Expr Row r Bool -> Query r r
    | unionAll q1 q2               -- Query r s -> Query r s -> Query r s
    | distinct q                   -- Query r s -> Query r s
    | groupBy key                  -- Expr Row r k -> Query r (k, Group r)
    | fold1 f                      -- Fold1 r m -> Query r (k, Group r) -> Query r (k, m)
    | orderBy keys                 -- [Expr Row r key] -> Query () r -> Ordered r
    | page skip take               -- Nat -> Nat -> Ordered r -> Ordered r
    | window spec                  -- extension: WinSpec -> Query r r -> Query r (r, w)
```

### 3.2 The fold layer

```text
Fold1 r m ::= the aggregate a foldMap1 over a non-empty bag r produces
sum, count, avg, min, max, countDistinct, sumIf, countIf, ...
```

- `Fold1 r m` is a **first-class value** (not syntax);
- `fold1 f g` applies `f` to each non-empty group;
- `Group r` is non-empty, so `sum/min/max` do not need `Maybe`;
- `fold0` (a possibly empty fold) is used only for window frames/empty sets; it returns
  `Maybe m`.

### 3.3 The presentation layer

```text
Ordered r       -- an ordered row sequence (list + sorted witness)
orderBy keys    -- produces an Ordered
page skip take  -- the single pagination operator on Ordered (no separate limit/offset)
```

### 3.4 The value layer

```text
just, nothing, coalesce, isNull, isNotNull, eqMaybe
ifThenElse, case, let, records, field
Num/Fractional/Semigroup/Monoid/IsString instances; lifted Eq/Ord/Bool
```

### 3.5 Staging

```text
Param A
~p                              -- antiquote: insert a Param into an expression
Code (Expr g r A)               -- quoted expression
```

### 3.6 Extensions (not in the core)

```text
leftJoin / rightJoin / fullJoin -- Maybe rows
semiJoin / antiJoin             -- EXISTS/NOT EXISTS
window spec                     -- windows
intersect / except              -- the set layer
groupingSets / rollup           -- aggregate shapes
fix                             -- recursion
```

---

## 4. Typing

### 4.1 Expressions

```text
Γ, l : A ∈ r
---------------------------  (Field)
Γ ⊢ field @l : Expr Row r A

Γ ⊢ e : Expr g r A       A has a Num instance
----------------------------------------  (Num)
Γ ⊢ e + e' : Expr g r A

Γ ⊢ p : Expr g r Bool
Γ ⊢ a : Expr g r A
Γ ⊢ b : Expr g r A
---------------------------  (If)
Γ ⊢ if p then a else b : Expr g r A

Γ ⊢ x : Expr g r A      Γ ⊢ y : Expr g r A
-------------------------------------------  (LiftEq)
Γ ⊢ x .== y : Expr g r Bool

Γ ⊢ p : Expr g r Bool    Γ ⊢ q : Expr g r Bool
----------------------------------------------  (LiftBool)
Γ ⊢ p .&& q : Expr g r Bool

Γ ⊢ e : Expr Row r A
----------------------  (Group/agg marking, see below)
...
```

- The lifts of `Num`/`Fractional`/`Semigroup`/`Monoid`/`IsString` are instances;
- `Eq`/`Ord`/`Bool` are lifted classes (Haskell's `Eq` cannot be reused, because the result
  type is `Expr r Bool`);
- `field` is `HasField` projection; `local` is a row map (at the type level);
- An expression has no "made-to-measure AST node", only the primitives
  `Field`/`Prim`/`App`/`If`/`Local`.

### 4.2 Queries (indexed monad)

```text
-------------------  (Pure)
Γ ⊢ pure : Query r r

Γ ⊢ q : Query r s      Γ, x : s ⊢ k : Query s t
-----------------------------------------------  (Bind)
Γ ⊢ q >>= k : Query r t

Γ ⊢ q1 : Query r s      Γ ⊢ q2 : Query s t
-------------------------------------------  (Compose)
Γ ⊢ q1 >>> q2 : Query r t

Γ ⊢ e : Expr Row r s
--------------------  (Map)
Γ ⊢ map e : Query r s

Γ ⊢ p : Expr Row r Bool
-----------------------  (Filter)
Γ ⊢ filter p : Query r r

Γ ⊢ q1 : Query r s      Γ ⊢ q2 : Query r s
-------------------------------------------  (UnionAll)
Γ ⊢ unionAll q1 q2 : Query r s

Γ ⊢ q : Query r s
------------------  (Distinct)
Γ ⊢ distinct q : Query r s
```

- The semantics of `Query r s` is `r -> Bag s`; `pure r = {r}`;
  `(q >>= k) r = ⋃_{s ∈ q r} k s s`;
- `map e` and `filter p` are relation transformations;
- `distinct` applies duplicate elimination semantically; the type stays `Query r s`.
  [Superseded: the indexed-monad reading of `Query` is withdrawn. `&` is function
  application, not this bind, and a pipeline composes because a stage's output schema matches
  the next stage's input schema. See EFFECT-SYSTEM.md §4.6 and §11.8.]

### 4.3 Grouping/aggregation

```text
Γ ⊢ key : Expr Row r k
-----------------------
Γ ⊢ groupBy key : Query r (k, Group r)

Γ ⊢ f : Fold1 r m
-------------------------------------------
Γ ⊢ fold1 f : Query (k, Group r) (k, m)

Γ ⊢ q : Query r (k, Group r)     Γ ⊢ fold1 f as above
----------------------------------------------------
Γ ⊢ q >>> fold1 f : Query r (k, m)
```

- `Group r` is non-empty;
- `sum`/`count`/`avg`/`min`/`max` are `Fold1 r m`;
- `avg` uses the `(Sum, Count)` semigroup, and a non-empty group gives a non-empty result;
- `HAVING` = `filter` afterwards (semantically, filtering the aggregate result).
- The types of aggregate values (illustrative):

```text
sum   : Expr Row r a -> Fold1 r (Sum a)
count : Fold1 r Count
avg   : Expr Row r a -> Fold1 r (Avg a)
min   : Expr Row r a -> Fold1 r a
max   : Expr Row r a -> Fold1 r a
```

### 4.4 Presentation

```text
Γ ⊢ keys : [Expr Row r key]     Γ ⊢ q : Query () r
---------------------------------------------------
Γ ⊢ orderBy keys q : Ordered r

Γ ⊢ o : Ordered r     Γ ⊢ skip : Nat     Γ ⊢ take : Nat
-------------------------------------------------------
Γ ⊢ page skip take o : Ordered r
```

- `Ordered` can only be produced by `orderBy`; `page` can only be applied to `Ordered`;
- there is no "unordered pagination" and no "limit first, then offset".

### 4.5 Values/Maybe

```text
Γ ⊢ x : Expr g r A
--------------------  (Just)
Γ ⊢ just x : Expr g r (Maybe A)

Γ ⊢ d : Expr g r A     Γ ⊢ m : Expr g r (Maybe A)
-------------------------------------------------
Γ ⊢ coalesce d m : Expr g r A

Γ ⊢ m : Expr g r (Maybe A)
--------------------------
Γ ⊢ isNull m : Expr g r Bool
```

- A predicate is `Expr g r Bool`; `Maybe Bool` is downgraded explicitly with
  `whereTrue`/`isTrue`;
- `sum`/`count` use `Fold0`/a `Maybe` target for `Maybe` inputs;
- `Ord` does not use Haskell's `Nothing < Just` for `Maybe`; it uses an explicit
  `NullsOrder`.

### 4.6 Parameters

```text
Γ, p : Param A ⊢ e : Expr g r B
--------------------------------
Γ ⊢ λp. e : Param A -> Expr g r B

Γ ⊢ p : Param A
----------------  (Antiquote)
Γ ⊢ ~p : Expr g r A
```

- `Param` and `Row` are two environments; `~p` inserts a `Param` only;
- after normalisation it is an SQL parameter/literal; one SQL statement within the static
  fragment.

---

## 5. Semantics (denotational, brief)

```text
⟦Query r s⟧ : r -> Bag s
⟦pure⟧ r = {r}
⟦q >>= k⟧ r = ⋃_{s ∈ ⟦q⟧ r} ⟦k s⟧ s
⟦map e⟧ r = {⟦e⟧ r}
⟦filter p⟧ r = if ⟦p⟧ r then {r} else ∅
⟦unionAll q1 q2⟧ r = ⟦q1⟧ r ⊎ ⟦q2⟧ r
⟦distinct q⟧ r = D(⟦q⟧ r)
⟦groupBy key⟧ r = groupBy(⟦key⟧) (⟦q⟧ r)
⟦fold1 f⟧ (k, g) = (k, foldMap1 f g)
⟦orderBy keys⟧ = sortBy ...
⟦page skip take⟧ = drop skip ∘ take take
```

- `Bag` is a finite multiset; `D` is duplicate elimination;
- the semantics of `Expr Row r A` is `r -> A`;
- `Expr Agg/Win` is typing-only; the semantics of aggregation/windows is given by
  fold/comonad;
- a `Maybe` value is `A + 1`; `Group` is `NonEmpty (Bag r)`;
- `Ordered` is a list carrying a sorting witness; `Param` is substituted at compile time.

**Fragment promise:**

- The semantics covers `SPJ + UNION ALL + DISTINCT + GROUP BY/aggregates + ORDER/LIMIT/windows`;
- it excludes recursion, arbitrary correlated subqueries, `LATERAL` and DDL/DML;
- NULL uses `Maybe` plus a 2VL predicate boundary; full 3VL is an extension;
- dialect semantics are constrained by capabilities; the core semantics is dialect-agnostic.

---

## 6. Laws (10 of them)

### L1. Query indexed monad

```text
pure >>= k        = k
q >>= pure        = q
(q >>= k) >>= h   = q >>= (k >=> h)
(q1 >>> q2) >>> q3 = q1 >>> (q2 >>> q3)
pure >>> q = q       q >>> pure = q
```

[Superseded: Cagara's `Query` is not an indexed monad. `&` is plain function application
(`x & f = f x`), so `pure`/`>>=`/`>>>` are not the composition mechanism in the language;
a pipeline composes because a stage's output schema matches the next stage's input schema.
See EFFECT-SYSTEM.md §4.6 and §11.8.]

### L2. UnionAll is a commutative monoid

```text
q ∪ ∅ = q
q1 ∪ q2 = q2 ∪ q1
(q1 ∪ q2) ∪ q3 = q1 ∪ (q2 ∪ q3)
```

### L3. map/filter distribution

```text
(q1 ∪ q2) >>> map e = (q1 >>> map e) ∪ (q2 >>> map e)
(q1 ∪ q2) >>> filter p = (q1 >>> filter p) ∪ (q2 >>> filter p)
q >>> map e >>> filter p = q >>> filter p >>> map e   -- when p does not depend on e
```

### L4. Distinct

```text
distinct (distinct q) = distinct q
distinct (q1 ∪ q2) = distinct (distinct q1 ∪ distinct q2)
```

(`distinct` is not a semiring homomorphism; only the supported laws are given.)

### L5. Fold fusion

```text
foldMap1 f (fmap g xs) = foldMap1 (f ∘ g) xs         -- xs : NonEmpty (Bag r)
fold1 f (q >>> groupBy k) = ...                     -- fold over each non-empty group
```

### L6. Aggregate semigroups

```text
sum (x <> y) = sum x <> sum y            -- the semigroup of the target m
count = foldMap1 (const (Count 1))
avg = (Sum, Count) semigroup, then divide
```

### L7. Order/Page

```text
sorting with orderBy keys q is stable (re-sorting with the same keys leaves row order unchanged)
the composition law of page s t must make the skip/take order explicit
page works only on an Ordered
```

### L8. Maybe

```text
coalesce d (just x) = x
isNull nothing = true
eqMaybe (just x) (just y) = x .== y
eqMaybe nothing nothing = true
```

### L9. Parameters

```text
(λp. e) a = e[a/p]
substitution of ~p is capture-avoiding
[static fragment] one SQL statement after normalisation
```

### L10. Type classes

```text
Functor/Applicative/Monad laws
Num/Fractional/Semigroup/Monoid/IsString pointwise laws
LiftEq/LiftOrd/LiftBool agree with the underlying classes
```

> The above are **checkable equations**, not formal proofs; Step 2/3 verifies them with
> property tests + engine differentials + compile-fail tests.

---

## 7. Normal form and SQL compilation

### 7.1 U-expression

```text
D( Σ_i ∏_j q_ij )
```

- `q_ij` is a table/indicator function/join condition;
- `Σ` corresponds to `UNION ALL`;
- `∏` corresponds to `JOIN`/Cartesian product plus conditions;
- `D` corresponds to `DISTINCT`/`UNION`;
- `groupBy`/`fold1` are folds acting on `Σ`;
- `orderBy`/`page` are the outer presentation;
- shared subexpressions → CTEs.

### 7.2 SQL shapes

- `HAVING` vs a derived table: the same core term, two equivalent SQL statements;
- `CTE` vs inlining: sharing/performance;
- join order: semiring commutativity + cost;
- `DISTINCT ON` vs a window: dialect/semantics;
- a window subquery vs `QUALIFY` (where the dialect supports it).

**The shape choice is not semantics**; every shape is determined by the semantics of the core
term, and equivalence is guaranteed by the laws of §6.

### 7.3 Dialects

```cagara-fragment
class Supports (d :: Dialect) (f :: Feature)
compile :: forall d. KnownDialect d => Query () r -> SQL d
```

- capabilities such as `FullJoin`/`NullsFirst`/`Decimal`/`TryCast`;
- unsupported = a type error; there is no promise that "if it generates, it runs".

---

## 8. Surface / elaboration (no sugar)

**Core surface:**

```cagara-fragment
-- relations (compose Query with >>>, or use >>= for a dependent bind)
q >>> map e
q >>> filter p
q1 `unionAll` q2
q >>> distinct

-- aggregation (groupBy/fold1 are Query transformations)
q >>> groupBy key >>> fold1 sum
q >>> groupBy key >>> fold1 (record aggregate)   -- record aggregate
q >>> groupBy key >>> fold1 sum >>> filter having

-- presentation (orderBy/page are functions returning Ordered)
q & orderBy keys & page skip take

-- values
field @l / records / if / let / just / coalesce

-- parameters
\p -> e
~p
```

- there is no `summarize`/`window`/`select`/`update`/`agg` stage syntax;
- there is no `&?`/`&=`/`&+`/`&*` symbolic shorthand;
- `do`/`fmap`/`filter`/`groupBy`/`fold1`/`orderBy`/`page` are all ordinary
  functions/primitives;
- `groupBy`/`fold1` can be combined into multiple aggregates with records;
- windows/outer joins/recursion are extension functions/types, not core syntax.

**Elaboration:** surface → core term; it does not change semantics, and it does no type-driven
implicit rewriting (apart from type-class instances/defaulting, which is overloading, not sugar).

---

## 9. The parameter stage

```text
Param A        -- host/compile-time value
Expr g r A     -- row expression
Code (Expr g r A)
```

- two environments: `Param` and `Row`; do not merge them into one Reader;
- `~p` anti-quotes; normalisation substitutes; capture-avoiding;
- "one SQL" within the static fragment; dynamic queries (whose structure depends on row data)
  are rejected, and multiple SQL statements are an extension;
- this fixes two real bugs: a parameter lost through projection, and the same parameter joined
  twice losing one side.

---

## 10. Maybe / totality

- `Maybe` is in the value layer; `just`/`nothing`/`coalesce`/`isNull`/`eqMaybe`;
- predicates are `Bool`; `Maybe Bool` uses `whereTrue`;
- `Group` is non-empty → `fold1` is non-empty; a window frame may be empty → `fold0`/`Maybe`;
- `NonEmpty`/`NonZero`/`Nat`/`Decimal p s` as refinements/types;
- no `undefined`/exceptions/silent overflow; `safeDiv`/checked arithmetic;
- normalisation fuel/termination measure; recursion is a separate extension.

---

## 11. Extensions (not part of the core)

| Extension | Type/semantics | Notes |
|---|---|---|
| `leftJoin`/`rightJoin`/`fullJoin` | the right/left row is `Maybe`; outer-join semantics | a null extension; `Maybe` rows |
| `semiJoin`/`antiJoin` | keep the left row; EXISTS/NOT EXISTS | correlated-subquery fragment |
| `window` | WinSpec + comonad/frame | a separate phase; cannot nest |
| `intersect`/`except` | quotient at the set layer | kept apart from bag/union |
| `groupingSets`/`rollup` | several groupBy + union + a `Nothing` key | typed combinators |
| `fix` | least fixed point | recursive CTEs; termination/monotonicity |
| `LATERAL`/arbitrary correlated subqueries | beyond the core | escape hatch/multiple SQL statements |

---

## 12. Explicitly out of scope

- DDL/DML/transactions;
- user-defined functions/types (closed for now);
- full dependent types;
- a promise of full SQL equivalence;
- putting `.field`/surface tricks into the core;
- dynamic query structure (choosing a table/query from row data);
- silent support for unverified dialects;
- implicit casts/implicit defaulting (except type-class defaulting).

---

## 13. Decisions still to be made (the big ones)

1. **`Query r s` vs `Rel r`**: this specification chooses `Query r s` (an indexed monad), with
   `Rel r = Query () r`; the `do`/`pure` rules and the implementation cost need confirming.
   [Superseded: `Query` is not an indexed monad, and `&` is function application, not bind.
   See EFFECT-SYSTEM.md §4.6.]
2. **Deep vs Tagless**: the core chooses a deep initial algebra; tagless is only for
   libraries/multiple interpreters.
3. **Weight semiring**: the core uses `Bag` first; `Rel w r`/provenance is an extension.
4. **Aggregate types**: `Fold1 r m` as a first-class value + record aggregates; whether we need
   more precise dependent records.
5. **NULL**: `Maybe` + a 2VL boundary, or full 3VL; 2VL first.
6. **Windows/outer joins**: extension or core; extension first.
7. **`GROUPING SETS`**: later; several groupBy + union first.
8. **Dialects**: the core semantics is dialect-agnostic; capabilities live in the backend.
9. **schema**: the type-level `Table` is generated by the DB/DDL; the core defines no
   introspection.
10. **surface**: whether the sugar-free core is enough; the final shape of `.field`/records/`do`
    is deferred.

---

## 14. Next step (Step 2)

Build a **minimal type-checking prototype**, without implementing an SQL backend:

- implement `Row`/`HasField`/`Expr g r a`/`Query r s`/`Group`/`Ordered`;
- implement `pure`/`>>=`/`map`/`filter`/`unionAll`/`distinct`/`groupBy`/`fold1`/
  `orderBy`/`page`;
- implement a minimal set of `Maybe`, `Param` and lifted `Eq/Ord/Bool`;
- use 10 examples: inner join, groupBy+sum/count/avg, HAVING, leftJoin (extension), window
  (extension), top-N, set ops, params, null, date/decimal;
- verify: whether the typing rules are self-consistent, whether error messages are readable,
  and whether `Query r s` is nicer to write than `Rel r`.

Step 3 then does normalisation/equivalence (U-expression + laws + SQL shapes + differentials).

---

## 15. In one sentence

> **The core of SQL-λ = the indexed relation `Query r s` (bag/indexed monad) +
> the row phase `Expr g r a` (reader/grade) + non-empty group folds + ordered presentation +
> a `Maybe` value layer + two-level parameters + dialect capabilities;
> SQL is one interpreter of `Query () r`, not the core syntax.**
> [Superseded: only the first clause is stale. `Query` is not an indexed monad; `&` is
> application, and a pipeline composes because each stage's output schema matches the next
> stage's input schema. See EFFECT-SYSTEM.md §4.6.]