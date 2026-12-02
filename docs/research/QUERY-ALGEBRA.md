# A purely functional SQL calculus: a more elegant theoretical spine

> Goal: while staying pure FP, find a set of **static semantics that can express SQL**; not all of
> SQL is required, only the ability to generate logically equivalent SQL. This document compares
> candidate theories, recommends an orthogonal decomposition, and shows how it maps back onto
> Cagara's current implementation.

---

## 0. TL;DR

There is no "one type system that elegantly covers all of SQL". SQL is a patchwork of four different
mathematical structures:

| layer | SQL | mathematical structure |
|---|---|---|
| relational layer | `FROM` / `WHERE` / `SELECT` / `JOIN` / `UNION ALL` | **semiring on bags (multisets) / monad comprehension** |
| grouping layer | `GROUP BY` + aggregates + `HAVING` | **quotient + semigroup/monoid fold** |
| presentation layer | `ORDER BY` / `LIMIT` / `OFFSET` / windows | **ordered structure + comonad** |
| nullability layer | `NULL` / three-valued logic | **option (`maybe`) + non-null predicates** |

Plus two cross-cutting dimensions:

- **grading**: phase (row / agg / win), and optionally "cardinality" (1:1 vs 1:N);
- **two levels/staging**: separate host parameters `Param a` from row expressions `Expr r a`.

The recommended spine in one sentence:

> **Cagara's core = a graded bag semiring (ringad) + semigroup/monoid folds +
> an ordered presentation comonad + option + a two-stage calculus; SQL is just one
> presentation of it.**

This spine is not a new invention; it assembles Grust's monad comprehensions, Gibbons' ringads,
Uustalu–Vene's comonads and Cheney–Lindley–Wadler's LID into one self-consistent whole. It is more
elegant than "an AST DSL for SQL" because **each layer has its own laws, the interfaces between
layers are few, and optimisation/normalisation/equivalence all become algebraic rewriting.**

---

## 1. Why "one monad to express SQL" is not enough

This is the easiest pit to fall into. Monad comprehensions (LINQ, Links, Ferry, Grust) do elegantly
cover the relational layer:

```text
{ e | x ← q, p }        -- SELECT / FROM / WHERE
q1 ⋈ q2                 -- JOIN（product + filter）
q1 ∪ q2                 -- UNION ALL（monoid +）
```

But three things in SQL **cannot be expressed by monad bind**:

