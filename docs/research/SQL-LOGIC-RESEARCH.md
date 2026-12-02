# Expressing SQL's Logic: From Relational Calculus to U-semiring and Structural Recursion

> Research question: under the premise of pure FP, **how can SQL's logic be expressed more
> precisely and more composably**, rather than merely being syntactic sugar for SQL. This
> document does four things:
>
> 1. split SQL's logic into seven layers that can each be formalised independently;
> 2. compare the coverage of existing theories (relational calculus, U-semiring, NRC/structural
>    recursion, monad comprehension, comonad, graded/coeffect, provenance, Datalog, refinement);
> 3. propose a synthesis calculus **SQL-λ** (semiring-valued relations + monoid folds +
>    ordered/comonadic presentation + 3VL boundary + graded/refinement types);
> 4. discuss the decidability of logical equivalence, tooling, and a research agenda.
>
> Conclusion first: **SQL's logic is neither first-order logic nor plain bag relational
> algebra; the most faithful existing foundation is U-semiring (bag multiplicity + unbounded
> summation + duplicate elimination), the purest-FP typed foundation is NRC/structural
> recursion, and the reference semantics closest to real SQL (NULL/name binding) is
> Guagliardo–Libkin. Combining the three with comonad/order, 3VL, and graded/refinement
> types is the direction that "better expresses SQL's logic".**

---

## 0. Abstract: SQL's logic consists of seven layers

| Layer | SQL construct | Logical/algebraic structure | Best existing theory |
|---|---|---|---|
| 1. Relational core | `FROM/WHERE/SELECT/JOIN` | positive existential logic + relational algebra; bag weights | U-semiring / relational calculus / NRC |
| 2. Duplicates/sets | `UNION ALL` vs `UNION`, `DISTINCT` | semiring addition + duplicate elimination | U-semiring |
| 3. Aggregation | `GROUP BY`, `SUM/COUNT/AVG`, `HAVING` | quotient + semigroup/monoid fold | NRC's summation / structural recursion; our `Fold1/Fold0` |
| 4. Order/window | `ORDER BY/LIMIT/OFFSET`, window functions | ordered sequences + comonad | list algebra + Uustalu–Vene comonad |
| 5. NULL | three-valued logic, `IS NULL`, `NOT IN` | Kleene 3VL / option boundary | Guagliardo–Libkin's semantics of real SQL |
| 6. Recursion | recursive CTEs, `WITH RECURSIVE` | least fixed point / Datalog | fixpoint logic, Datalog |
| 7. Value domains/types | schema, decimal, enum, units | row types + refinements + grades | DataKinds/GADT/type families; Liquid/refinement |

**Core thesis:**

> SQL's relational core = **semiring-valued positive existential logic** (U-semiring);
> aggregation = **monoid fold over non-empty groups**;
> order/window = **comonadic presentation**;
> NULL = **3VL boundary** (not something `Maybe` can fully replace);
> recursion = **fixpoint**;
> types = **row + phase grade + refinement**.
>
> Fusing these seven layers into a single type system is necessarily ad-hoc; only by
> separating them and giving each its own laws can both precision and composability be had.

---

## 1. Why "first-order logic + sets" is not enough

### 1.1 Relational calculus = first-order logic (set semantics)

Codd's relational calculus views a query as a first-order formula:

```text
{ (x1,...,xn) | φ(x1,...,xn) }        -- φ is a first-order formula
```

`SELECT-FROM-WHERE` is its positive existential fragment; `EXISTS`/`NOT EXISTS`/`IN` are
quantifiers; relational algebra and relational calculus for SPJ are equivalent (Codd's
theorem). Under set semantics, **CQ containment is NP-complete** (Chandra–Merlin 1977),
which is the starting point of equivalence theory.

But SQL is not set semantics:

- SQL is a **bag** (multiset); `SELECT` does not deduplicate; `UNION ALL` keeps duplicates.
- `GROUP BY`/aggregation **is not first-order logic**: `SUM/COUNT/AVG` exceed first-order
  definability (counting/summing).
- `ORDER BY/LIMIT` **are not relational operators**: they change observable results and
  break commutativity.
- `NULL` is **three-valued logic**; `NULL = NULL` is unknown, and the semantics of
  `NOT IN`/`EXISTS` depends on this.
- Recursive CTEs are a **fixed point**, not first-order.

So "stuffing SQL into first-order logic" necessarily loses something. The right move is
**layering**.

