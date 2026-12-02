# How to express SQL's logic: a design study with examples

> This round does no formal proof. The goal is to turn the previous round's theory
> into **writable expressions**: for each SQL construct in turn, give an example of
> "how to express it in Haskell style", and observe which ones are natural, which
> are awkward, and which expose the boundaries of the theory.
>
> Conclusion first: **the expressive skeleton of a query is a four-layer pipeline**
>
> ```text
> Comprehension / do        -- relational layer: FROM/WHERE/SELECT/JOIN
>   & Summarize / Group     -- folding layer: GROUP BY + aggregation
>   & Window                -- presentation layer: windows/ordered computation
>   & Sort / Page           -- presentation layer: ORDER BY / LIMIT / OFFSET
> ```
>
> Each layer corresponds to a different algebraic structure (monad / monoid /
> comonad / list), and the types differ from layer to layer, so they cannot be
> merged into one set of SQL keywords.
>
> [Superseded: in the implementation `Query` is not an indexed monad and `&` is
> plain function application (`x & f = f x`), not a bind; a pipeline composes
> because a stage's output schema matches the next stage's input schema. See
> EFFECT-SYSTEM.md §4.6.]

---

## 0. Conventions (the syntax is exploratory)

This document uses a Haskell-style pseudo-syntax close to Cagara; the emphasis is
on expression structure, not on the final keywords:

```cagara-fragment
-- Tables: with row types
orders : Rel { id = int, user_id = int, amount = Decimal 18 2,
               status = string, created_at = date }
orders = table "public" "orders"

-- Relational layer: do / comprehension
paid = do
  o <- orders
  guard (o.status == "paid")
  pure { user_id = o.user_id, amount = o.amount }

-- Pipeline
report =
  paid
  & summarize (.user_id) { total = sum .amount, n = count }
  & filter (.n >= 5)
  & sortOn (desc .total)
  & page 0 10
```