1. **`GROUP BY` is not a bind.** `bind` continues the computation independently for each row;
   grouping instead has to **quotient the whole table by a key**, then fold each group. That is not a
   natural transformation but "quotient + fold". Pushing `sum` into the monad only yields ad-hoc
   rules (Cagara's current `agg` phase is exactly this symptom).
2. **`ORDER BY` / `LIMIT` break commutativity.** The bag monad is commutative (an important point,
   see below), the ordered-list monad is not; once order is introduced, "filter then sort" and "sort
   then filter" are no longer equivalent. Order must be **a layer in the type**, not implicit state.
3. **Window functions need a "neighbourhood".** `lag`/`running sum`/`rank` look at the rows before and
   after the current one; this is not "bind independently for each row" but the **comonad**'s
   `duplicate` (turning each position into its own neighbourhood).

So the right question is not "which type system can express SQL" but "**into which mature structures
can SQL be orthogonally decomposed, and what are their interface laws**".

---

## 2. Comparison of candidate theories

| theory | SQL layers covered | representative work | elegant point | limitation | fit for Cagara |
|---|---|---|---|---|---|
| relational algebra / relational calculus | relational layer | Codd; nested relational calculus | cleanest semantics; the SPJ fragment has classical equivalence results | no aggregation, no order | foundational, must keep |
| Monad comprehension / ringad | relational layer | Wadler/Trinder; Grust; Gibbons "Comprehending Ringads"; LINQ/Links | one comprehension covers select/from/where/join/unionAll; the semiring laws optimise directly | says nothing about group/order | **high**, almost off the shelf |
| semigroup/monoid fold (`foldMap`) | grouping layer | Grust; foldMap folklore | `sum`/`count`/`avg`/`min`/`max` are all homomorphisms; "non-empty group" vs "possibly empty" can be distinguished | needs a group structure | **high**, directly removes the coalesce tax |
| comonad | presentation layer / windows | Uustalu–Vene "The Essence of Dataflow Programming" | window = `duplicate` + `extract`; running/rank/lag get one semantics | much research, little engineering | medium-high (window layer) |
| grading / coeffect types | phase, cardinality | Petricek/Orchard's coeffects; Orchard's graded monads | turns "only in agg/win" from a syntactic rule into grade multiplication; can track 1:1/1:N | implementation cost; cardinality needs schema keys | medium (phase can come first) |
| refinement / light dependent types | schema, non-null, decimal, limit | Liquid Haskell; Ur/Web's typed SQL | `NonEmpty` → aggregates non-null; `limit ≥ 0`; `Decimal p s` | full dependent types are hard to implement/use | medium (light refinement suffices) |
| two-stage / quotation (LID) | parameters, a single SQL | Cheney–Lindley–Wadler, ICFP'13; Links/Ferry | separates parameters from row expressions; the one-SQL theorem; injection-safe | needs a quotation core | **high**, directly fixes Cagara's parameter bugs |
| categorical databases / functorial data migration | schema, migration | Spivak; CQL | schema = category, query = Kan extension, extremely compositional | weak on aggregation/order; too heavy | low (semantic reference, not surface) |
| Arrow / applicative | a query's static shape | Hughes; Ferry | prevents "query structure depends on data" (which SQL cannot express) | heavy syntax | medium (constraint, not surface) |
| Datalog / fixed point | recursion | — | recursive queries | limited SQL support | low (future) |

**Conclusion:** do not look for "one"; choose a set of orthogonal structures. The recommended spine
follows.

---

## 3. The recommended calculus: one semantic spine

### 3.1 Relational layer: the bag ringad

```text
Rel a                     -- a finite multiset (bag) of a, not a list, not a set
0      : Rel a                              -- empty
return : a -> Rel a                          -- singleton
(+)    : Rel a -> Rel a -> Rel a             -- UNION ALL
(×)    : Rel a -> Rel b -> Rel (a, b)        -- cartesian product / the basis of join
bind   : Rel a -> (a -> Rel b) -> Rel b     -- monad bind (the basis of comprehension)
```

This is not an arbitrary choice: `Rel` is simultaneously a **monad** and a **commutative semiring**
(a "ringad"):

- monad laws: `return x >>= f = f x`, associativity, `q >>= return = q`;
- semiring laws: `0` is the unit of `+`, `+` is commutative/associative; `×` distributes over `+`;
- `bind` distributes over `+` (the `UNION ALL` semantics of a comprehension).

**Why a bag rather than a list/set:**

- SQL is bag semantics (`CORE.md` already gets this right); a list would make order part of the
  meaning, a set would lose duplicates.
- the bag monad is **commutative** (for the same bag, whether you expand `f` or `g` first, the
  resulting multiset is the same; multiset addition is commutative), which is exactly where the
  legitimacy of reordering join/union comes from; the list monad is not commutative, so once
  `ORDER BY` enters, no arbitrary reordering is allowed — which explains why "order" must be a layer
  of its own.
- the ringad laws make fusion, pushdown and reordering of `filter`/`select`/`join`/`unionAll`
  **proved equations** rather than "looks equivalent".

Derived operators:

```text
filter : (a -> Bool) -> Rel a -> Rel a
map    : (a -> b) -> Rel a -> Rel b
join   : Rel a -> Rel b -> (a -> b -> Bool) -> Rel (a, b)   -- filter after ×
distinct : Rel a -> Rel a                                  -- quotient to a set (not a homomorphism)
```

> Note: `distinct` is not a semiring homomorphism; like `UNION`/`INTERSECT`/`EXCEPT` it belongs to
> the "set quotient" layer, gets laws of its own (idempotence,
> `distinct(distinct q)=distinct q`), and should not be forced into the ringad.

### 3.2 Grouping layer: Group + Fold1 / Fold0

```text
Group k a = k ↦ NonEmpty (Rel a)          -- every group is non-empty (a fact of SQL)
groupBy : (a -> k) -> Rel a -> Rel (k, Group k a)

-- semigroup fold: non-empty input → non-empty result (no NULL)
fold1 : Semigroup m => (a -> m) -> Group k a -> m

-- monoid fold: input may be empty → SQL's NULL is represented by Maybe
fold0 : Monoid m => (a -> m) -> Rel a -> Maybe m
```

The key point: **a group's non-emptiness is type information, not a runtime guess.** Hence:

```text
sum   : Fold1 Int      -- non-empty group → non-null int, no coalesce needed
avg   : Fold1 (Int,Int) → Int  -- the (sum,count) semigroup; count>0, so non-null
count : Rel a -> Int   -- 0 is the unit; SQL COUNT of the empty set is 0, not NULL
min/max : Fold1 a      -- non-empty group → non-null
```

Whereas a frame of a window **may be empty** (e.g. `ROWS BETWEEN 1 FOLLOWING AND 1 FOLLOWING` on the
last row), so:

```text
sumOver : Fold0 (Maybe Int)   -- empty frame → NULL
avgOver : Fold0 (Maybe (Int,Int))
```

This turns Cagara's biggest everyday noise (`coalesce 0.0 (sum .amount)`) into **a necessary
consequence of a typing rule**: `sum` inside `agg` is non-null, and only `sumOver`/an empty frame
needs a `maybe`. Likewise `avg` is implemented with the `(sum,count)` semigroup, and a non-empty group
is non-empty for free.

Rewriting SQL semantics with these rules:

```text
agg key f q = map (second (fold1 f)) (groupBy key q)
having p q  = filter p q          -- q : Rel (k, m); the SQL shape may be HAVING or a derived table
```

`GROUP BY`'s "quotient" and aggregation's "fold" are split into two independently optimisable steps:
the order of `groupBy` and `filter`, the fusion of `agg` and `where` (when the key is unchanged), and
the distinction between `HAVING` and `WHERE`, all become rewrites of these two operators.

**Optional:** if the input column is itself `maybe`, take the target monoid to be `Maybe m`, and
`fold1` skips `Nothing` automatically (SQL aggregates skip NULL); all `Nothing` gives `Nothing`. This
agrees exactly with Cagara's `sumMaybe` semantics, but no longer needs two sets of function names:
`sum`'s target type is inferred from whether the input is nullable.

### 3.3 Presentation layer: Ordered + the window comonad

```text
Ordered a                       -- an ordered sequence carrying a sort witness (not a Rel)
order : (a -> key) -> Rel a -> Ordered a
page  : Nat -> Nat -> Ordered a -> Ordered a    -- skip, take

-- windows: an ordered partition + a frame
Win a
duplicate : Win a -> Win (Win a)  -- each position → its frame
extract   : Win a -> a            -- the current row
lag/lead  : ...                   -- extract ∘ shift
sumOver   : fold over duplicate   -- running / framed
rowNumber : position (an indexed comonad, or an explicit position)
```

Why windows are a comonad rather than a monad: a window function does not "produce new rows
independently for each row" but "**the current row's value depends on the neighbourhood it sits in**".
The comonad's `duplicate` hands the "neighbourhood" over as a value; `extract` takes the current row.
`lag`/`lead`/running sum/rank are all morphisms on this structure. This is also why windows cannot
nest: the comonad's `duplicate` raises the level by one, while SQL's windows can appear only at one
fixed "presentation layer".

`Ordered` also happens to solve Cagara's pagination semantics:

- `page skip take` on `Ordered` is a **single operator**, and SQL directly emits `LIMIT take OFFSET skip`;
- there is no two-stage combination "limit then offset", so "take 20 rows then skip 20 = empty" cannot
  arise;
- `order` returns `Ordered` and `page` accepts only `Ordered`: paging without sorting is a type error,
  which in SQL too is semantically undefined (unstable order).

### 3.4 Nullability layer: Maybe + non-null predicates

Cagara's current `maybe` direction is right; do not replace it with full three-valued logic:

```text
Maybe a            -- NULL at the value level
-- predicates / join keys: non-null (or an explicit eqMaybe)
eqMaybe : Maybe a -> Maybe a -> Bool
```

The awkward part of SQL's three-valued logic is that `NULL = NULL` is unknown; Cagara's approach
(predicates must be non-null, `eqMaybe` is explicit) confines 3VL to one boundary, and that is an
**advantage**; keep it. In this calculus `Maybe` is just the option monad; an aggregate's target
monoid can be `Maybe m`, which exactly expresses "skip NULLs, all-empty is NULL".

### 3.5 Grading: phase and cardinality

Today Cagara's `expr` / `agg` / `win` are three syntactic categories, with the composition table
hand-written in `rules.rs`. The more elegant approach is **a single grade**:

```text
data Grade = Row | Agg | Win
Expr g r a                     -- g is the grade
-- application/composition: g ⊗ h
-- Row ⊗ Row = Row, Row ⊗ Agg = Agg, Agg ⊗ Agg = ⊥,
-- Agg ⊗ Win = ⊥, Win ⊗ Win = ⊥, ...
```

`Agg ⊗ Agg = ⊥` is "aggregates cannot nest", `Win ⊗ Win = ⊥` is "windows cannot nest", and
`Agg ⊗ Win = ⊥` is "a window cannot go into an agg". **One multiplication table replaces a set of
ad-hoc rules**, and a new stage only has to declare its grade.

An optional second grade: **cardinality (multiplicity)**.

```text
data Card = One | Many          -- 1:1 / 1:N
Rel^c a
join_one  : Rel^1 a -> ...      -- the right table has at most one row per key
join_many : Rel^ω a -> ...      -- the right table has many rows per key
-- multiplication: 1·ω = ω, ω·ω = ω; an aggregate folds ω into 1
```

This needs the schema to declare **primary key / join key** (Cagara today has only row types). The
payoff is statically finding "a one-to-many join followed by an aggregate by the left table's key,
which double-counts" — something SQL itself lacks and Malloy guarantees by hand with
`join_one`/`join_many` + `primary_key`. This one is a "nice extra" and can come later.

### 3.6 Two levels/staging: separating Param from Expr

Cagara's two present parameter bugs (a parameter invisible after a projection; the same lambda
parameter appearing on both sides of a join and one side lost) are essentially **mixing host
parameters and row expressions in one type**, patched up by HM's free variables. The right theory is
LID's two-level structure:

```text
Param a        -- a host/compile-time value: int, string, date, even Rel
Expr r a       -- a row expression
Code (Expr r a) -- quotation; anti-quotation inserts a Param
```

- `p` in a function `f : Param Int -> Rel r -> Rel r` is a **host value**, substituted during
  normalisation, and is never treated as an `expr r a` to be unified with a row;
- quotation + anti-quotation make parameters typed holes, and after normalisation there is still only
  one SQL (Cheney–Lindley–Wadler's "one SQL" theorem);
- it also solves SQL injection and the parameter semantics of `sql` templates.

Cagara already has typed holes in `sql` templates and a normalizer; adding the `Param` layer is not a
rewrite but replacing the current "free type variables + implicit polymorphism" with explicit staging.

### 3.7 Light refinement (optional but very worthwhile)

Full dependent types are not needed; only three refinements on **built-in types**:

```text
NonEmpty (Rel a)      -- a group / window partition
NonNegative Nat       -- limit / offset / page
Decimal p s           -- money precision
```

Deciding them needs only simple linear arithmetic/constructors. Payoff:

- `NonEmpty` makes `fold1`'s "non-empty group" hold in the type (see 3.2);
- `limit (-1)` is a compile error outright;
- `Decimal 18 2` cannot be silently mixed with `float`, fixing the `toDecimal` P1.

---

## 4. Equivalence and "generating logically equivalent SQL"

"Logical equivalence" cannot rest on intuition; it needs three things:

### 4.1 A semantic domain

`⟦q⟧` is a bag (or an `Ordered` sequence, or a `Maybe` value). Equivalence:

- relational layer: bag equality (multiset equality, ignoring order);
- grouping layer: bag equality by key;
- presentation layer: sequence equality (order-sensitive); `ORDER BY` equivalence must include
  stability;
- nullability layer: equality of `Maybe` + SQL's NULL semantics (aggregates skip, `GROUP BY` treats
  NULL as one group).