### 1.2 SQL's logic is closer to "semiring-valued logic"

If every output tuple is given a **weight** (multiplicity), a relation becomes a function:

```text
R : Tuple -> Semiring
```

- set semantics: weights ∈ `Bool` (0/1);
- bag semantics: weights ∈ `Nat` (multisets);
- provenance: weights ∈ a polynomial semiring;
- probability: weights ∈ `[0,1]` (but probability needs extra constraints).

Thus:

- `UNION ALL` = pointwise addition;
- `JOIN` = multiplication with a condition (convolution);
- `WHERE` = multiplication by a 0/1 indicator function;
- `SELECT` (projection) = summation over hidden columns;
- `DISTINCT` = duplicate elimination (support);
- `GROUP BY` = grouping by key, then folding the weights inside each group;
- `ORDER BY` = another layer (list).

This is the central idea of **U-semiring**. It is not "another syntax" but the
**algebraic logic** of SQL's bag semantics.

---

## 2. Coverage matrix of existing theories

| Theory | Relational core | bag/duplicates | Aggregation | Order/window | NULL/3VL | Recursion | Typed | Equivalence | Role |
|---|---|---|---|---|---|---|---|---|---|
| Relational algebra/calculus (sets) | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | CQ NP-complete | semantic base |
| **U-semiring** | ✓ | ✓ | partial/needs extension | ✗ | ✗ | ✗ | half | U-expression + SMT | **bag-logic core** |
| **NRC/structural recursion** | ✓ | set version; bag needs extension | ✓ (summation) | ✗ | ✗ | finite/additive | ✓ | research-grade | **pure-FP typed calculus** |
| Monad comprehension | ✓ | doable for bags | ✗ | ✗ | ✗ | ✗ | ✓ | monad laws | syntax/composition |
| Comonad/ordered | ✗ | list | partial | ✓ | ✗ | ✗ | ✓ | list/comonad laws | presentation layer |
| Graded/coeffect | — | — | phase/cardinality | — | — | — | ✓ | — | type layer |
| Provenance semiring | ✓ | ✓ | aggregate provenance | ✗ | ✗ | ✗ | half | semiring equations | semantics/lineage |
| Categorical databases/CQL | ✓ | ✗ | ✗ | ✗ | ✗ | — | ✓ | — | schema/migration |
| Datalog/fixpoint | ✓ | sets | aggregate extension | ✗ | ✗ | ✓ | ✓ | fragments decidable | recursion |
| Refinement/dependent types | — | — | `NonEmpty` | — | `Maybe` | — | ✓ | — | type correctness |
| Guagliardo–Libkin | ✓ | ✓ | partial | ✗ | ✓ | ✗ | half | reference semantics | **real SQL semantics** |

**How to read this:**

- No single theory covers everything; **U-semiring + NRC + comonad + 3VL + fixpoint + types**
  is the combination with the widest coverage.
- U-semiring is the best logic for **bags/duplicates/projection summation**;
- NRC/structural recursion is the best calculus for **aggregation + typing + pure FP**;
- comonad is the best structure for **order/window**;
- Guagliardo–Libkin is the reference semantics for **real SQL's NULL/name binding/bag**;
- Datalog/fixpoint supplies **recursion**;
- refinement/graded types supply **type correctness**.

---

## 3. U-semiring: the logic of SQL's bag semantics

### 3.1 Definition (concept version)

A **U-semiring** `(A, 0, 1, +, ×, Σ, D)`:

- `(A, 0, 1, +, ×)` is a commutative semiring;
- `Σ` is **unbounded summation**: for any (finite/infinite) index set `I`,
  `Σ_{i∈I} a_i ∈ A`; satisfying empty sum = 0, singleton = `a_i`, and the distributive law
  `a × Σ_i b_i = Σ_i (a × b_i)`;
- `D` is **duplicate elimination**: `D(0)=0`, `D(a) ≠ 0` when `a ≠ 0`,
  `D(D(a))=D(a)`, and it has support laws with `+`/`×` (see the paper).

A **relation** is a finitely-supported function `R : Tuple -> A`; a query is a U-expression:

```text
q ::= 0 | 1 | q1 + q2 | q1 × q2 | Σ_i q_i | D(q) | ...
```

The translation of SQL (concept version):

```text
FROM/WHERE/SELECT        ->  Σ_{bindings} ∏ [predicates] × [projection]
UNION ALL                ->  q1 + q2
UNION / DISTINCT         ->  D(q1 + q2) / D(q)
JOIN                     ->  q1 × q2 × [join predicate]
```