- `Rel r`: bag of row `r` (corresponds to Cagara's `query`);
- `groupBy`/`summarize`: grouping + folding;
- `summarize key { ... }` is sugar for `groupBy` + `foldMap1`;
- `page skip take`: the only pagination operator (there is no `limit` followed by
  `offset`);
- `window`: the window layer;
- `sortOn`: returns `Ordered` (only it can be consumed by `page`);
- `Maybe`: the value-level representation of SQL NULL;
- `summarize`/`window`/`page` are all pipeline stages, not SQL keywords.

---

## 1. SQL → expression cheat sheet

| SQL | Expression (core) | Expression (sugar) |
|---|---|---|
| `SELECT f(x) FROM t` | `t & fmap f` / `do x <- t; pure (f x)` | — |
| `WHERE p` | `filter p` / `guard (p x)` | — |
| `FROM a, b WHERE p` | `do a' <- a; b' <- b; guard (p a' b'); pure ...` | — |
| `A JOIN B ON p` | same as above (inner join = multiple generators + guard) | — |
| `LEFT JOIN` | `leftJoin` + `Maybe` right row | — |
| `EXISTS` | `semiJoin` / `any` | — |
| `NOT EXISTS` | `antiJoin` | — |
| `IN (list)` | `elem` / `inList` | — |
| `IN (subquery)` | `semiJoin` | — |
| `GROUP BY k` | `groupBy k` | — |
| `SUM x` | `foldMap1 (Sum . x)` | `sum .x` |
| `COUNT *` | `foldMap1 (const (Count 1))` | `count` |
| `COUNT x` | `foldMap1 (Count . isJust . x)` / `countOf` | `countOf .x` |
| `COUNT(DISTINCT x)` | `foldMap1 (Set.singleton . x)` + `size` | `countDistinct .x` |
| `AVG x` | `(Sum, Count)` semigroup + division | `avg .x` |
| `MIN/MAX` | `Min`/`Max` semigroup | `min`/`max` |
| `SUM(CASE WHEN p THEN x END)` | conditional `Semigroup`/`Maybe` | `sumIf p .x` |
| `HAVING p` | `filter p` after `summarize` | — |
| `UNION ALL` | `<>` (bag addition) | — |
| `UNION` | `distinct . (<>)` | — |
| `DISTINCT` | `distinct` | — |
| `INTERSECT/EXCEPT` | set layer `intersect`/`except` | — |
| `ORDER BY` | `sortOn` (→ `Ordered`) | — |
| `LIMIT/OFFSET` | `page` | — |
| window functions | `window` + `rowNumber`/`lag`/`sum` | — |
| CTE / reuse | `let` / definition sharing | — |
| recursive CTE | `fix` (separate layer, outside the core) | — |

---

## 2. The relational layer: `do` is a comprehension

### Example 1: filtering, projection, sorting, pagination

SQL:

```sql
SELECT id, UPPER(name) AS name, age + 1 AS next_age
FROM users
WHERE age >= 18 AND active
ORDER BY name ASC
LIMIT 10;
```

Expression:

```cagara-fragment
adults =
  do
    u <- users
    guard (u.age >= 18 && u.active)
    pure { id = u.id, name = upper u.name, next_age = u.age + 1 }
  & sortOn (asc .name)
  & page 0 10
```

Or the pipeline without `do`:

```cagara-fragment
adults =
  users
  & filter (\u -> u.age >= 18 && u.active)
  & fmap (\u -> { id = u.id, name = upper u.name, next_age = u.age + 1 })
  & sortOn (asc .name)
  & page 0 10
```

**Observations:**

- `do`/`guard`/`pure` and `filter`/`fmap` are the same thing (comprehension);
  Haskell programmers are familiar with both.
- `sortOn`/`page` live **outside** the relational layer: `sortOn` returns
  `Ordered`, and `page` accepts only `Ordered`. There is no "paginate without
  sorting", and no trap of "`limit` first, then `offset`".
- Types: `u : { id = int, ... }`; `pure` constructs the output row; `sortOn`
  requires `Ord key`; `page`'s two arguments are `Nat`.

### Example 2: a three-table inner join (the same-name problem vanishes by itself)

SQL:

```sql
SELECT o.id AS order_id, u.name AS user_name, m.name AS merchant_name
FROM orders o
JOIN users u ON o.user_id = u.id
JOIN merchants m ON o.merchant_id = m.id
WHERE o.status = 'paid';
```

Expression:

```cagara-fragment
order_names =
  do
    o <- orders
    u <- users
    m <- merchants
    guard (o.user_id == u.id)
    guard (o.merchant_id == m.id)
    guard (o.status == "paid")
    pure { order_id = o.id, user_name = u.name, merchant_name = m.name }
```

**Observations:**

- An inner join is just "several generators + guards". **Column references are
  qualified by variables**, so `u.name` and `m.name` cannot possibly be confused,
  and `.<x`/`.>x` are not needed.
- Self-joins are equally natural: `a <- employees; b <- employees; guard (a.manager_id == b.id)`.
- Normalisation turns `do` into `FROM/JOIN/WHERE`; the join order is decided by
  the optimiser/cost.
- This is the type-level solution to the earlier P0 "a join of same-named columns
  silently drops the right-hand one": **variable qualification + explicit
  construction of the output row**; there is no "left wins" rule that can drop
  anything.
- Cost: writing `guard` explicitly takes a few more lines than SQL's `ON`; but it
  is natural for a Haskell mind model.

### Example 3: outer joins and `Maybe`

SQL:

```sql
SELECT u.id, o.id AS order_id, o.amount
FROM users u
LEFT JOIN orders o ON u.id = o.user_id;
```

Expression (one design):

```cagara-fragment
user_orders =
  leftJoin orders (\u o -> u.id == o.user_id) users
  -- Result row: { left = users, right = Maybe orders }
  & fmap \{ l, r } ->
      { user_id = l.id
      , order_id = r <&> .id       -- Maybe int
      , amount   = r <&> .amount   -- Maybe (Decimal 18 2)
      }
```

**Observations:**

- An outer join breaks the symmetry of `do`: the right row is `Maybe`, so the
  right-hand fields are `Maybe` too.
- Two output models:
  1. **Nested**: `{ left, right : Maybe row }`; no column-name conflicts; natural
     in Haskell;
  2. **Flattened**: the right-hand fields become `Maybe`, but this needs a
     type-level `Disjoint` check (otherwise `id` collides). [Superseded: the
     implementation has no `Disjoint` constraint and a join collision is not a
     type error; a join's output is `joinOverlay`, which keeps both sides and
     renames the colliding right-hand column `right_<name>`. See
     EFFECT-SYSTEM.md §6.2.]
- The syntax for `Maybe` field access is an open question: `r <&> .amount`,
  `r.amount : Maybe`, or a null-aware `.?.`. This layer of syntax decides whether
  outer joins are pleasant to write.
- Already visible here: **NULL is not all there is to `Maybe`** — SQL's `WHERE`
  over a `NULL` predicate is unknown; so `filter` requires `Bool`, and an explicit
  downgrade such as `whereTrue`/`isTrue` is needed (see §5).

---

## 3. The folding layer: `GROUP BY` + aggregation = `foldMap1`

### Example 4: SUM / COUNT / AVG / HAVING / Top-N

SQL:

```sql
SELECT user_id, SUM(amount) AS total, COUNT(*) AS n, AVG(amount) AS avg
FROM orders
WHERE status = 'paid'
GROUP BY user_id
HAVING COUNT(*) >= 5
ORDER BY total DESC
LIMIT 10;
```

Expression (sugar):

```cagara-fragment
revenue =
  orders
  & filter (.status == "paid")
  & summarize (.user_id)
      { total = sum .amount
      , n     = count
      , avg   = avg .amount
      }
  & filter (.n >= 5)
  & sortOn (desc .total)
  & page 0 10
```

Core expansion (the semantics of `summarize`):

```cagara-fragment
revenue =
  orders
  & filter (.status == "paid")
  & groupBy (.user_id)                          -- Map UserId (NonEmpty Row)
  & fmap (foldMap1 (\o ->
      { total = Sum o.amount                     -- Semigroup
      , n     = Count 1                          -- Semigroup
      , avg   = (Sum o.amount, Count 1)          -- Semigroup, divided afterwards
      }))
  & toRel                                        -- Map -> Rel
  & filter (.n >= 5)
  & sortOn (desc .total)
  & page 0 10
```

**Observations:**

- **Aggregation = `foldMap1` over a non-empty group**. `sum`/`count`/`avg` are not
  special syntax but `Semigroup` values; `summarize` merely combines a key and
  several folds into one record.
- Groups are non-empty (SQL's `GROUP BY` never produces an empty group), so
  `sum`/`avg` are **non-empty** and `coalesce 0.0 (sum .amount)` is unnecessary;
  `avg` uses the `(Sum, Count)` semigroup, and a non-empty group is non-empty by
  construction.
- `HAVING` is just `filter` after `summarize`; the SQL shape can be `HAVING` or a
  derived table, and the two are equivalent (the same expression, a different
  presentation).
- `page` accepts only `Ordered`, which `sortOn` already provides; the
  ordering/pagination semantics are explicit.
- This part is the core of the whole encoding: **the relational layer uses a
  monad, the aggregation layer a monoid**; the only interface between the two
  layers is `groupBy`. [Superseded: `Query` is not an indexed monad and `&` is
  function application, not a bind, so the separation is enforced by the
  phase/grade discipline rather than by a monad. See EFFECT-SYSTEM.md §4.6.]

### Example 5: conditional aggregation, `COUNT(DISTINCT)`, `FILTER`

SQL:

```sql
SELECT user_id,
       SUM(CASE WHEN status = 'refund' THEN amount ELSE 0 END) AS refunded,
       COUNT(DISTINCT status) AS statuses,
       COUNT(*) FILTER (WHERE amount > 100) AS big
FROM orders
GROUP BY user_id;
```

Expression:

```cagara-fragment
& summarize (.user_id)
    { refunded = sumIf (.status == "refund") .amount
    , statuses = countDistinct .status
    , big      = countIf (.amount > 100)
    }
```

Core:

```cagara-fragment
& groupBy (.user_id)
& fmap (foldMap1 (\o ->
    { refunded = if o.status == "refund" then Sum o.amount else mempty
    , statuses = Set.singleton o.status
    , big      = if o.amount > 100 then Count 1 else mempty
    }))
```

**Observations:**

- `SUM(CASE WHEN p THEN x ELSE 0 END)` = a conditional `Semigroup`;
  `SUM(CASE WHEN p THEN x END)` (no ELSE, NULL in SQL) = a conditional
  `Maybe`/`fold0`; the two have different semantics and different types.
- `COUNT(DISTINCT x)` = the `Set` semigroup + `size`; `COUNT(DISTINCT)` ignores
  NULL, so the `Set` must be built over non-null values / after `just`; this is
  the textbook case of "the choice of semigroup = the choice of semantics".
- `FILTER (WHERE p)` is not new syntax, just a conditional semigroup/`foldMap1`.
- **Not all aggregates are semigroups**: `median`/`percentile`/`mode` need
  `Collect` (the list monoid) plus post-processing, or an `sql` template; this is
  the boundary of the expression layer, see §8.

### Example 6: multi-key `GROUP BY` / `GROUPING SETS` (a hard example)

SQL:

```sql
SELECT region, product, SUM(amount) AS total
FROM sales
GROUP BY GROUPING SETS ((region, product), (region), ());
```

Expression (one way to write it):

```cagara-fragment
by_region_product =
  sales & summarize (.region, .product) { total = sum .amount }

by_region =
  sales & summarize (.region) { total = sum .amount }
        & fmap (\r -> { r | product = Nothing })

grand =
  sales & summarize () { total = sum .amount }
        & fmap (\r -> { r | region = Nothing, product = Nothing })

all_sets = by_region_product <> by_region <> grand
```

**Observations:**

- `GROUPING SETS` is not a new kind of grouping but **a union of several
  `groupBy`s**, with the missing keys filled in by `Nothing`; at the type level
  the keys become `Maybe`.
- This works, but "fill in Nothing + union" is manual; one could make a
  `rollup`/`groupingSets` combinator that turns it into a typed composition.
- This is the least elegant part of SQL's "aggregation shape"; theoretically it is
  the coproduct of `groupBy`, and in practice it may need sugar.

### Example 7: left join + aggregation + NULL

SQL:

```sql
SELECT u.id,
       COALESCE(SUM(o.amount), 0) AS total,
       COUNT(o.id) AS n
FROM users u
LEFT JOIN orders o ON u.id = o.user_id
GROUP BY u.id;
```

Expression:

```cagara-fragment
user_totals =
  leftJoin orders (\u o -> u.id == o.user_id) users
  & fmap \{ l, r } ->
      { user_id = l.id
      , amount  = r <&> .amount     -- Maybe Decimal
      , order_id = r <&> .id        -- Maybe int
      }
  & summarize (.user_id)
      { total = coalesce 0 (sum .amount)      -- semantics 1: NULL as 0
      , n     = countOfMaybe (.order_id)      -- semantics 2: count only matched rows
      }
```

**Observations:**

- The same "left join + aggregation" has two common semantics:
  1. `SUM(COALESCE(amount, 0))`: no match counts as 0;
  2. `SUM(amount)`: no match is NULL; `COALESCE 0` only at the end.
- Types can distinguish them: `sum .amount` takes a `Maybe` and also returns a
  `Maybe`; `coalesce 0` makes it non-null; `countOfMaybe` counts only `Just`.
  This is exactly where `Fold1`/`Fold0` earn their keep.
- The expression is longer than the SQL, because the `Maybe` of the outer join has
  to be flattened explicitly; but the semantics are clear.
- If `leftJoin` flattened the right-hand fields directly (raising an error on
  colliding types), the code would be shorter; that is an API/syntax decision, see
  §9.

---

## 4. The set/subquery layer

### Example 8: `UNION ALL` vs `UNION` vs `DISTINCT`

SQL:

```sql
SELECT id, email FROM customers
UNION ALL
SELECT id, email FROM suppliers;

SELECT DISTINCT id, email FROM (
  SELECT id, email FROM customers
  UNION
  SELECT id, email FROM suppliers
) t;
```

Expression:

```cagara-fragment
all_contacts =
  (customers & fmap (\c -> { id = c.id, email = c.email }))
  <> (suppliers & fmap (\s -> { id = s.id, email = s.email }))

-- UNION ALL: bag addition, duplicates kept
unique = distinct all_contacts
```

**Observations:**

- `<>` is a `Semigroup` (bag union), `distinct` is the quotient to a set;
  `UNION` = `distinct . (<>)`. Both semantics are explicit, so `UNION` and
  `UNION ALL` cannot be confused.
- Row names/order must agree; a type-level `SameRow` check; different orders can
  be aligned automatically by name (a design choice) or raise an error.
- `distinct` is not a semiring homomorphism and cannot be pushed down/reordered
  freely; this is why it is a layer of its own.

### Example 9: `EXISTS`, `NOT EXISTS`, `IN`

SQL:

```sql
-- customers with orders
SELECT c.id FROM customers c
WHERE EXISTS (SELECT 1 FROM orders o WHERE o.customer_id = c.id);

-- customers without orders
SELECT c.id FROM customers c
WHERE NOT EXISTS (SELECT 1 FROM orders o WHERE o.customer_id = c.id);

-- IN list
SELECT id FROM customers WHERE region IN ('EU', 'APAC');
```

Expression:

```cagara-fragment
with_orders =
  customers & semiJoin orders (\c o -> c.id == o.customer_id)

without_orders =
  customers & antiJoin orders (\c o -> c.id == o.customer_id)

eu_apac =
  customers & filter (\c -> c.region `elem` ["EU", "APAC"])
```

**Observations:**

- `EXISTS`/`NOT EXISTS` = semijoin/antijoin; `IN (subquery)` = semijoin;
  `IN (list)` = `elem`/`inList`. All of them are typed (`semiJoin` keeps the left
  rows, `antiJoin` keeps the left rows with no match).
- `NOT IN`'s SQL three-valued logic is a trap: when the subquery contains NULL,
  `NOT IN` can return no rows at all. `antiJoin` has the semantics of
  `NOT EXISTS` (not `NOT IN`); to get an exact `NOT IN`, NULL must be handled
  explicitly. This is exactly the example for "why 3VL cannot be hidden".
- Generalised correlated subqueries (complex aggregation / several levels of
  correlation inside `EXISTS`) exceed what semijoin can express; the core layer
  may reject them or downgrade to an `sql` template; or combine them with
  `let`/subqueries.

### Example 10: correlated scalar subqueries

SQL:

```sql
SELECT c.id,
       (SELECT MAX(o.amount) FROM orders o WHERE o.customer_id = c.id) AS max_amount
FROM customers c;
```

Expression:

```cagara-fragment
customer_max =
  leftJoin orders (\c o -> c.id == o.customer_id) customers
  & fmap \{ l, r } -> { id = l.id, amount = r <&> .amount }
  & summarize (.id) { max_amount = max .amount }   -- Maybe, unmatched is NULL
```

**Observations:**

- A correlated scalar subquery = left join + group + aggregate; SQL may
  decorrelate it into a join/group, or execute it row by row; at the expression
  level it is the latter semantics.
- Result type `Maybe` (no match = NULL), consistent with an SQL scalar subquery.
- The correlated `COUNT/SUM` and `EXISTS` cases all use the same pattern;
  `LATERAL`-style arbitrary correlated queries, where the right table depends on
  the whole left row, are the boundary, and the core calculus may reject them.

---

## 5. The presentation layer: windows and ordering

### Example 11: Top-N per group

SQL:

```sql
SELECT id, user_id, amount, rn
FROM (
  SELECT id, user_id, amount,
         ROW_NUMBER() OVER (PARTITION BY user_id ORDER BY amount DESC) AS rn
  FROM orders
) t
WHERE rn <= 3;
```

Expression:

```cagara-fragment
top3 =
  orders
  & window (partitionBy (.user_id)) (orderBy (desc .amount))
      { rn = rowNumber }
  & filter (.rn <= 3)
```

**Observations:**

- A window is **another stage outside the relational layer**: `window` produces
  rows with the window columns, and then `filter` runs; one cannot both compute a
  window and filter in the same stage (SQL does not allow it either). This is what
  phase/grade means.
- `window`'s type can require `Ordered`/a partition structure; `rowNumber` is a
  comonadic positional operation; `rank`/`denseRank` are the same kind.
- SQL needs a subquery; the expression needs only two stages; normalisation
  decides the SQL shape.

### Example 12: running sum, lag, share

SQL:

```sql
SELECT id, user_id, amount,
       SUM(amount) OVER (PARTITION BY user_id ORDER BY created_at
                         ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) AS running,
       LAG(amount) OVER (PARTITION BY user_id ORDER BY created_at) AS prev,
       amount / SUM(amount) OVER (PARTITION BY user_id) AS share
FROM orders;
```

Expression:

```cagara-fragment
running =
  orders
  & window (partitionBy (.user_id)) (orderBy (asc .created_at))
      { running = sum .amount over runningFrame
      , prev    = lag 1 .amount
      , total   = sum .amount over wholePartition
      }
  & fmap (\o -> { o | share = o.amount / o.total })
```

**Observations:**

- `runningFrame`/`wholePartition` are frame values; the type of `sum` inside a
  window is `WindowFold`; a frame may be empty → `Maybe`; `wholePartition` is
  non-empty → a non-empty type can be given (if the partition is non-empty).
- `lag` returns `Maybe` at the partition edges; the `share` computation has to
  handle `Nothing`/0.
- Windows can also contain `count`/`avg`; windows and aggregates are the same set
  of `Semigroup` values, only acting on a "frame" instead of a "group" — a very
  pretty unification.
- Windows cannot nest; use several stages.

### Example 13: `DISTINCT ON` / the first row of each group

SQL:

```sql
SELECT DISTINCT ON (user_id) *
FROM orders
ORDER BY user_id, created_at DESC;
```

Expression:

```cagara-fragment
latest =
  orders
  & window (partitionBy (.user_id)) (orderBy (desc .created_at))
      { rn = rowNumber }
  & filter (.rn == 1)
```

**Observations:**

- `DISTINCT ON` is essentially "take the first row of each group in some order",
  a combination of the window/ordering layer, not `distinct` of the relational
  layer.
- The expression states the semantics directly; SQL's `DISTINCT ON` is
  sugar/dialect feature, and normalisation may choose to emit `DISTINCT ON`
  (Postgres) or a window subquery (other dialects).

### Example 14: pagination and NULL ordering

SQL:

```sql
SELECT id, name FROM users
ORDER BY name ASC NULLS FIRST, id DESC
LIMIT 20 OFFSET 40;
```

Expression:

```cagara-fragment
page2 =
  users
  & sortOn (ascNullsFirst .name, desc .id)
  & page 40 20
```

**Observations:**

- `page skip take` is one operator; there is no "limit first, then offset".
- `ascNullsFirst` is an explicit sort key, not relying on Haskell `Maybe`'s `Ord`
  (which would sort `Nothing` first, not necessarily matching SQL's NULL
  semantics).
- `page` can only be used on `Ordered`; pagination without sorting is a type
  error.

---

## 6. Reuse, CTEs, parameters

### Example 15: CTEs / repeated subqueries

SQL:

```sql
WITH paid AS (
  SELECT * FROM orders WHERE status = 'paid'
)
SELECT p.user_id, COUNT(*) AS n
FROM paid p JOIN paid q ON p.user_id = q.user_id
GROUP BY p.user_id;
```

Expression:

```cagara-fragment
paid = orders & filter (.status == "paid")

report =
  do
    p <- paid
    q <- paid
    guard (p.user_id == q.user_id)
    pure { user_id = p.user_id, n = 1 }
  & summarize (.user_id) { n = count }
```

**Observations:**

- Queries are values, so `paid` can be reused; normalisation decides between
  inlining and a CTE (a shared subtree).
- No dedicated `WITH` syntax is needed; `let`/top-level definitions are CTEs.
- Sharing has bag/duplicate semantics; if `paid` is used twice, SQL's CTE may
  materialise it or inline it; that is a presentation/performance question, not a
  semantics question.

### Example 16: parametrised queries (fixing a bug from real engineering)

The real project once wrote it like this (the parameter was lost after
projection):

```cagara
f = pd => a & where (.k == pd) & select { k2 = .k } & where (.k2 >= pd)
# error: no column `k2`; available: k, status
```

In the two-level/staged design:

```cagara-fragment
f : Param Date -> Rel { k : string, k2 : string }
f d =
  do
    x <- a
    guard (x.k == ~d)          -- ~d: splice the host parameter into the query
    pure { k = x.k, k2 = x.k }
  & filter (.k2 >= ~d)
```

**Observations:**

- `d : Param Date` is a host value, not a row expression; it is not unified with
  row types, so it remains visible after projection; and the same parameter
  appearing on both sides of a join does not drop rows either.
- `~d` is a LID-style anti-quotation / anti-quotation placeholder; after
  normalisation it becomes an SQL parameter or a literal, in one SQL statement.
- This is the direct payoff of the typed stage (two-level); it is also the root
  cause of "the parametrised query shaped the entire code structure" in the
  earlier real project.

---

## 7. The value domain: dates, Decimal, NULL

### Example 17: group by month (avoiding the `EXTRACT(MONTH)` cross-year bug)

SQL:

```sql
SELECT DATE_TRUNC('month', created_at) AS month, COUNT(*) AS n
FROM orders
GROUP BY 1
ORDER BY 1;
```

Expression:

```cagara-fragment
monthly =
  orders
  & summarize (dateTrunc Month .created_at) { n = count }
  & sortOn (asc .month)
```

**Observations:**

- `month` returns `int`, and grouping by it merges the same month across different
  years; `dateTrunc Month` returns `Date`, and the type prevents this error.
- `Month` in `dateTrunc` is a unit (possibly an ADT/type-level), not a magic
  string.

### Example 18: money (Decimal)

SQL:

```sql
SELECT user_id, SUM(amount) AS total
FROM payments
GROUP BY user_id;
```

Expression:

```cagara-fragment
payments : Rel { user_id = int, amount = Decimal 18 2 }
& summarize (.user_id) { total = sum .amount }
```

**Observations:**

- `Decimal 18 2` is a type; `sum` is a `Semigroup`; `float` cannot be mixed in
  silently.
- The SQL backend emits `DECIMAL(18,2)`; if the engine/dialect does not support
  it, a type-level capability reports an error (see §9).

### Example 19: NULL semantics

SQL:

```sql
SELECT id FROM t WHERE x = 1;        -- NULL x does not match
SELECT id FROM t WHERE x IS NULL;
SELECT id FROM t WHERE NOT (x = 1);  -- NULL x still does not match
```

Expression:

```cagara-fragment
-- x : Maybe int
eq_one = t & filter (\r -> r.x == just 1)      -- only Just 1
is_null = t & filter (isNothing .x)
-- if you want SQL's 3VL "NOT (x=1)":
not_one = t & filter (whereTrue (\r -> not (r.x == just 1)))  -- explicit
```

**Observations:**

- `filter` requires `Bool`, so `Maybe` comparisons must be explicit:
  `r.x == just 1` is a `Bool` (`eqMaybe`), not unknown; after `NOT` it still
  matches only the non-NULL 1, which differs from SQL `WHERE NOT (x = 1)`'s
  behaviour for NULL. Cagara has to choose one of them explicitly; express it with
  `whereTrue`/`isTrue` or `eqMaybe`.
- This is the "2VL boundary" design: `Maybe` at the value layer, 2VL at the
  predicate layer; it differs from SQL's full 3VL, but it composes better. To be
  faithful to SQL, the predicate layer would have to be 3VL.
- The example shows: **NULL is not simply `Maybe`**; its interaction with
  `WHERE`/`NOT IN`/`EXISTS` needs separate design.

---

## 8. Boundaries and hard examples

### 8.1 `median`/`percentile`: not a semigroup

```sql
SELECT user_id, PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY amount) AS median
FROM orders GROUP BY user_id;
```

Expression (one way to write it):

```cagara-fragment
& summarize (.user_id) { amounts = Collect .amount }   -- list monoid
& fmap (\g -> { g | median = percentile 0.5 g.amounts })
```

**Observations:**

- `median` is not a semigroup that `foldMap1` can compute directly; it needs
  `Collect` (list) plus post-processing, or an `sql` template/window
  `percentile`.
- This is the boundary of "aggregation = semigroup": most aggregates are
  semigroups, but not all. The types must distinguish `Fold1` (foldable) from
  `PostProcess` (collect, then compute).

### 8.2 Recursive CTEs

```sql
WITH RECURSIVE org AS (
  SELECT id, manager_id, 0 AS depth FROM employees WHERE manager_id IS NULL
  UNION ALL
  SELECT e.id, e.manager_id, o.depth + 1
  FROM employees e JOIN org o ON e.manager_id = o.id
)
SELECT * FROM org;
```

Expression:

```cagara-fragment
org = fix \self ->
  (employees & filter (isNothing .manager_id)
             & fmap (\e -> { e | depth = 0 }))
  <> (do
        e <- employees
        o <- self
        guard (e.manager_id == just o.id)
        pure { e | depth = o.depth + 1 })
```

**Observations:**

- Recursion is a separate `fix` layer; the `SQL-λ` core does not contain it; its
  semantics is a least fixed point and needs monotonicity/termination; the SQL
  recursive CTE is one of its backends.
- Recursion cannot be squeezed into `do`/the monoid; it needs its own typing rules
  and semantics.

### 8.3 `GROUPING SETS` / `ROLLUP`

See Example 6: several `summarize` + union + `Nothing` keys; sugar is possible,
but at the type level the key becomes `Maybe`, and the `GROUPING()` indicator
column is a separate matter.

### 8.4 `LATERAL` / arbitrary correlated subqueries

- semijoin/antijoin/scalar aggregation cover the common correlated subqueries;
- `LATERAL` (the right table refers to the whole left row, and differently per
  row) is beyond "relational core + fold"; the core may reject it or go through
  the `sql` escape hatch;
- this is the boundary of "relational layer + set layer", and there is no need to
  force an encoding.

### 8.5 Window frames / named windows

- frames (`ROWS BETWEEN ...`) are part of the comonadic structure; named windows
  can be shared via `let`;
- a frame may be empty → `Maybe`; `wholePartition` is non-empty → non-empty;
- windows cannot nest; use several stages.

### 8.6 Dialect differences

- `FULL JOIN` (not supported by MySQL), `NULLS FIRST` (dialect differences),
  `DECIMAL` precision, integer division, date functions;
- type-level capability: `Supports d feature`; unsupported = type error;
- the same expression generates different SQL under different dialects, but the
  semantics are constrained by the capability.

---

## 9. Design conclusions read off the examples

### 9.1 The most natural expressions

1. **The relational layer uses `do`/comprehension**: filtering, projection, inner
   join, self-join and semijoin can all be expressed uniformly as "generators +
   guard + pure"; variable qualification solves column-name collisions for free.
2. **The aggregation layer uses `groupBy` + `foldMap1`**: `sum/count/avg/min/max/
   countDistinct/sumIf` are all `Semigroup` values; `summarize` is sugar;
   `HAVING` = `filter`.
3. **Ordering/windows use independent ordered/comonad layers**: `window` +
   `sortOn` + `page`; windows/ordering cannot leak into the relational layer;
   there is a single pagination operator.
4. **The set layer is explicit**: `<>` (bag) and `distinct` (set) are separate;
   `UNION` = `distinct . <>`; `EXCEPT`/`INTERSECT` stand alone.
5. **Reuse/parameters use `let`/`Param`**: CTEs need no dedicated syntax;
   parameters use the two-level stage.
6. **The type layer**: `NonEmpty` groups, `Ordered`, `Nat`, `Decimal`, `Maybe`,
   `Disjoint`/`Merge`, dialect capability. [Superseded: `Cons` now has 12
   variants; the `Merge` constraint and the query-level `merge` primitive were
   removed, and `Disjoint` is not a constraint in the implementation either — a
   join's output is `joinOverlay`, which keeps colliding columns renamed
   `right_<name>`. See EFFECT-SYSTEM.md §6.2.]

### 9.2 The most awkward places

1. **Outer join + flattening + NULL**: `Maybe` propagation turns record fields
   into `Maybe`, and the semantics of `sum`/`count` depends on the choice of
   `Maybe` semigroup; syntactically something like `.?`/`<&>` or `flattenLeft` is
   needed, still to be designed.
2. **`GROUPING SETS`/`ROLLUP`**: several `summarize` + `Nothing` + union, manual;
   needs combinators/sugar.
3. **Non-semigroup aggregates** (median/percentile): `Collect` + post-processing
   or an SQL escape; need to distinguish `Fold` from `PostProcess`.
4. **Recursion**: `fix` is a separate layer; termination/monotonicity need rules.
5. **Arbitrary correlated subqueries/LATERAL**: the core boundary; reject or
   escape.
6. **3VL**: `Maybe` + 2VL predicates is a choice, not full SQL; the fragment and
   its equivalences must be stated.
7. **SQL shape**: HAVING vs derived table, CTE vs inline, DISTINCT ON vs window;
   one expression, many SQL forms, needs a shape pass/cost.

### 9.3 The expression skeleton (proposed)

```text
Query r
  = Comprehension/do        : Rel r          -- SPJ/inner join
  & GroupBy/Summarize       : Rel (k, m)     -- aggregation
  & Window                  : Rel (r, w)     -- window/ordered
  & SortOn/Page             : Ordered r      -- presentation
  & Distinct / Set          : quotient layer
  & Maybe / LeftJoin        : value layer/outer join
```

- each layer is a different type and a different algebra;
- no aggregation inside a `do` block; no window inside `summarize`; no
  ordering/pagination inside `window`;
- this constraint is at once a typing rule (phase/grade) and a readability rule.

### 9.4 A possible complete surface

```cagara-fragment
report =
  do
    o <- orders
    u <- users
    guard (o.user_id == u.id)
    guard (o.status == "paid")
    pure { user_id = o.user_id, amount = o.amount, region = u.region }
  & summarize (.user_id, .region)
      { total = sum .amount
      , n     = count
      }
  & filter (.n >= 5)
  & window (partitionBy (.region)) (orderBy (desc .total))
      { rank = rank }
  & filter (.rank <= 10)
  & sortOn (asc .region, desc .total)
  & page 0 100
```

- the reading is: first the relational part (join/filter/project), then group and
  aggregate, then window ranking, and finally sort and paginate;
- every segment maps to SQL, but SQL's nested subqueries need not be written;
- types: `sum/count` non-empty (groups are non-empty), `rank` is `int`, `page`
  requires `Ordered`; `Maybe` appears only at outer joins/NULL.

---

## 10. Questions to research / decide

1. **The outer join's output model**: nested `Maybe row` vs flattened +
   `Disjoint`; field access `r.amount : Maybe` or `r <&> .amount`; how to keep it
   readable.
2. **The aggregation surface**: `summarize` sugar vs plain `groupBy` +
   `foldMap1`; the types of multiple aggregates, conditional aggregates and
   `FILTER`; how to expose `Fold1`/`Fold0`.
3. **Non-semigroup aggregates**: the type/API of
   `median/percentile/mode/string_agg`; `Collect` + post-processing vs an SQL
   template.
4. **`GROUPING SETS`/`ROLLUP`**: a typed combinator; the `Maybe` representation
   of keys; the `GROUPING()` indicator column.
5. **`DISTINCT ON`/top-1**: window vs `groupBy` + ordered first; dialect
   lowering.
6. **Window frames/named windows**: the type of comonad/Frame; an empty frame as
   `Maybe`; a non-empty partition.
7. **3VL**: the 2VL boundary vs full 3VL; the semantics of `NOT IN`/`EXISTS`;
   equivalences.
8. **Recursion**: the type/termination/monotonicity of `fix`; its correspondence
   with SQL recursive CTEs.
9. **Correlated subqueries/LATERAL**: core expression vs escape hatch;
   decorrelation.
10. **SQL shape**: HAVING vs derived table, CTE vs inline, DISTINCT ON vs window,
    join order; the cost model and presentation.
11. **The type layer**: `Group`/`NonEmpty`/`Ordered`/`Nat`/`Decimal`/`Disjoint`/
    dialect capability; the mapping to Haskell type classes.
12. **Equivalences**: U-semiring/fold/comonad laws; SMT/differential; which
    fragments are provable.
13. **The Haskell-ness of the surface**: mixing `do`/comprehension with the `&`
    pipeline; the naming of `fmap`/`filter`/`<>`/`foldMap`; whether to expose
    `Monad`/`Monoid`.
14. **Performance**: the order/deduplication of `do` joins; free monad
    normalisation; CTE decisions.

---

## 11. One-sentence summary

> To express SQL in Haskell, the most natural thing is not an "SQL-keyword DSL"
> but:
>
> **`do`/comprehension for relations (join/filter/project) →
> `groupBy`/`foldMap1` for aggregation (monoid) →
> `window` for windows (comonad) → `sortOn`/`page` for presentation (list);
> sets/`distinct` explicit; outer joins via `Maybe`; parameters via the two-level
> stage.**
>
> The examples show that most SQL (SPJ, common aggregates, top-N, set ops, exists)
> can be expressed cleanly; the genuinely hard points are outer joins + NULL,
> non-semigroup aggregates, `GROUPING SETS`, recursion, `LATERAL`, 3VL and
> dialects — these should be layered/boundary-marked explicitly rather than
> stuffed into one universal `select` syntax.