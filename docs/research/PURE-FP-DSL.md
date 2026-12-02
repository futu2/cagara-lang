# A pure functional SQL DSL for the Haskell mind model

> Goal: not to give analysts a SQL dialect, but to make Cagara a **total, lawful,
> deep-embedded Haskell-style DSL**: queries are pure values, composition comes from
> type classes and laws, illegal states are unrepresentable in the types, and
> "type correctness eliminates run-time errors" is maximised.
>
> This is a **course correction** to the previous round of review: that round gave
> complexity-reduction advice from the standpoint of "the analyst's day job"
> (delete symbols, turn `select`/`update` into SQL style). Under this goal the priority
> of that advice inverts: not "more like SQL", but "more like a Haskell library with laws".

---

## 0. The three pillars

| pillar | what it is | what it solves |
|---|---|---|
| **Representation** | initial algebra / free monad (`Free QueryF`) + a `cata` interpreter | a query is a composable syntactic value; SQL is only an interpreter; normalisation = a natural transformation |
| **Algebra** | the bag ringad (monad + semiring), `Group`/`foldMap`, `Ordered`/comonad, `Maybe` | composition laws (monad/semiring/fold/comonad) + the correct semantics of aggregation/order/null |
| **Types** | `DataKinds`-style row/symbol/type family + GADT phase + type classes + refinement/`NonEmpty`/`NonZero`/`Decimal`/`Nat` + `newtype`/ADT | illegal states unrepresentable; partial functions become `Maybe`/`NonEmpty`; schema/dialect/cardinality/phase all enter the types |

In one sentence:

> **Cagara should be "a total free monad over a bag algebra carrying a type-level
> schema and grade", and SQL is one fold/interpreter of it.**

How this differs from "wrapping SQL in an AST DSL": every composition step is a
**lawful morphism**, and every class of run-time error corresponds to a **type
constructor**, not to a run-time check.

---

## 1. Why the Haskell mind model is not "dependent types"

What Haskell programmers are familiar with is not Agda's Pi types but:

- `Monad`/`Applicative`/`Functor`/`Foldable`/`Semigroup`/`Monoid`/`Comonad`;
- `DataKinds`, `GADTs`, `TypeFamilies`, `KnownSymbol`, `HasField`, `row-types`;
- `newtype` + `deriving`, ADT + pattern matching, type classes + laws;
- `Free`/`Fix`/`cata`, `Data types à la carte`, tagless final;
- `Arrow`/`Category` as the composition abstraction for "static shape" (Hughes);
- checking laws with QuickCheck/proptest; checking "illegal states are unrepresentable"
  with compile-failure tests.

So to be "more Haskell" one should take the line **GADT + type families + type classes +
laws + free monad**, not full dependent types/CQL/category-theoretic databases. Full
dependent types make the surface hard to use, make the Rust implementation's cost explode,
and do not automatically bring SQL semantic correctness.

Another important fact: **Haskell itself does not eliminate run-time errors** — `head []`,
`fromJust Nothing`, `undefined`, `Int` overflow, `error`, exceptions and `unsafePerformIO`
are all run-time bombs. Since the goal is "type correctness eliminates run-time errors",
Cagara should be a **total Haskell**:

- no `undefined`/`error`/exceptions;
- partial functions return `Maybe`/`Either` or are narrowed to `NonEmpty`/`NonZero`;
- arithmetic does not silently overflow/truncate; `Decimal` does not silently degrade to float;
- normalisation has a termination measure/fuel;
- no implicit coercion; `Maybe`/`Either` are explicit.

This is stricter than Haskell, but it keeps Haskell's abstraction and compositional style.

---

## 2. Representation: free monad / initial algebra

### 2.1 A query is syntax, not execution

```cagara-fragment
data QueryF r a
  = Table   (Table r)
  | Empty
  | Union   (Query r) (Query r)
  | Filter  (Expr Bool) (Query r)
  | Map     (Expr r -> Expr s) (Query r)
  | Join    (Query r) (Query s) (Expr r -> Expr s -> Expr Bool)
  | GroupBy (Expr r -> Expr k) (Query r)
  | FoldMap (Expr a -> Expr m) ...
  | Order   ...
  | Take    ...
  | Pure    a

data Query a = Free QueryF a      -- or Fix QueryF
```