Semantically, `UNION ALL` is semiring addition, `JOIN` is multiplication, `WHERE` is
multiplication by an indicator function, `SELECT` is summation over hidden variables, and
`DISTINCT` is `D`. This corresponds exactly to bag semantics.

### 3.2 Why it is a "logic" rather than an "implementation trick"

- It turns SQL's bag/duplicate/projection summation into an **equational theory**;
- equivalence = equality of U-expressions under the U-semiring axioms;
- a fairly large fragment can be decided with **UDP** (the U-expression decision
  procedure) or SMT;
- tools such as Cosette/QED model SQL's bag semantics on exactly this basis
  (Cosette also handles constraints/keys/foreign keys);
- it explains why `UNION ALL`, `DISTINCT`, projection and join reordering have laws,
  while `ORDER BY` does not.

### 3.3 Boundaries

- **Aggregation**: `SUM/COUNT/AVG` are not semiring expressions; they need an additional
  fold/aggregation structure (NRC's summation, our `Fold1/Fold0`, or a provenance semiring
  with aggregation). U-semiring's strength is SPJ + union + distinct; aggregation is an
  extension point.
- **NULL/3VL**: U-semiring models multiplicity, not SQL's unknown directly; NULL needs a
  separate 3VL value layer (Guagliardo–Libkin).
- **Order/window**: U-semiring is order-insensitive; `ORDER BY/LIMIT`/windows need a
  list/comonad layer.
- **Recursion**: U-semiring contains no fixpoint; recursive CTEs need a Datalog/fixpoint
  layer.

> So U-semiring is the logic of "relational core + duplicates", not of "all of SQL".
> But it is currently the algebraic logic closest to SQL's bag semantics.

---

## 4. NRC / structural recursion: a typed calculus for pure FP

### 4.1 Nested Relational Calculus (NRC)

NRC is a purely functional query calculus with sets/nested sets:

```text
Types:  A ::= B | Unit | A × A | Set A | ...
Terms:  e ::= x | () | (e1,e2) | ∅ | {e} | e1 ∪ e2
           | { e | x ∈ e1 }        -- comprehension
           | map f e | filter p e
           | bigUnion e
           | srec ...               -- structural recursion
```

- **Structural recursion** is NRC's "fold": induction over a set, guaranteeing totality
  (finite sets → finite sets);
- restricted structural recursion = the expressive power of relational algebra;
- adding **summation/aggregation**, powerset and so on expresses more (the papers study
  its intensional expressive power);
- NRC has a **type system** and is pure FP; a Coq formalisation (syntax and semantics)
  already exists.

### 4.2 Why NRC matters for "better expressing SQL's logic"

- It puts **relational algebra + nesting + aggregation** into one typed λ-calculus;
- `fold`/structural recursion corresponds exactly to SQL's aggregation
  (`foldMap`/`Monoid`), and is total;
- comprehension corresponds exactly to SQL's `SELECT-FROM-WHERE` and nested subqueries;
- it is consistent with Haskell's `Foldable`/`Monad`/`Semigroup` style;
- it provides the most direct precedent for "typing + pure FP + aggregation" in a query
  language.

### 4.3 Boundaries

- Original NRC has **set semantics**; SQL is bag. A multiset/bag version is needed
  (or one works inside a semiring);
- NRC has no **order/window** (order-insensitive);
- it has no **NULL/3VL** (values are pure values); a separate option/3VL is needed;
- it has no SQL's **name binding/aliases/correlated subqueries** (needs extension);
- it has no **recursion** (unless a fixpoint is added);
- equivalence/optimisation has been studied at the NRC level, but the tools are less
  mature than U-semiring's.

> NRC is the best starting point for "pure-FP typed SQL logic"; U-semiring is the best
> semantics for "bags/duplicates"; together = multiset/semiring-valued NRC + folds.

---

## 5. Guagliardo–Libkin: reference semantics for real SQL

- **"A Formal Semantics of SQL Queries, Its Validation, and Applications"**
  (Guagliardo & Libkin, PVLDB 11(1):27–39, 2017).
- Covers basic SQL: `SELECT-FROM-WHERE` + subqueries + set/bag operations + NULL; it does
  not evade the real language's name binding, scoping, aliases and so on;
- it interprets SQL with one formal semantics and validates it against real engines on a
  large number of random queries/databases;
- applications include equivalence, optimisation and semantics validation.