### 4.2 A set of laws (the optimiser's rewrite rules)

Relational layer (ringad + monad):

```text
q + 0 = q                 q1 + q2 = q2 + q1          (q1+q2)+q3 = ...
q × 1 ≅ q                 (q1+q2) × q3 = q1×q3 + q2×q3
filter p (q1+q2) = filter p q1 + filter p q2
map f (q1+q2) = map f q1 + map f q2
filter p (map f q) = map f (filter (p ∘ f) q)   -- when p is a predicate on values
```

Grouping layer (fold homomorphisms):

```text
fold1 f (map g q) = fold1 (f ∘ g) q
groupBy k (filter p q) = regroup (map (second (filter p)) (groupBy k q))
-- regroup: drop the groups that filtering emptied, then rewrap the inner layer as a Group
agg k f (filter (p ∘ k) q) = filter (p ∘ fst) (agg k f q)        -- when filtering by key only
having p (agg k f q) is equivalent to a where after the agg
```

Presentation layer (list laws):

```text
page s t (order k q) = ...
page s1 t1 (page s2 t2 q) = page (s1+s2) ...   -- the composition law needs care; fix the take/drop order
sort k (sort k q) = sort k q
```

Window layer: the comonad laws (`extract ∘ duplicate = id` etc.) and frame composition laws.

