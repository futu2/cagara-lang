# Nullability in Cagara

`maybe a` means a value of type `a` may be SQL `NULL`. A type variable in a
function signature means a non-null type, so `expr ?g ?r a` does not accept
`expr ?g ?r (maybe a)` unless the function explicitly asks for `maybe a`.

| Source | Type behavior |
|---|---|
| A column declared `maybe int` | Reads as a nullable expression |
| The possibly absent side of a left, right, or full join | Its output columns become `maybe` |
| `sum`, `avg`, `min`, `max` — filtered or not | Return `maybe`, including for empty/all-null input |
| `lag`, `lead`, `firstValue`, `lastValue`; an `over` of a `maybe`-returning aggregate | Return `maybe` |
| `count`, `countOf`, `countDistinct` (nullable input or not); `over spec count`, `filtered p count` | Return non-null `int` |

`filtered p agg` takes a non-null `bool` predicate over the aggregate's input
rows and keeps the aggregate's type, so `filtered p (sum .x)` is `maybe` and
`filtered p count` is non-null `int`.

A nullable column reaches an aggregate under the *same* name: `sum`, `avg`,
`min` and `max` accept `maybe` and pass it through unchanged, which is how a
nullable column keeps its meaning. SQL already skips `NULL` in `SUM`/`AVG`/
`MIN`/`MAX`/`COUNT(x)`, so `sum .amount` emits `SUM(amount)`. Coalescing first
is a different query: over `[NULL, 5]`, `avg .amount` is `5` but
`avg (coalesce 0 .amount)` is `2.5`.

A pipeline can discard the rows with an absent value and narrow the column at
the same time: `requirePresent .email` is `WHERE email IS NOT NULL` whose output
row records `email` as `string`. Every other column keeps its type. This is the
only operation that removes a `maybe`, and it is per column — the rows filtered
out are the ones where *that* column is NULL.

The stage takes a column **reference** (`columnLabel ?k`), not a string, so the
column tested and the column narrowed cannot disagree; its row rule is the type
term `present ?k ?r`. It is not a substitute for a nullable condition: `where`
takes a non-null `bool` and keeps the row type, so `where (isNotNull .email)`
filters the same rows but leaves `email` as `maybe string`.

Use these helpers to handle nullable values:

- `coalesce fallback value` and `value ?? fallback` return `value` when present, otherwise `fallback`. Only a non-null fallback guarantees a non-null result.
- `nothing` is SQL `NULL` at any nullable type.
- `just value` marks a non-null value as nullable; it does not create `NULL`.
- `nullIf value other` produces `NULL` when two non-null values are equal.
- `isNull value` and `isNotNull value` test nullability and return non-null `bool`.
- `isTrue value` treats a nullable boolean `NULL` as false.
- `eqMaybe left right` compares nullable values and treats two `NULL`s as equal.

Operators require non-null expressions, and so does `where`: a `maybe bool`
condition has to say what `NULL` means before it is one — `whereTrue` drops such
rows, and `where (.flag ?? false)` is the same choice written out. A nullable
value elsewhere is handled with `coalesce` when a missing value should have a
default. After a
left join, for example, `sum .amount` keeps SQL's `SUM(amount)` meaning, while
`sum (coalesce 0.0 .amount)` treats a missing amount as zero:

```cagara
total = coalesce 0.0 (sum .amount)
```

`countOf` accepts a nullable column directly, because SQL `COUNT(x)` already ignores
nulls — counting a nullable column *is* counting its non-null values, so there is no
rule to restate and no helper needed. `countOfMaybe` still exists as an alias for
queries written against it, and reads well on a nullable join side:

```cagara
matches = countOfMaybe .right_id
```

The synthetic row created for an unmatched left-side row has a `NULL` right key,
so it is not counted. The equivalent without the helper is an indicator sum:
`coalesce 0 (sum (ifThenElse (isNotNull .right_id) 1 0))`.
These explicit rules make null handling visible in the query; see the report
example for a complete left-join aggregation.