**Why it matters:**

- it shows that "simplified semantics" (SPJ + sets only) misses SQL's key behaviour:
  NULL, name binding, correlated subqueries, bag/set mixing;
- it provides a ground truth usable as **reference semantics**;
- for Cagara: the generated SQL can use it (or a fragment of it) as the semantic baseline,
  rather than relying only on "relational-algebra intuition".

**Limitations:** the basic SQL fragment; it does not include all aggregation/window/recursion;
equivalence still needs tools/fragments.

---

## 6. Other key theories

### 6.1 Monad comprehension

- `SELECT-FROM-WHERE` is a monad comprehension:
  `{ e | x ← q, p }`; `JOIN` = bind + guard; `UNION ALL` = `MonadPlus`;
- suitable for the relational core and the surface (`do`/comprehension);
- **does not cover GROUP BY** (group is not bind); a fold layer is needed.

### 6.2 Comonad / ordered

- `ORDER BY/LIMIT/window` are order-sensitive and not relational operators;
- model them with `Ordered`/`NonEmpty`/list or a stream comonad;
- window functions = `duplicate` (neighbourhood) + `extract` (current row);
- orthogonal to U-semiring/NRC; equivalence is list equivalence, not bag equivalence.

### 6.3 3VL / NULL

- SQL's `NULL` is Kleene three-valued logic; the semantics of `NOT IN`/`EXISTS`/`NULL=NULL`
  cannot be approximated with `Maybe` alone;
- design choices:
  (a) full 3VL (faithful but complex);
  (b) value-layer `Maybe` + predicate layer forced to 2VL (the direction Cagara takes now),
      confining 3VL to the boundary;
- Guagliardo–Libkin provides the reference semantics for (a); Cagara's (b) is more
  composable, but it must state "which SQL queries it is equivalent to".

### 6.4 Recursion / fixpoint

- recursive CTE = least fixed point; Datalog = positive Horn + fixpoint;
- semantics/equivalence/termination of recursive queries are each independent problems;
- typed fixpoints (`Fix`/`Mu`), stratified negation;
- not the same thing as the relational core's fold.

### 6.5 Provenance semiring

- relation values ∈ any commutative semiring (Bool/Nat/polynomial/probability);
- unifies set/bag/provenance; the provenance of aggregation needs extra structure;
- valuable for debugging/lineage/incrementality;
- same origin as U-semiring, but more general.

### 6.6 Categorical / CQL

- schema as a category, instances as functors, queries as Kan extensions;
- extremely compositional, good for schema/migration/lineage;
- weak on aggregation/order/window, so unsuitable as the sole foundation of SQL's logic.

### 6.7 Graded / coeffect / refinement

- phase (row/agg/win), cardinality (1:1/1:N) as grades;
- `NonEmpty`/`NonZero`/`Decimal p s`/`Nat` as refinements;
- a key complement for type correctness, not SQL's logic itself.

---

## 7. The synthesis calculus: SQL-λ

Combining the theories above into one typed calculus, as a candidate formalisation of
"SQL's logic".

### 7.1 Kinds / types

```text
Kinds:  Type, Row, Phase, Weight, Dialect
Types:
  A ::= Int | Bool | String | Date | Decimal p s | Maybe A
      | A × A | { l : A, ... } | Rel R r | Ord r | Group k r | Win r a
Rows:
  r ::= { l : A, ... } | r1 ∪ r2 | r \ l | ...
Weights:
  R ::= Nat | Bool | Provenance | ...
Phases:
  p ::= Row | Agg | Win
```

- `Rel R r`: an `R`-weighted bag of rows `r`;
- `Ord r`: an ordered sequence (with ordering witness);
- `Group k r`: `k ↦ NonEmpty (Rel R r)`;
- `Win r a`: window/neighbourhood;
- `Maybe A`: value-layer NULL;
- `Decimal p s`: precision/scale.

### 7.2 Terms

```text
q ::= table T
    | ∅
    | q1 ∪ q2
    | q1 ×_p q2
    | σ_p q
    | π_f q
    | distinct q
    | groupBy_k q
    | agg_{k,f} q
    | sortOn_k q
    | page_{n,m} q
    | window_s q
    | fix X. q                  -- optional, guarded/stratified
```

### 7.3 Typing (core rules, schematic)