`Query`'s `Functor`/`Applicative`/`Monad` instances are the composition API:

- `pure` = a singleton row;
- `>>=` = splice queries together (in SQL usually a join or a subquery);
- `empty`/`<|>` = `UNION ALL`/`MonadPlus`;
- `filter`/`guard` = `WHERE`;
- `fmap` = projection;
- `groupBy`/`foldMap` = grouped aggregation (a separate layer, see §3.2).

`>>=` itself only **constructs syntax**; the actual SQL is decided by normalisation. That
way one can write `do`-notation and still guarantee "one SQL" (LID's one-SQL theorem).

[Superseded: `Query` is not a monad in the implementation and has no bind, so `>>=` is not
the composition API. `&` is function application (`x & f = f x`), and two queries are
combined by a join or a set operation. See EFFECT-SYSTEM.md §4.6.]

### 2.2 Normalisation = a natural transformation, the backend = `cata`

```cagara-fragment
normalize :: Query a -> Query a
toSQL     :: Query a -> SQL d     -- cata over QueryF
evalBag   :: Query a -> Bag a     -- reference semantics (for tests/proofs)
toDoc     :: Query a -> Doc
```

- `normalize` rewrites using **laws** only (see §4), preserving type and semantics;
- `toSQL` is an algebra, and `cata QueryF` is the interpretation;
- any new backend (DuckDB/Postgres/JSON/lineage) is another algebra;
- `evalBag` is the reference semantics, used for property-based differential testing;
- `--optimize` no longer depends on sqlglot's black box but on "algebraic rewriting + choosing the shape by cost".

### 2.3 Why a free monad, and not an arbitrary `Monad`/`IO`

- an arbitrary `Monad`'s `>>=` may choose a different query/table according to the **row
  data**, and that cannot necessarily be compiled into one statement in SQL (query
  shredding/multiple statements);
- a free monad records `>>=` as syntax, so normalisation can:
  - fuse whatever can fuse into SQL (join/filter/pushdown);
  - generate `CASE` when the branches have the same row type;
  - report a compile-time error for what cannot be decided statically (rather than
    generating N SQL statements or failing at run time);
- this is equivalent to LINQ's expression tree / Ferry's arrow / LID's quotation, but
  expressing it with Haskell's `Free` is the most natural.

**The Arrow/Applicative trade-off:** if one wants to forbid "data-dependent query
structure" at the type level, one can restrict the user surface to `Applicative`/`Arrow`
(`arr`, `>>>`, `first`, `fanout`) and still use a free monad + normalisation internally.
In the Haskell mind model both hold: `Arrow` buys staticity, `Monad` buys expressiveness;
SQL needs staticity, so the **surface leans Applicative/Arrow and the interior is a free
monad**.

---

## 3. Algebra: turning each layer of SQL into a Haskell structure

### 3.1 The relational layer: the bag ringad

```cagara-fragment
newtype Rel r = Rel (Bag r)
-- Functor, Applicative, Monad, MonadPlus, Alternative
-- Semigroup/Monoid  : unionAll (<>) / empty
-- Semiring          : 0 = empty, 1 = singleton, + = unionAll, * = cartesian
```

- `Rel` is a **bag** (not a list/set); `Monad` gives comprehension/`do`;
- `Semigroup`/`Monoid` give `UNION ALL`;
- the semiring gives `JOIN`, the distributive law and the rearrangement law;
- `do { x <- q1; y <- q2; guard p; pure e }` = SQL's
  `FROM q1, q2 WHERE p SELECT e`; this is the query notation Haskell programmers know best.

### 3.2 The grouping layer: `Map` + `NonEmpty` + `foldMap`

```cagara-fragment
type Group k a = Map k (NonEmpty a)          -- the group is non-empty; this is a fact about SQL
groupBy :: Ord k => (a -> k) -> Rel a -> Group k a
  -- implementation: foldMap (\a -> singleton (k a) (a :| []))

foldMap1 :: Semigroup m => (a -> m) -> NonEmpty a -> m
foldMap0 :: Monoid m    => (a -> m) -> Rel a -> Maybe m
```

- `sum`/`avg`/`min`/`max` are **`Semigroup` folds**: a non-empty group → a non-empty
  result, so no `coalesce 0.0 (sum .amount)` is needed;
- `count` is a `Monoid` fold into `Int` (0 is the unit);
- a window frame may be empty → `foldMap0` returns `Maybe`;
- `avg` uses the `(sum, count)` semigroup, and a non-empty group is naturally non-empty;
- `GROUP BY` + `HAVING` = `groupBy` + `foldMap` + `filter`, with no special stage.

This layer is the composition of **`Foldable`/`Semigroup`/`Monoid`**, not a monad bind;
this also explains why the slogan "SQL is a monad" breaks down at `GROUP BY`.

### 3.3 The presentation layer: `Ordered` + comonad

```cagara-fragment
newtype Ordered a = Ordered [a]              -- carries a sorting witness; empty results allowed
sortOn :: Ord k => (a -> k) -> Rel a -> Ordered a
take   :: Int -> Ordered a -> Ordered a
drop   :: Int -> Ordered a -> Ordered a
```

- `ORDER BY`/`LIMIT`/`OFFSET` are list operations on `Ordered`;
- `limit`/`offset` compose into a single `page skip take` (avoiding the "take 20 and then
  skip 20 = empty" trap);
- **without `Ordered` there is no `take`**: unsorted pagination is a type error (in SQL the
  order is unstable anyway);
- window functions are a **comonad** over `Ordered`/partition structures:
  `duplicate :: Win a -> Win (Win a)` (each position → its frame),
  `extract :: Win a -> a` (the current row); `lag/lead/running sum/rank` are all
  morphisms of `extend`/`duplicate`; that windows cannot nest is a hierarchy fact about
  `duplicate`.

### 3.4 The nullability layer: `Maybe` + non-empty predicates

- `Maybe` corresponds to SQL NULL; `Functor`/`Applicative`/`Monad` as usual;
- **a predicate demands `Bool` (non-null)**, and `Maybe Bool` can only be degraded
  explicitly through `whereTrue`/`isTrue`; 3VL is confined to the boundary instead of
  spreading through the whole language;
- when an aggregate's target monoid is `Maybe m`, `Nothing` is skipped automatically (SQL
  aggregates skip NULL); all `Nothing` gives `Nothing`, consistent with `sumMaybe`;
- the nullable key of a `GROUP BY` uses `Maybe k`'s `Ord` (NULL is one group), but **do not
  inherit Haskell `Maybe`'s `Ord` (Nothing is least)**; use explicit
  `NullsFirst`/`NullsLast` types; SQL's NULL ordering is configurable.

---

## 4. The type system: DataKinds/GADTs/type families style

### 4.1 Type-level row / schema

Cagara already has row types and `keyMap`/`removeKey`/`merge`/`mapValue`; making it
Haskell is a matter of promoting them from "a reducer inside the checker" to **type-level
functions**:

```cagara-fragment
type family Merge (r :: Row) (s :: Row) :: Row
  -- on a conflict, TypeError "duplicate label"
type family Remove (l :: Symbol) (r :: Row) :: Row
type family KeyMap (m :: Mapper) (r :: Row) :: Row
type family MapValue (w :: Wrapper) (r :: Row) :: Row
type family Disjoint (r :: Row) (s :: Row) :: Constraint
```

The gains:

- a same-named column in a join is no longer the silent "the left wins" behaviour but a
  **type error** from `Disjoint`/`Merge`;
- the row equalities of `select`/`update`/`omit`/`prefix` are in the types; the error
  message is "row conflict", not a missing column at run time;
- `Table`'s schema is a type-level row produced by the schema generator; a `table` value
  carries `Table schema`; column names are `KnownSymbol`, not run-time strings;
- `.field` access is `HasField`/`row-types` style; the two sides of a join use qualified
  labels (`L "u" r` / `L "m" s`) or `Qualified` rows, and the output is an explicit `Merge`;
- schema drift: the `Table` type is generated from the DB/DDL, and `check --schema`
  compares at compile time; a hand-written "assertion-style schema" cannot eliminate
  drift, only type-level generation can.

[Superseded: `Disjoint` no longer exists, and a same-named column in a join is not a type
error — a join's output is `joinOverlay`, which keeps both columns and renames the
right-hand one `right_<name>`. `Remove`, `KeyMap` and `MapValue` as named here do not exist
either; the row vocabulary is `keyMap`, `removeKey`, `mapValue`, `merge` and `joinOverlay`,
where `merge ?r ?s` is the row former that types `update`. See EFFECT-SYSTEM.md §7.1.]

### 4.2 Phase → GADT / grade

```cagara-fragment
data Phase = Row | Agg | Win | Invalid      -- Invalid arises from a Combine with no equation
data Expr (p :: Phase) r a where
  Column :: HasField l r a => Expr 'Row r a
  Sum    :: Expr 'Row r Int -> Expr 'Agg r (Maybe Int)
  ...
type family Combine (p :: Phase) (q :: Phase) :: Phase
  -- Row ⊗ Row = Row; Row ⊗ Agg = Agg;
  -- Agg ⊗ Agg / Win ⊗ Win / Agg ⊗ Win have no equation (stuck → type error)
```

- one `Combine` table replaces the hand-written combination rules in `rules.rs`;
- nested aggregation/windows are **unrepresentable at the type level**, not a run-time check;
- adding a stage only requires declaring its grade; the error message says "no Agg inside Agg".

### 4.3 Dialect → type-class capability

```cagara-fragment
data Dialect = Postgres | DuckDB | SQLite | BigQuery | ...
data Feature = FullJoin | NullsFirst | Decimal | TryCast | ...
class Supports (d :: Dialect) (f :: Feature)
  -- FullJoin, NullsFirst, Decimal, TryCast, ...
fullJoin :: Supports d 'FullJoin => ... -> SQL d
```

- `--dialect` becomes type-level/dictionary; an unverified dialect + an unsupported
  feature = a **type error**;
- silent promises such as "oracle emits DATE_TRUNC, hive emits OFFSET" no longer occur;
- `ansi` becomes `Generic`/`Postgres`, and `Verified`/`Generated` are distinguished by type;
- the test matrix = the instance matrix of the capabilities, and the compiler enforces coverage.

### 4.4 Cardinality → grade (optional)

```cagara-fragment
data Card = One | Many
Rel (c :: Card) r
joinOne  :: Rel 'One  r -> ...
joinMany :: Rel 'Many r -> ...
-- 1·ω = ω; ω·ω = ω; aggregation folds Many into One
```

Together with type-level `primaryKey`/`joinKey` declarations in the schema, this finds
statically that "a one-to-many join aggregated by the left table's key double-counts".
This is something SQL itself does not have and Malloy guarantees by convention; made
type-level, it is a compile error.

### 4.5 Refinement / totality

```cagara-fragment
NonEmpty a, NonZero a, Nat, Decimal p s, Between lo hi
safeDiv :: Int -> Int -> Maybe Int
div     :: Int -> NonZero Int -> Int
```

- `NonEmpty`: an aggregate is non-empty, and `head`/`last`/`firstValue` no longer return a
  raw value;
- `NonZero`: division/modulo are total; narrowing is only possible when the schema has
  `CHECK (x <> 0)`;
- `Nat`: `limit`/`offset`/`page` cannot be negative (a type error, not a run-time check);
- `Decimal p s`: money precision; `float` and `Decimal` cannot be silently mixed;
- `newtype UserId`/`OrderId`/`Money`: different IDs/units cannot be mixed;
- `data Status = Paid | Open | Void`: state is an ADT, not a raw string;
  `fromString :: String -> Maybe Status`; `case` is exhaustive;
- `Maybe`/`Either` are explicit; there is no `undefined`/`error`/exception;
- arithmetic: `Int64` overflow/division by zero are either `Maybe`, or use
  `Integer`/`Decimal` with a safe lowering chosen by the SQL backend; engine differences
  are covered by capabilities + tests.

### 4.6 Type classes and laws

Expose a **closed prelude class hierarchy** (users may `deriving`, but custom instances are
not allowed at first):

```cagara-fragment
Functor, Applicative, Monad, MonadPlus, Alternative
Semigroup, Monoid, Foldable
Semiring (or Ringad: 0/1/+/×)
Comonad, Category, Arrow
SqlRep (newtype → SQL representation), KnownSymbol, HasField
```

Every law is checked with a property test:

- `Functor`: `fmap id = id`, `fmap (f . g) = fmap f . fmap g`;
- `Monad`: left/right identity, associativity;
- `Semigroup`/`Monoid`: associativity, identity, commutativity (`unionAll` commutes);
- `Semiring`: distributivity, 0/1;
- `Comonad`: `extract . duplicate = id`, etc.;
- `Category`: `id >>> f = f`, associativity;
- `Arrow`: `arr id`, composition, `first`, etc.

The core of the Haskell mind model is not "having type classes" but **classes + laws +
interchangeable instances** (`evalBag`, `toSQL` and `toDoc` are different instances of the
same algebra).

---

## 5. Type-correct elimination of run-time errors: a comparison table

| run-time error | how the type level eliminates it |
|---|---|
| missing/misspelt column, unknown type name | type-level row + `KnownSymbol`; an unknown type name is an error (not a free variable) |
| a same-named column in a join silently drops the right side | `Disjoint`/`Merge` type error; qualified labels make the `Merge` explicit |
| ungrouped column | `Group`/`agg` types (already present, strengthened) |
| nested aggregation/window | the phase GADT/`Combine` type family |
| NULL in a predicate | predicates are typed `Bool`; `Maybe Bool` only through an explicit `whereTrue` |
| `sum`/`avg`/`min`/`max` NULL | `NonEmpty`/`Fold1` → a non-empty group is non-empty; only `Fold0` gives `Maybe` |
| empty window frame | `Fold0` → `Maybe` (explicit) |
| division by zero | `NonZero` refinement + `safeDiv`/`Maybe`; no raw partial `/` |
| integer overflow | `Integer`/`Decimal` or a checked `Maybe`; capability/tests |
| `toDecimal` still a float, mixed with double | `Decimal p s` phantom type; implicit mixing forbidden |
| negative `limit`/`offset` | `Nat`/`NonNegative` refinement |
| paginating without sorting | only `Ordered` has `take`/`page` |
| schema drift | the type-level `Table` is generated from the DB/DDL; `check --schema` compares at compile time |
| unverified dialect | a `Supports d Feature` constraint; unsatisfied = type error |
| illegal state string | `data Status = ...` ADT; `fromString` returns `Maybe` |
| SQL injection | `Param`/`Code` quotation; no string concatenation |
| double counting after a one-to-many join | `Card` grade + `primaryKey`; static error/warning |
| mixing different IDs/units | `newtype UserId`/`Money` + `SqlRep` |
| wrong argument order in `lpad` | arguments of the same type cannot be distinguished by type; use record arguments or newtypes (`Width`/`Fill`) |
| dialect differences in `dayOfWeek` | `DayOfWeek` ADT + dialect capability; or compute in-language with `truncWeek`/`daysBetween` |
| non-terminating normalisation | fuel/termination measure; recursion only through a controlled `Fix`/stratified; otherwise report a compiler limitation |

[Superseded: the row about a same-named column in a join is not a type error now. A join
collision keeps both columns and renames the right-hand one `right_<name>` (`joinOverlay`),
and `Disjoint` does not exist. See EFFECT-SYSTEM.md §7.1.]

**Honest boundaries:**

- DB connections/permissions/network/resource exhaustion are not pure query errors and stay outside the core;
- actual data values violating the schema (division by zero, an illegal enum) can only be
  eliminated statically by schema constraints/`NonZero`; otherwise use an explicit `Maybe`;
- engine semantics (overflow, decimal, NULL ordering, dialect) can only be covered by
  capabilities + consistent lowering + engine tests; a type system cannot prove all engine
  behaviour;
- SQL equivalence in general is undecidable; use laws + differential testing + Cosette to
  prove **fragments**.

---

## 6. Surface: more Haskell, not more like SQL

### 6.1 `do` and combinators

```cagara-fragment
-- relation layer: do = comprehension; guard = WHERE; pure = SELECT
adults = do
  u <- users
  guard (u.age >= 18 && u.active)
  pure (id = u.id, name = upper u.name)

-- unionAll = <|>
everyone = adults <|> archived

-- join = bind + guard (normalisation recognises it as an equijoin)
order_names = do
  o <- orders
  u <- users
  guard (o.user_id == u.id)
  pure (order_id = o.id, name = u.name)

-- aggregation = groupBy + foldMap (not a special stage)
revenue = do
  o <- orders
  guard (o.status == "paid")
  pure (user_id = o.user_id, amount = o.amount)
  & groupBy .user_id
  & fmap (second (foldMap1 sum))
  & toRel

-- presentation layer: sortOn/take
top = revenue & sortOn (desc .total) & take 10
```

- `&` / `$` / `>>>` / `<<<` / `let` / `case` are all retained (they are Haskell already);
- `<>` is **Semigroup** concatenation (works for strings, bags and lists), not SQL's `<>`;
  inequality is `/=` or `!=`;
- `select`/`update` give way to `fmap`/record update (or are kept as sugar);
- `agg` gives way to `groupBy` + `foldMap`;
- `order`/`limit` give way to `sortOn`/`take` (`Ordered`);
- `where` gives way to `filter`/`guard`; the symbolic shorthands `&? &= ...`, if retained,
  are only aliases for these **lawful operators**, not a second set of SQL stage names.

### 6.2 User types

The Haskell mind model needs domain types; Cagara's present "no user types" leaves out a
large part of type safety. Suggested additions, by cost/benefit:

1. `type` aliases (row aliases);
2. `newtype` (`UserId`/`Money`/`Days`) + `deriving SqlRep`;
3. `data` enums (`Status = Paid | Open | Void`) + exhaustive `case`;
4. no general recursive ADT/record for now (SQL encoding is complex), unless there is a clear need.

### 6.3 Type classes

Start with a closed prelude class set (`Functor`/`Monad`/`Semigroup`/`Foldable`/`Comonad`/
`Category`/`Arrow`/`SqlRep`), allow `deriving`, do not allow user-defined instances; open
it up once the language matures. This keeps Haskell's abstraction without introducing the
complexity of overlapping/orphan instances.

---

## 7. Mapping back to Cagara / roadmap

### 7.1 What already exists (retained)

| existing | its place after Haskellisation |
|---|---|
| HM + row types + open row | `Rel (r :: Row)` + `HasField`/`KnownSymbol` |
| `expr`/`agg`/`win` phase | `Expr (p :: Phase)` + the `Combine` type family |
| normalizer + arena | `Free QueryF` + `cata` normalisation |
| `sql` templates + signatures | typed holes; an escape hatch (retained) |
| bag semantics | the ringad semantics of `Rel` |
| `&`/`$`/`>>>`/`let`/`case` | retained, Haskell style |
| `doc`/`fmt`/LSP | retained; add compile-failure tests and law tests |

### 7.2 What to change (type correctness first)

1. **Promote row types to the type level**: `Merge`/`Disjoint`/`Remove`/`KeyMap` become type
   functions; a join conflict is a type error; the schema is generated from the DB/DDL as
   `Table schema`.
2. **`Group`/`NonEmpty` + `Fold1`/`Fold0`**: aggregates are non-empty; remove the coalesce tax.
3. **phase GADT/grade**: the `Combine` table; replace `rules.rs`'s hand-written combination.
4. **`Ordered` + `Nat` + `page`**: order enters the types; pagination is correct.
5. **totality**: `safeDiv`/`NonZero`/`Decimal p s`/`Maybe`/`Either`; no
   `undefined`/exceptions/silent overflow; normalisation fuel.
6. **Two-level parameters**: `Param a`/`Code (Expr r a)` + quotation; fix the parameter
   composition bug.
7. **Dialect capabilities**: `Supports d Feature`; an unverified dialect/feature is a type error.
8. **`newtype`/ADT/closed classes**: domain types and the law layer.
9. **`do`/comprehension + combinator surface**: `fmap`/`filter`/`<|>`/
   `foldMap`/`groupBy`/`sortOn`/`take`; symbolic shorthands demoted to sugar.
10. **free monad/`cata` backend**: the three instances `evalBag`/`toSQL`/`toDoc`;
    a `Rel -> Rel` normalisation pass; `--optimize` becomes algebraic rewriting/e-graphs.

### 7.3 Minimal experiment order

1. `Group`/`Fold1` + `NonEmpty` (S–M): first show that the coalesce tax can be removed;
2. row `Disjoint`/`Merge` type-level conflicts (S–M): first show that a join's silent column
   loss can be removed;
3. the phase `Combine` type family (M): first show that the nesting rules can be typed;
4. `Ordered`/`page` + `Nat` (S–M): first show that the pagination bug can be removed;
5. `safeDiv`/`Decimal`/`Maybe` totality (M): first show that partial functions can be removed;
6. `Param`/`Code` staging (M–L): fix the two parameter bugs;
7. `Free`/`cata` + `do` surface (L): the final unification of shape.

Every step comes with a **compile-failure test** (illegal states) and a **law property test**
(legal states); this is how the "type correctness" of the Haskell mind model lands.

---

## 8. What not to do

- **Full dependent types/Agda style**: Haskell's `DataKinds` + GADT + type families already suffice;
- **CQL/category-theoretic databases as the surface**: good for semantics/lineage, not for everyday queries;
- **putting `IO`/effects into the query core**: queries are pure values; execution lives outside the interpreter;
- **set semantics**: SQL is a bag; sets lose `UNION ALL`/duplicate counting in aggregation;
- **treating Haskell `Ord` for `Maybe` as SQL NULL ordering**: SQL has explicit
  `NULLS FIRST/LAST`;
- **allowing an arbitrary `Monad`'s data-dependent query structure**: SQL cannot generate a
  single statement; use a free monad + normalisation/arrow/applicative restrictions;
- **keeping `undefined`/`error`/silent overflow/implicit coercion**: this is not "Haskell
  style", it is a defect of Haskell; being total is the goal;
- **rewriting the core for the sake of theory**: Cagara's arena/normalizer is already an
  initial algebra; just add types layer by layer.

---

## 9. References

1. **Hughes, "Generalising Monads to Arrows"** (2000) — a composition abstraction for static shape.
2. **Meijer, "The Essence of LINQ"** — monad comprehensions as a query language.
3. **Cheney, Lindley, Wadler, "A Practical Theory of Language-Integrated Query"**
   (ICFP 2013) — quotation + normalization + the one-SQL theorem.
   [PDF](https://homepages.inf.ed.ac.uk/slindley/papers/practical-theory-of-linq.pdf)
4. **Kiselyov et al., "Finally tagless, partially evaluated"** — type classes for multiple interpreters.
5. **Swierstra, "Data types à la carte"** (2008) — extensible AST / free monad.
6. **Gibbons, "Comprehending Ringads"** (LNCS 9600, 2016) — the monad + semiring laws of the bag.
7. **Grust, "Monad Comprehensions: A Versatile Representation for Queries"** (2004) —
   comprehension → SQL.
   [PDF](https://db.in.tum.de/~grust/files/monad-comprehensions.pdf)
8. **Uustalu, Vene, "The Essence of Dataflow Programming"** (2005) — comonad/windows.
9. **Hutton, "A tutorial on the universality and expressiveness of fold"** (1999) —
   `foldMap`/aggregation.
10. **Bird, de Moor, "Algebra of Programming"** (1997) — equational reasoning/program derivation.
11. **Turner, "Total Functional Programming"** (2004) — a total language without bottom/exceptions.
12. **Liquid Haskell** — lightweight refinement types (the reference for `NonEmpty`/`NonZero`/`Nat`).
13. **HaskellDB / Links / Ferry** — engineering precedents for typed SQL embedding.
    [Ferry](https://db.cs.uni-tuebingen.de/research/past-projects/ferry/) ·
    [Cosette](https://www.cidrdb.org/cidr2017/papers/p51-chu-cidr17.pdf) (SQL equivalence)
14. **Malloy** ([malloydata.dev](https://www.malloydata.dev/)) — an engineering reference for
    schema/cardinality/nesting (but guaranteeing them by types rather than by convention).

---

## 10. In one sentence

> The goal is not "more like SQL" but **"a total Haskell: queries are syntactic values of a
> free monad, composition is driven by lawful type classes, schema/phase/dialect/
> cardinality/precision all enter the types, and the SQL backend is just one interpreter
> produced by `cata`."**
>
> That way, composability comes from the laws of monad/semiring/fold/comonad;
> type correctness comes from row/type family/GADT/refinement/`newtype`/ADT;
> and run-time errors are left with only three kinds — environment, genuine data violation
> and engine semantics — that **ought to be exposed explicitly**.