### 4.3 Normalisation + SQL shape selection

Normalise the typed core to a **canonical form**:

```text
Ordered ( page ( project ( filter ( join tables ) ) ) )
-- the grouping is the only fold node in the canonical form; HAVING is a filter after the fold
```

SQL's "shape" (HAVING vs derived table, CTE vs inline, join order) is **presentation**, not
semantics: the same canonical form can have several equivalent SQLs. Choose the shape with
cost/heuristics, and equivalence is guaranteed by the laws of 4.2. This is exactly the `Rel -> Rel`
pass that Cagara's `PLAN.md` wants.

Because the laws of 4.2 are all **equations**, e-graphs / equality saturation (Rust's `egg`) can
search the space of equivalent shapes instead of hand-writing rewrite rules one by one; that fits the
"algebraic rewriting" positioning better than the current `--optimize` (a nearly idle sqlglot pass).

### 4.4 Verify, rather than promise

- **reference interpreter**: write a small bag-semantics interpreter in Rust (a few hundred lines) and
  do random-data differential testing on queries before/after normalisation (property-based testing).
- **engine differential**: SQLite/DuckDB (already there) run two SQL shapes of the same query; add
  Postgres/MySQL containers to cover dialects.
- **Cosette / QED**: do SQL-level equivalence proofs (bag semantics) for **selected rewrite rules**,
  in CI rather than at run time; it is good at the SPJ / UNION fragment and has limited support for
  aggregation and full SQL.
- **state the scope**: full-SQL equivalence is undecidable; the promised scope is the normalisable
  fragment "SPJ + UNION ALL + GROUP BY/agg + ORDER/LIMIT + windows". Recursive CTEs, arbitrary
  correlated subqueries and DDL/DML are not in the "equivalence guarantee" and go through the `sql`
  escape hatch.

---

## 5. Mapping back to Cagara: what exists, what must change

### 5.1 What already exists (do not rewrite)

| existing design | its place in the new spine |
|---|---|
| `query r` / row types / row polymorphism | the row type of `Rel r`; schema |
| `maybe` + non-null predicates | option + a boundary 3VL; keep |
| phase (`expr/agg/win`) | the seed of Grade; keep the semantics, change the expression |
| normalizer + arena + erasure | initial algebra + normalisation; it is the calculus's implementation |
| `sql` templates + signatures | typed holes; escape hatch |
| bag semantics (`CORE.md`) | the semantic basis of the ringad |

### 5.2 What must change (ordered by payoff)

1. **`agg` uses `Group + Fold1`, and `sum` returns non-null on a non-empty group** (S–M).
   Directly removes the `coalesce`s from reports; `avg` uses `(sum,count)`.
2. **`order` introduces `Ordered`, and `limit`/`offset` merge into `page`** (S–M).
   Fixes pagination always being empty; also makes "paging without sorting" a type error.
3. **phase becomes a grade multiplication table** (M).
   The composition rules in `rules.rs` converge into one table; new stages are safer.
4. **parameters become two-level** (M–L).
   Separate `Param a` from `Expr r a`; fix "a parameter invisible after a projection" and "the same
   parameter joined twice loses one side", the two bugs that shaped the whole real project.
5. **`Rel -> Rel` canonical form + shape pass** (M–L).
   HAVING, derived-table merging, CTEs and join order all move out of `lower.rs` into algebraic
   rewriting.
6. **light refinement** (S–M): `NonEmpty`, `limit >= 0`, `Decimal p s`.
7. **optional: `key` declarations + a cardinality grade** (L).
   Static fan-out prevention; needs primary key/join key in the schema.

### 5.3 A small type sketch (Cagara style)

```cagara
-- relational layer (internal type; the user never writes a monad)
Rel r
empty    : Rel r
unionAll : Rel r -> Rel r -> Rel r
select   : (r -> s) -> Rel r -> Rel s
where    : (r -> bool) -> Rel r -> Rel r        -- bool is non-empty
join     : Rel r -> Rel s -> (r -> s -> bool) -> Rel (r × s)

-- grouping layer
groupBy : (r -> k) -> Rel r -> Rel (k, Group r)
sum     : Fold1 int
count   : Fold0 int                              -- 0 on an empty set
avg     : Fold1 (int × int) --> int              -- internal

-- presentation layer
order   : (r -> key) -> Rel r -> Ordered r
page    : Nat -> Nat -> Ordered r -> Ordered r
win     : ... -> Ordered r -> Win r

-- parameter layer
Param a
```

The user surface stays `where/select/agg/order/page`; the changes are mainly in the internal types
and rules.

---

## 6. The minimal validation experiments (do them in this order)

1. **Fold experiment**: introduce `Group`/`NonEmpty`/`Fold1`/`Fold0` in `ir.rs`; make `agg`'s
   `sum`/`avg`/`min`/`max` return non-null on a non-empty group; run the 104 `coalesce` sites in
   `res/icmidle/src` and see how many can be deleted. This step does not change user syntax.
2. **Ordered experiment**: introduce `Ordered`, change `limit`/`offset` into `page`; fix the
   documentation examples, add a type test ("cannot page without sorting").
3. **Grade experiment**: turn the phase composition in `crates/cagara-hir/src/rules.rs` into a grade
   multiplication table; protect it with the existing 547 tests.
4. **Staging experiment** (hardest, biggest payoff): make parameters `Param`, write the two failing
   cases from `res/icmidle` as regressions (minimal versions of bugC/bugD), and confirm the fix.
5. **Optional**: `key` declarations + a cardinality grade; Cosette/QED rule tests.

---

## 7. Routes not recommended

- **full dependent types**: `Rel`'s row types + light refinement are enough; Pi types would make the
  surface hard to use, blow up the Rust implementation cost, and would not automatically bring SQL
  equivalence.
- **making CQL/categorical databases the surface**: schema as category and query as Kan extension is
  beautiful, but aggregation/order/windows are awkward in a categorical language; it suits
  **semantics/lineage**, not what an analyst writes daily.
- **trying set semantics**: SQL is bag; set semantics loses `UNION ALL` and aggregate duplicate
  counting.
- **treating ORDER BY as a relational operator**: order is a presentation-layer effect and must be
  typed explicitly; otherwise `limit`/`offset` bugs return in another form.
- **exposing monad/type classes to users**: make `Rel`/`Fold1`/`Fold0` internal structures, and let
  users write only `agg { total = sum .x }`; keep Cagara's positioning of "no user types/classes".
- **promising full-SQL equivalence**: impossible; an explicit fragment + differential tests + an
  escape hatch is more reliable than "everything can be proved".
- **switching the host language for theory** (a deep embedding in Haskell/Lean/Agda): Haskell's GADTs +
  free monads can express the same calculus, and Lean/Coq can verify the laws; but that does not solve
  the schema/toolchain/everyday-writing problems and loses Cagara's SQL generation and editor
  ecosystem. Theory should provide the **internal semantics and rewrite rules**, not replace the
  product.

---

## 8. References

Design and theory (ordered by importance to this proposal):

1. **Grust, "Monad Comprehensions: A Versatile Representation for Queries"**
   (in *The Functional Approach to Data Management*, Springer 2004) —
   comprehension → SQL, the direct theoretical source for the relational layer and query optimiser.
   [PDF](https://db.in.tum.de/~grust/files/monad-comprehensions.pdf)
2. **Cheney, Lindley, Wadler, "A Practical Theory of Language-Integrated Query"**
   (ICFP 2013) — quotation + normalization + the one-SQL theorem; the theory of the parameter/staging
   layer.
   [PDF](https://homepages.inf.ed.ac.uk/slindley/papers/practical-theory-of-linq.pdf)
3. **Gibbons, "Comprehending Ringads"** (LNCS 9600, 2016) —
   the semiring structure (0/1/+/×) of the collection monad and the comprehension laws; the algebraic
   skeleton of the relational layer.
4. **Ferry** (Grust et al., SIGMOD 2009) — database-supported program execution;
   the engineering practice of arrows/static query shapes.
   [ACM](https://dl.acm.org/doi/10.1145/1559845.1559982) ·
   [project page](https://db.cs.uni-tuebingen.de/research/past-projects/ferry/)
5. **Links** (Cooper, Lindley, Wadler, Yallop, 2006) — comprehension/query compilation in a tierless
   language; combined with the Ferry backend.
6. **Uustalu, Vene, "The Essence of Dataflow Programming"** (2005) —
   comonads for dataflow/neighbourhood computation; the theoretical tool for the window layer.
7. **Petricek, Orchard, Mycroft, "Coeffects"** (2013); **Orchard et al.,
   graded monads** — grading/context-dependent types; the basis for phase and cardinality grades.
8. **Spivak, "Functorial Data Migration"** (2012); **CQL** — categorical databases;
   a semantic reference for schema/lineage/migration, not a surface.
9. **Chu, Wang, Weikum, Piskac, "Cosette: An Automated Prover for SQL"**
   (CIDR 2017) — SQL equivalence proofs/counterexamples; for CI on selected rewrite rules.
   [PDF](https://www.cidrdb.org/cidr2017/papers/p51-chu-cidr17.pdf) ·
   [GitHub](https://github.com/uwdb/Cosette)
10. **Malloy** ([malloydata.dev](https://www.malloydata.dev/)) and
    **PRQL** ([prql-lang.org](https://prql-lang.org/)) — engineering comparisons:
    schema/cardinality/join models and the surface design of named transforms.

---

## 9. In one sentence

> Chasing "one type system to express SQL" leads to ad-hoc rules;
> chasing "**a set of orthogonal structures + their laws + one canonical form**" is the only way to
> get elegance and implementability at once.
>
> For Cagara, the three most worthwhile steps are:
> **① free aggregation from `maybe` with `Group`/`Fold1`;
> ② turn order from implicit state into a type with `Ordered`/`page`;
> ③ separate parameters from row expressions with the two levels `Param`/`Expr`.**
> None of the three needs a rewrite of the core, yet together they put "everyday SQL spelling" and
> "equivalence" back on track.