```text
Γ ⊢ q : Rel R r       Γ ⊢ p : r → Bool
----------------------------------------
Γ ⊢ σ_p q : Rel R r

Γ ⊢ q1 : Rel R r      Γ ⊢ q2 : Rel R s
Γ ⊢ p : r → s → Bool
----------------------------------------
Γ ⊢ q1 ×_p q2 : Rel R (r × s)

Γ ⊢ q : Rel R r       Γ ⊢ f : r → s
----------------------------------------
Γ ⊢ π_f q : Rel R s

Γ ⊢ q : Rel R r
----------------
Γ ⊢ distinct q : Rel R r         -- applies D semantically

Γ ⊢ q : Rel R r       Γ ⊢ k : r → κ
----------------------------------------
Γ ⊢ groupBy_k q : Rel R (κ × Group r)

Γ ⊢ q : Rel R (κ × Group r)   Γ ⊢ f : r → m   Semigroup m
----------------------------------------------------------
Γ ⊢ agg_{k,f} q : Rel R (κ × m)

Γ ⊢ q : Rel R r       Γ ⊢ k : r → s   Ord s
--------------------------------------------
Γ ⊢ sortOn_k q : Ord r

Γ ⊢ q : Ord r         n,m : Nat
-------------------------------
Γ ⊢ page_{n,m} q : Ord r
```

Key points:

- `σ`'s predicate is `Bool` (2VL), not `Maybe Bool`; 3VL is confined to the boundary;
- `groupBy`'s inner layer is `NonEmpty`, so `agg` uses `Semigroup`, and empty groups do not
  exist → non-empty aggregation has no NULL;
- `page` requires `Ord`; paging an unordered query is a type error;
- `distinct` changes semantics (`D`) but keeps the type `Rel R r` (or marks `R` as a
  semiring "supporting D");
- `window` is a comonadic operation on `Ord`/`Win`.

### 7.4 Semantics (concept version)

```text
⟦Rel R r⟧         = { f : r → R | f has finite support }
⟦∅⟧               = 0
⟦q1 ∪ q2⟧         = ⟦q1⟧ + ⟦q2⟧
⟦q1 ×_p q2⟧(r,s)  = Σ_{r,s} ⟦q1⟧(r) × ⟦q2⟧(s) × [p(r,s)]
⟦σ_p q⟧(r)        = ⟦q⟧(r) × [p(r)]
⟦π_f q⟧(s)        = Σ_{r: f(r)=s} ⟦q⟧(r)
⟦distinct q⟧(r)   = D(⟦q⟧(r))
⟦groupBy_k q⟧     = group by k, inner groups non-empty, weights summed in R
⟦agg_{k,f} q⟧     = foldMap1 f over each group
⟦sortOn_k q⟧      = the ordered sequence sorted on k
⟦page_{n,m} q⟧    = drop n ∘ take m
⟦window_s q⟧      = the comonadic neighbourhood transform determined by s
```

- `Maybe` value layer: `⟦Maybe A⟧ = A + 1`;
- predicates are `Bool`: SQL's 3VL is resolved at the boundary (or made explicit with
  `whereTrue`);
- for full SQL semantics one can replace the value domain with 3VL/Kleene and use 3VL at
  the predicate layer; Guagliardo–Libkin is the reference.

### 7.5 Laws

The U-semiring layer:

```text
q + 0 = q
q1 + q2 = q2 + q1
(q1 + q2) + q3 = q1 + (q2 + q3)
(q1 × q2) × q3 = q1 × (q2 × q3)
q × 1 = q
q1 × (q2 + q3) = q1×q2 + q1×q3
a × (Σ_i b_i) = Σ_i (a × b_i)
D(D(q)) = D(q)        -- idempotent
-- the support laws of D with +/× are in the U-semiring paper
```

The fold layer:

```text
fold1 f (map g q) = fold1 (f ∘ g) q
groupBy_k (σ_p q) = regroup (map (second (σ_p)) (groupBy_k q))
agg_{k,f} (σ_{k∘p} q) = σ_{p∘fst} (agg_{k,f} q)   -- filtering on the key only
```

The ordered/comonad layer:

```text
sortOn k (sortOn k q) = sortOn k q
page n m (page n' m' q) = ...        -- make the drop/take order explicit
extract ∘ duplicate = id             -- comonad
```

Maybe/value layer:

```text
coalesce d (just x) = x
eqMaybe ...                          -- explicit comparison of SQL NULL
```

### 7.6 Normal form and SQL compilation

U-expression normal form (schematic):

```text
D( Σ_i ∏_j q_{ij} )                 -- sum of products + duplicate elimination
```

- each `∏_j q_{ij}` corresponds to a `FROM/JOIN`;
- `Σ_i` corresponds to `UNION ALL`;
- `D` corresponds to `DISTINCT`/`UNION`;
- `groupBy`/`agg` are folds acting on the `Σ`;
- `sortOn`/`page` are the outer presentation;
- shared subexpressions → CTEs;
- SQL's "shape" (HAVING vs a derived table, CTE vs inlining, join order) is different
  presentation of the same normal form, chosen by cost/heuristics.

---

## 8. Equivalence: what can be proved, and how

### 8.1 Fragments and known results

| Fragment | Equivalence/containment | Notes |
|---|---|---|
| CQ (set semantics) | containment NP-complete | Chandra–Merlin 1977 |
| CQ (bag semantics, with inequalities) | decidable in PSPACE; at least as hard as graph isomorphism; exact complexity open | Green et al. |
| SPJ + union + distinct (bag) | U-semiring/U-expression; UDP/SMT; Cosette/QED | real tools prove many rules |
| + aggregation/HAVING | no complete decision procedure; needs fold laws + differencing + research | open |
| + ORDER/LIMIT/window | not bag equivalence; list/comonad semantics | order-sensitive, weak tooling |
| + NULL/3VL | reference semantics Guagliardo–Libkin; equivalence research-grade | complex |
| + recursive CTEs | undecidable in general; Datalog fragments decidable | restricted fragments |
| full SQL | undecidable | do not promise it |

### 8.2 Proof/verification tools

- **UDP** (the U-expression decision procedure) and the **U-semiring** axioms:
  translate a query into a U-expression, normalise it, then decide with SMT;
- **Cosette** (CIDR 2017): SQL equivalence proofs/counterexamples, with support for
  constraints/keys;
- **QED** (PVLDB 17, 2024): a practical decider for U-semiring + SMT;
- **SQLSolver** (SIGMOD 2024): equivalence proofs for linear integer arithmetic;
- **SPES** (2020): symbolic equivalence under bag semantics;
- **Differential testing**: randomized differential testing on engines such as
  SQLite/DuckDB/Postgres;
- **Reference interpreter**: implement `⟦q⟧` per the SQL-λ semantics, and do
  property-based differential testing;
- **Coq/Lean mechanisation**: NRC already has a Coq formalisation; U-semiring/compiler
  correctness can be mechanised.

### 8.3 Strategy for Cagara

1. For the relational core (SPJ + union + distinct), use U-expression normal forms +
   U-semiring laws; prove what SMT/UDP can prove and use differencing for the rest.
2. For aggregation, use fold laws (group non-empty, fold fusion) + differential testing
   against the reference interpreter; do not promise "full aggregation equivalence".
3. For ORDER/LIMIT/window, use list/comonad laws + order-sensitive tests.
4. For NULL/3VL, use the reference semantics (the Guagliardo–Libkin fragment) or state
   Cagara's "2VL boundary" semantics explicitly; do not conflate them.
5. Support recursion only for restricted fragments (stratified/guarded), and state
   explicitly that general equivalence is not guaranteed.
6. Every rewrite rule gets a **property test + engine differencing**; key rules get
   cross-checked with Cosette/QED (for the fragments they cover).

---

## 9. What this means for Cagara

### 9.1 Semantic IR

- Upgrade `Rel` from "bag" to **`Rel R r`** (weight semiring `R`):
  - bag = `Nat`, set = `Bool`, provenance = polynomials;
  - `UNION ALL` = `+`, `JOIN` = `×`, `WHERE` = indicator multiplication,
    `SELECT` = summation, `DISTINCT` = `D`;
- this gives bag/duplicate/projection summation a uniform algebraic semantics, and gives
  "logical equivalence" a foundation;
- aggregation still uses `Group`/`Fold1`/`Fold0` (not hard-coded into the semiring);
- order/window uses `Ord`/`Win`/comonad;
- NULL uses `Maybe` + a 2VL predicate boundary (or explicit 3VL).

### 9.2 Type system

- row types + `Disjoint`/`Merge` (a join conflict is a type error);
- phase grade (Row/Agg/Win) + the `Combine` type family;
- `NonEmpty`/`Semigroup` aggregation; `Nat` paging; `Decimal p s`; `newtype`/ADT;
- dialect capability (`Supports d Feature`);
- `newtype`/ADT + `SqlRep`; closed type classes;
- totality (`safeDiv`/`Maybe`; no `undefined`/exceptions/silent overflow).

[Superseded: `Disjoint` no longer exists, and a join collision is not a type error: a join's
output is `joinOverlay`, which keeps both columns and renames the right-hand one
`right_<name>`. There is also no query-level `merge` primitive — `Prim::Merge` and the
`Cons::Merge` constraint were removed, and `merge ?r ?s` survives only as the row *former*
that types `update`, while two queries are combined by a join or a set operation. `Cons`
now has 12 variants, not 13, and there are 12 `step_*` functions, not 13. See
EFFECT-SYSTEM.md §6.3 and §7.1.]

### 9.3 Surface

- comprehension/`do` + `groupBy`/`foldMap` + `sortOn`/`take`;
- Haskell's `&`/`$`/`>>>`/`let`/`case` are retained;
- `select/update` give way to `fmap`/record update;
- `<>` is Semigroup; `/=` is inequality;
- if symbolic shorthands are retained, they are only sugar for lawful operators.

[Superseded: `&` is function application — `_&_ : ?a -> (?a -> ?b) -> ?b` in
`prelude/core.cagara` — not a bind, so `1 & (x => x + 1)` is accepted; and the SQL and
query vocabulary that the surface names lives in `prelude/std.cagara`, while
`prelude/core.cagara` holds only the lambda-calculus base and the general combinators. See
EFFECT-SYSTEM.md §4.6 and §8.]

### 9.4 Research priorities

1. **U-expression as IR**: do the SPJ + UNION + DISTINCT fragment first; validate the
   bag/duplicate laws; connect Cosette/QED.
2. **Fold layer**: `Group`/`NonEmpty`/`Fold1`/`Fold0`; aggregation laws + differencing.
3. **Order/comonad layer**: `Ord`/`Win`; paging/window semantics.
4. **3VL/NULL**: reference Guagliardo–Libkin; make Cagara's semantic boundary explicit.
5. **Type layer**: row/phase/dialect/refinement; free-monad normalisation.
6. **Mechanisation/equivalence**: Coq/NRC/U-semiring fragments; SMT/UDP; differencing.
7. **Recursion**: restricted fixpoint/stratified Datalog; open.
8. **provenance/cardinality**: optional, later.

---

## 10. Open questions (research agenda)

1. **U-semiring + folds**: how to incorporate arbitrary monoid folds/aggregation into
   U-expressions while keeping a decidable/provable equivalence fragment? What are the
   algebraic axioms of GROUP BY/HAVING?
2. **U-semiring + 3VL**: the joint semantics of multiplicity and SQL NULL; the NULL
   interaction of `DISTINCT`/`GROUP BY`/`IN`/`NOT IN`; equivalence.
3. **U-semiring + order/windows**: combining bag semantics with ordered presentation; the
   equivalence of window frames; the interaction of `ORDER BY` with `DISTINCT`/aggregation.
4. **Typed calculus**: type soundness (progress/preservation) of SQL-λ, the grade system,
   type preservation of free-monad normalisation.
5. **Mechanisation**: formalise SQL-λ + U-semiring + NRC in Coq/Lean; prove rewrite
   laws/compiler correctness; cross-validate with QED/Cosette.
6. **Complexity**: decidability of fragments with aggregation/order/window; the exact
   complexity of bag CQ; bounded equivalence/counterexample generation.
7. **Compiler correctness**: semantic preservation of SQL-λ → SQL; the one-SQL theorem;
   rejection or query shredding for dynamic/data-dependent queries.
8. **cardinality/provenance**: graded semirings, fan-out, aggregate provenance,
   incrementality (Datafun).
9. **Type correctness**: a refinement system for `NonEmpty`/`NonZero`/`Decimal`/`Nat`;
   correspondence with SQL engine constraints (CHECK/primary key); schema drift.
10. **Dialects/engines**: type-level dialect capabilities; formalising engine semantic
    differences (division by zero/overflow/NULL ordering/decimals); cross-engine
    equivalence.
11. **Surface/ergonomics**: types for comprehension/do; error messages; consistency with
    the Haskell mind model.
12. **Performance**: the blow-up of U-expression normalisation; e-graphs/equality
    saturation; cost models.

---

## 11. References

### Semantics / logic

1. **Codd, "A Relational Model of Data for Large Shared Data Banks"** (1970) — the
   relational model.
2. **Chandra & Merlin, "Optimal Implementation of Conjunctive Queries in
   Relational Data Bases"** (STOC 1977) — CQ containment under set semantics is NP-complete.
3. **Green et al., "Bag Equivalence of Bounded Symmetry-Degree Conjunctive Queries
   with Inequalities"** (AMW 2011) — CQ equivalence under bag semantics: decidable in
   PSPACE, graph-isomorphism-hard.
4. **Guagliardo & Libkin, "A Formal Semantics of SQL Queries, Its Validation,
   and Applications"** (PVLDB 11(1):27–39, 2017) — a formal semantics of real SQL
   (bag/NULL/name binding), validated experimentally.
5. **Chu et al., "Axiomatic Foundations and Algorithms for Deciding Semantic
   Equivalences of SQL Queries"** (PVLDB 11(10), 2018) — U-semiring/UDP.
   [PDF](https://www.vldb.org/pvldb/vol11/p1482-chu.pdf)
6. **Cosette** (Chu, Wang, Weikum, Suciu, CIDR 2017) — a SQL equivalence prover.
   [PDF](https://www.cidrdb.org/cidr2017/papers/p51-chu-cidr17.pdf)
7. **QED: A Powerful Query Equivalence Decider for SQL** (PVLDB 17, 2024) — a practical
   decider for U-semiring + SMT.
   [PDF](https://www.vldb.org/pvldb/vol17/p3602-wang.pdf)
8. **SQLSolver: Proving Query Equivalence Using Linear Integer Arithmetic**
   (SIGMOD 2024) — LIA equivalence proofs.
9. **SPES: A Symbolic Approach to Proving Query Equivalence Under Bag
   Semantics** (2020) — symbolic proofs under bag semantics.
10. **Green, Karvounarakis, Tannen, "Provenance Semirings"** (PODS 2007) —
    semiring semantics/provenance.

### Typed query calculi

11. **NRC / structural recursion**: the Buneman, Wong, Tannen line;
    "Structural Recursion as a Query Language", "Querying Nested Collections"
    (Wong's PhD thesis); the Coq formalisation of NRC.
12. **Grust, "Monad Comprehensions: A Versatile Representation for Queries"**
    (2004) — comprehension → SQL.
    [PDF](https://db.in.tum.de/~grust/files/monad-comprehensions.pdf)
13. **Cheney, Lindley, Wadler, "A Practical Theory of Language-Integrated
    Query"** (ICFP 2013) — quotation + normalization + one-SQL.
    [PDF](https://homepages.inf.ed.ac.uk/slindley/papers/practical-theory-of-linq.pdf)
14. **Links / Ferry / HaskellDB** — engineering precedents for typed SQL embedding.
    [Ferry](https://db.cs.uni-tuebingen.de/research/past-projects/ferry/)
15. **Uustalu & Vene, "The Essence of Dataflow Programming"** (2005) —
    comonad/windows.
16. **Orchard et al., graded monads; Petricek et al., coeffects** — grade/phase/cardinality.
17. **Liquid Haskell** — refinement types (`NonEmpty`/`NonZero`/`Nat`).
18. **Hughes, "Generalising Monads to Arrows"** (2000) — static shapes.
19. **Kiselyov et al., "Finally tagless"; Swierstra, "Data types à la carte"** —
    multiple interpreters/extensible ASTs.

### Recursion/fixpoint

20. **Abiteboul, Hull, Vianu, "Foundations of Databases"** (1995) —
    relational algebra, Datalog, fixpoints, complexity.
21. **Datafun** (Arntzenius & Krishnaswami, 2016) — incremental/monotone queries (optional).

### Category theory/semantics

22. **Spivak, "Functorial Data Migration"** (2012); **CQL** —
    a semantic reference for schema/lineage/migration (not as the sole foundation of SQL's
    logic).

---

## 12. One-sentence summary

> SQL's logic = **semiring-valued positive existential logic + unbounded summation +
> duplicate elimination + monoid folds + ordered/comonadic presentation +
> 3VL boundary + fixpoint**.
>
> U-semiring gives the algebraic logic of bags/duplicates/projection summation;
> NRC/structural recursion gives the pure-FP typed calculus of relations + aggregation;
> Guagliardo–Libkin gives the reference semantics for real SQL's NULL/name binding;
> comonad gives order/window; Datalog gives recursion; refinement/graded types give type
> correctness.
>
> Combining them into **SQL-λ**, and guaranteeing equivalence with U-expression normal
> forms + fold/comonad laws + SMT/differential testing, is the implementable path to
> "better expressing SQL's logic".
