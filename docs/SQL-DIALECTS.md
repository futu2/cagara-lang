# SQL dialect support

Cagara builds a SQL AST and asks `sqlglot-rust` to rewrite and validate it for
the selected dialect. A dialect accepted by the library is a code-generation
target; that alone does not mean Cagara's custom date and string operations
have been checked against that database engine.

| Coverage | Dialects |
|---|---|
| A real server runs the query and the rows match | SQLite 3.46+, DuckDB, PostgreSQL (through [PGlite](https://pglite.dev/), Postgres compiled to WASM and driven by `node`), Trino, MariaDB |
| Translated to DuckDB by Python sqlglot, then run | ANSI, BigQuery, Snowflake, T-SQL |
| Text assertions only — the spelling is intended, nothing more is known | Spark, and the aliases: Presto/Athena, Hive/Databricks, StarRocks, ClickHouse, Redshift, Oracle |
| Run by hand on a real engine, outside CI | SQL Server 2022, ClickHouse 24.8, Spark 3.5 (the [engine-tests log](ENGINE-TESTS.md) has the versions and results) |
| Cagara-specific date, string, and integer arithmetic rewrites | ANSI/Postgres fallback; MySQL family (MySQL, StarRocks); SQLite; DuckDB; T-SQL; BigQuery; Snowflake; Trino/Presto/Athena; Spark/Databricks |
| SQLGlot Rust can recognize and validate | Other dialects exposed by the pinned `sqlglot-rust` version; their Cagara-specific intrinsic spelling uses the ANSI/Postgres fallback unless listed above |

Cagara exposes the **18 dialects upstream calls Official**. The 12 **Community**
dialects (`doris`, `dremio`, `drill`, `druid`, `exasol`, `fabric`, `materialize`,
`prql`, `risingwave`, `singlestore`, `tableau`, `teradata`) are not selectable,
even though `sqlglot-rust`'s parser knows their spelling: supporting a target is a
claim about Cagara's date/string rewrites and tests, not about the parser accepting
the name. `--dialect` therefore lists 18 targets, and a Community name is an unknown
dialect.

A manual run is evidence, not a standing claim: the `VERIFIED` table records what the
suite can rerun on a push, so T-SQL stays `Emulated`, and ClickHouse and Spark stay
`Text`, even though real engines ran them by hand. The versions and results are in
[`ENGINE-TESTS.md`](ENGINE-TESTS.md).

The first three rows are the `VERIFIED` table in
[`crates/cagara-sql/tests/engines.rs`](../crates/cagara-sql/tests/engines.rs), which a
test keeps in step with [`cagara_dialect::DIALECT_NAMES`](../crates/cagara-dialect/src/lib.rs)
(re-exported by `cagara_sql`): a new target has to be added to that list and say which of
the three rows it is. The distinction matters — an emulation proves the SQL *means* the same
thing, not that the target *accepts* it. MariaDB rejects a `GROUPS` frame outright and
refuses a `range` frame with two sort keys, and no amount of translation could have shown
either; see [`ENGINE-TESTS.md`](ENGINE-TESTS.md).

## The capability table

Whether a target can say a construct is **data**, not a family test. `sqlglot-rust`
groups dialects by grammar, and capabilities do not follow grammar: T-SQL shares no
family with MySQL, yet neither has a `GROUPS` window frame, and StarRocks shares
MySQL's family yet the two are classified separately. So every question of the form "does this
dialect have X" goes through one table in
[`crates/cagara-sql/src/dialect.rs`](../crates/cagara-sql/src/dialect.rs), which answers
with one of four values:

| answer | meaning | what the compiler does |
|---|---|---|
| `Native` | the target has it | writes it out |
| `Emulated` | the target lacks it, an equivalent exists | rewrites it (see [Rewritten instead of refused](#rewritten-instead-of-refused)) |
| `Unverified` | the compiler writes it and no run has shown the target accepts it | writes it out — refusing would be indistinguishable from a real refusal — and this file says so |
| `Unsupported` | the target lacks it and there is no equivalent | refuses, naming what to write instead |

The table matches on `Dialect` exhaustively, with no wildcard arm, so a dialect added
to `sqlglot-rust` is a compile error here rather than a new target that silently
inherits whichever family happened to claim it. That is not hypothetical: the
`GROUPS` bug was `fam(d) != Fam::Mysql`, which accepted T-SQL and emitted
`GROUPS BETWEEN 1 PRECEDING AND CURRENT ROW` for a server whose frame syntax is
`{ ROWS | RANGE }`.

| capability | native | emulated | unsupported |
|---|---|---|---|
| exact decimal `avg` | — | PostgreSQL, DuckDB | other targets (including generic ANSI) |
| `FULL [OUTER] JOIN` | everything else | MySQL, StarRocks | — |
| `ROLLUP` / `CUBE` | everything else | SQLite, MySQL, StarRocks, ClickHouse | — |
| `GROUPS` frame | ANSI, PostgreSQL, DuckDB, SQLite, Trino, Presto, Athena, Oracle | — | MySQL, StarRocks, T-SQL, BigQuery, Snowflake, Redshift, Hive, Spark, Databricks, ClickHouse |
| `RANGE` frame | every target whose `NULLS LAST` is native | — | every target that emulates `NULLS LAST` with a second sort key |
| `QUALIFY` | DuckDB, Snowflake, BigQuery | everywhere else (a derived table) | — |
| `FILTER (WHERE …)` | ANSI, PostgreSQL, DuckDB, SQLite, Trino, Presto, Athena, Snowflake, Redshift | everywhere else (`SUM(CASE WHEN …)`) | — |
| `list` / arrays | ANSI, PostgreSQL, DuckDB, Trino, Presto, Athena, Spark, Databricks, ClickHouse, BigQuery | — | everywhere else |
| `json` value | PostgreSQL, DuckDB, Trino, Presto, Athena, Spark, Databricks, ClickHouse, BigQuery, Materialize, RisingWave | — | ANSI |
| exact `DECIMAL(p, s)` | everything else | — | SQLite |

The `RANGE` row is derived rather than listed twice: a dialect needs the second sort
key exactly when its entry in `null_order` says there is no `NULLS LAST` syntax, so
`supports_range_frame` reads that entry instead of keeping a second list that could
disagree with it.

`Unverified` is not a fifth kind of support. It is the honest name for "the spelling
is what this compiler intends and nothing more is known", and the coverage table at the
top of this file is where those targets are listed.

Rust unit tests check generated SQL for selected constructs across these
dialects. Those tests catch regressions in the emitted text, while the differential
tests check query results for the cases in
[`crates/cagara-sql/tests/engines.rs`](../crates/cagara-sql/tests/engines.rs).

CI runs the SQLite and DuckDB half of that suite on every push, from pinned
versions of both shells; the other three engines (PostgreSQL through PGlite, Trino,
MariaDB) are a local run. `CAGARA_ENGINES` picks the engines a run may use, so the
CI job requires the two it installs without failing on the three it does not — see
[`ENGINE-TESTS.md`](ENGINE-TESTS.md).

`list` is the one value type that is not portable. PostgreSQL spells `arrayAgg`, a list literal,
`<>`, `listLength`, `listContains` as `ARRAY[…]`, `ARRAY_AGG`, `||`, `cardinality`, `x = ANY(xs)`,
and DuckDB as `list_value`, `list`, `list_concat`, `len`, `list_contains`; both add a `LATERAL`
subquery over `UNNEST` for `unnest`. A dialect without an array type refuses the query at compile
time with a message naming what needs one. A list is never lowered to JSON text — that would change
the column's type without saying so.

The array *type* is native on Trino/Presto/Athena, Spark/Databricks, ClickHouse and BigQuery as
well, with each target's own functions: `size`/`collect_list`/`element_at`/`array_contains`/`concat`
on Spark, `length`/`groupArray`/`has`/`arrayElement`/`arrayConcat` on ClickHouse, and
`cardinality`/`array_agg`/`element_at`/`contains`/`concat` on Trino. BigQuery uses `[…]`,
`ARRAY_AGG`, `ARRAY_LENGTH`, `value IN UNNEST(xs)`, `SAFE_OFFSET`,
`ARRAY_CONCAT`, and an `UNNEST` whose alias names the element. It has no lambda, so `listMap`,
`listFilter` and `listFlatMap` become correlated `ARRAY(SELECT …)` subqueries; a filtered
`arrayAgg` is `ARRAY_AGG(CASE … IGNORE NULLS)`, the CASE's NULLs being exactly the rows the
predicate rejects. `ARRAY_AGG`'s `ORDER BY` takes no `NULLS LAST` and defaults to NULLS FIRST
ascending, so an ascending `arrayAggBy` key gains a leading `key IS NULL` key and a descending one
drops the clause; ClickHouse's out-of-range subscript is the type's default rather than NULL, so
`listAt` there is guarded and answers NULL. `arrayAggBy` on ClickHouse sorts
`groupArray(tuple(value, key…))` with `arraySort` for an all-ascending key list and
`arrayReverseSort` for an all-descending one (with a leading `isNotNull` flag per key, so the
reverse keeps NULLs last). For a mixed `asc`/`desc` list it ranks each key's sorted distinct values
and sorts once by the rank tuples, negated for a descending key, so both directions and NULLS LAST
fit one sort. Spark and Databricks collect the rows as structs and use `array_sort` with a
comparator, so they take any mix directly. `unnest` is lowered for every list target: ANSI/PostgreSQL/DuckDB use a LATERAL subquery,
Trino/Presto/Athena and BigQuery `CROSS JOIN UNNEST(...)`, ClickHouse `ARRAY JOIN xs AS value`, and
Spark/Databricks `LATERAL VIEW explode(xs) t AS value`.

`listMap`/`listFilter`/`listFlatMap` need the target to give the body a per-element scope (and,
for the flat map, a way to flatten): DuckDB uses
`list_transform`/`list_filter` with the current `lambda x: …`; Trino/Presto/Athena and
Spark/Databricks use `transform`/`filter` with `x -> …`; ClickHouse uses
`arrayMap`/`arrayFilter`/`arrayFlatten(arrayMap(…))` with the lambda first. PostgreSQL, which has no lambda, lowers `listMap`/`listFilter` to an
ordered scalar subquery over `generate_subscripts(xs, 1)` with `array_agg`, and coalesces the
empty result to `'{}'` (array_agg is NULL on no rows), and `listFlatMap` to an ordered
`UNNEST(...) WITH ORDINALITY` plus `array_agg`. ANSI has no lambda either, but standard
`UNNEST(...) WITH ORDINALITY` and `ARRAY_AGG` express the same thing, with `ARRAY[]` as the empty
branch; the flat map chains a second correlated ordered `UNNEST`. BigQuery has no lambda either, so
it uses a correlated array subquery: `ARRAY(SELECT body FROM UNNEST(xs) AS x)` for a map,
`ARRAY(SELECT x FROM UNNEST(xs) AS x WHERE body)` for a filter, and a second correlated `UNNEST`
for a flat map. A list produced by `arrayAgg` in the
same `agg` stage is refused too: the aggregate is not a column yet, and the SQL lambda cannot read
it there.

`json` is an opaque scalar value. `listToJson` is `to_jsonb`/`to_json`/`TO_JSON`/`CAST(… AS JSON)`/
`toJSONString`; `jsonToList` is the target's "an array of JSON values, or NULL" spelling, e.g.
PostgreSQL's `ARRAY(SELECT jsonb_array_elements(js))` under a `jsonb_typeof` check and DuckDB's
`json_extract(js, '$[*]')` under a `json_type` check. Spark/Databricks and ClickHouse can build the
value but not return a nullable array of JSON values, so `jsonToList` refuses; ANSI has no JSON
value and refuses both.

Filtered aggregates are `FILTER (WHERE …)` where the target has the clause —
the ANSI family, SQLite, DuckDB, PostgreSQL, Trino and Snowflake — and the
portable `SUM(CASE WHEN p THEN x END)` where it does not (the MySQL family,
T-SQL, BigQuery, Spark). The choice is made in the dialect pass, from the `Expr`
the aggregate already lowered to, so the two spellings cannot drift apart.

A **format conversion** is the same idea in one place: `parseDate`/`formatDate`
write the format once, in strftime's vocabulary (`%Y %m %d %H %M %S`, `%%`), and
the backend spells both the function and the format per family —

| family | parse | format | format style |
|---|---|---|---|
| PostgreSQL, ANSI, Snowflake | `TO_DATE(s, fmt)` / `TO_TIMESTAMP(s, fmt)` | `TO_CHAR(d, fmt)` | `YYYY MM DD HH24 MI SS` |
| DuckDB, BigQuery | `STRPTIME` / `PARSE_DATE` | `STRFTIME` / `FORMAT_DATE` | `%Y %m %d %H %M %S` |
| Trino, MySQL | `DATE_PARSE` / `STR_TO_DATE` | `DATE_FORMAT` | `%Y %m %d %H %i %s` |
| Spark | `TO_DATE(s, fmt)` | `DATE_FORMAT` | Java `yyyy MM dd HH mm ss`, `EEE`/`EEEE` |
| SQLite, T-SQL | `DATE()`/`CAST` on a rebuilt ISO string | `STRFTIME` / `FORMAT` | `%Y…` / .NET `yyyy…` |

The middle column differs for a reason worth stating: MySQL's format language
(which Trino's `date_parse` follows) reads `%i` for minutes and `%M` for the
month's *name*, so passing a C-style format through unchanged would silently
parse a minute as a month name. Translating is what makes one `formatDate`
mean one thing everywhere. A specifier the language does not define is a compile
error, and the format must be a literal — it is compiled in.

T-SQL's `FORMAT` is the one target with a second vocabulary rather than a second
spelling: it reads **.NET** custom patterns, where a weekday is `ddd`/`dddd` (Java's
`EEE`/`EEEE` is copied literally — `dayName` returned `EEEE` on SQL Server 2022),
a literal percent is `'%'` (`%%` made `FORMAT` answer NULL), and there is no
day-of-year token at all. `%j` is therefore decomposed for T-SQL into
`RIGHT('00' + CAST(DATEPART(DAYOFYEAR, x) AS VARCHAR(3)), 3)` and joined with `+` —
not `CONCAT`, which reads NULL as an empty string and would turn a NULL date into
text. The rest of the format stays one `FORMAT` per run.

SQLite and T-SQL have no format *parser* (SQLite reads ISO strings only, T-SQL's
`PARSE` is culture-driven) — and the language does not follow them, because a function
that compiles on one `--dialect` and not another makes the language's surface depend on
the target. The format is a compile-time literal, so it is **decomposed** instead of
refused:

- **Parsing** rebuilds the ISO string from fixed-width slices of the input. `%Y%m%d`
  becomes `SUBSTR(s,1,4) || '-' || SUBSTR(s,5,2) || '-' || SUBSTR(s,7,2)`, handed to
  `DATE()`/`DATETIME()` on SQLite and to `CAST(… AS DATE)` on T-SQL. That covers the
  numeric vocabulary, which is what a machine-written date uses; a *name* has no fixed
  width and is the one thing still refused, with a message saying so.
- **Formatting** on SQLite concatenates literal text with one single-specifier
  `strftime` per numeric field, and a `CASE` per name — SQLite's `strftime` has no
  `%b %B %a %A` and answers NULL rather than failing, so `monthName`/`dayName`/
  `monthAbbrev`/`dayAbbrev` are a `CASE` over the month or weekday number. Every other
  target prints the name directly.

PostgreSQL's `TO_CHAR` is the other direction of the same problem: `Month`/`Day`
blank-pad to nine characters, so the translation uses the unpadded `FMMonth`/`FMDay` —
otherwise `formatDate "%B %d"` would be `February  29` on PostgreSQL alone.

Other functions that hide an engine rule behind one spelling, none of which the language
follows:

| function | the divergence | what the language does |
|---|---|---|
| `like` | SQLite's `LIKE` is case-insensitive for ASCII unless the connection sets `PRAGMA case_sensitive_like`; the MySQL family follows the column collation, which is usually case-insensitive | SQLite gets a `GLOB` with the pattern translated (`%`→`*`, `_`→`?`, literal `*`/`?`/`[` escaped), because `GLOB` is the case-sensitive matcher SQLite has. The MySQL family keeps `LIKE`: forcing a binary collation there is not written yet, so a case-insensitive column makes `like` behave like `ilike` on MariaDB |
| `lpad`, `rpad` | SQLite has neither `LPAD` nor `RPAD`, and SQL Server 2022 has neither either | SQLite: `HEX(ZEROBLOB(n))` is `0` repeated `2n` times, so replacing each `0` with the fill gives the padding and `SUBSTR` takes the missing part. T-SQL: `RIGHT(REPLICATE(fill, n) + s, n)` for `lpad`, `LEFT(s + REPLICATE(fill, n), n)` for `rpad`, with the length measured as `LEN(s + 'x') - 1` because `LEN` ignores trailing spaces |
| `ln`, `log2` | SQL Server has neither `LN` nor `LOG2` | `LOG(x)` for the natural log and `LOG(x, 2)` for base 2; `logBase` also swaps to value-first there and on BigQuery, whose two-argument `LOG` reads the value first |
| `chr`, `repeat` | SQL Server spells them `CHAR` and `REPLICATE` | the intrinsic picks the name; measured on SQL Server 2022 with "not a recognized built-in function name" for the other spelling |
| a `timestamp` | T-SQL's `TIMESTAMP` is `ROWVERSION`, not a civil timestamp | every timestamp cast is `DATETIME2`; measured as "Explicit conversion from data type timestamp to date is not allowed" |
| `random` | SQLite's `random()` returns an integer | mask to 31 bits and divide by `2147483648.0`; even the largest masked value is strictly below `1` |
| `reverse` | SQLite has no `REVERSE` | a scalar subquery carrying its own `WITH RECURSIVE`, walking the characters from the end |
| `try*` | SQLite's `CAST('abc' AS INT)` is `0`, not an error; PostgreSQL has no `TRY_CAST` and raises | a validation before the cast — `TRIM(x,'0123456789')` on SQLite, a regex on PostgreSQL |
| `listAt` | PostgreSQL needs `(ARRAY_AGG(id))[2]`, and unparenthesised `[2]` is a syntax error there | the subscript is built around a parenthesised inner expression |

When a later stage reads a projected `random`, it reads a column of a derived
table rather than substituting the draw into every use. SQLite and the MySQL
family get a zero offset if there is no offset already: this keeps the engine
from merging the derived table back into the outer query. A final projection
with no consumer needs no such boundary.

## ClickHouse

ClickHouse is close enough to ANSI to share its family, and it changes the *meaning* in
two places where the spelling is fine, so every generated statement ends with
`SETTINGS join_use_nulls = 1, prefer_column_name_to_alias = 1`. With the first, the
null-extended side of a left/right/full join is NULL instead of the type's default
(`0`, `''`), which is what `countOf` and a filter read. With the second, an identifier
resolves to the input column before an alias declared earlier in the same `SELECT`;
without it `SELECT a AS id, id AS a` is a cyclic-alias error and
`SELECT round(a / 3) AS a` reads the output.

The rest is spelling, measured on 24.8:

- a bare `UNION` is rejected, so `UNION DISTINCT` is written;
- `/` is float division, so `CAGARA_IDIV` uses `intDiv`;
- `CHR` is `char`; `STRPOS` is ClickHouse's haystack-first `position` (0.13.0 writes
  the argument order); two-argument `log` does not exist, so `logBase` is the ratio
  of natural logarithms;
- `EXTRACT(part FROM x)` covers `YEAR` … `MILLISECOND`, but 24.8 rejects
  `WEEK`, `DOW`, `DOY` and `EPOCH`; Cagara spells every field with the `to*`
  family (`toYear`, `toDayOfWeek`/`toISOWeek`, …), truncation with
  `toStartOf*`, and arithmetic with `dateAdd`/`dateSub`; `DATE_ADD`,
  `DATE_SUB`, `TIMESTAMPADD` and `DATE_TRUNC` are also valid there;
- a grouping set's missing key is the type's default, not NULL, and a plain key beside
  `ROLLUP` is an error, so grouping sets are enumerated into `UNION ALL`;
- `GROUPS` frames and correlated subqueries are refused. `markExists` (and therefore
  `semiJoin`/`antiJoin`) lowers to a correlated `EXISTS`; ClickHouse answers
  "Resolve identifier … from parent scope only supported for constants and CTE", so the
  query is refused rather than sent.

## Spark, Databricks and Hive

The Hive family reads a backslash as an escape and does **not** read the standard
doubled quote: measured on Spark 3.5.3, `SELECT 'it''s'` is `'it'` and `'s'` side by
side (concatenation), not `it's`. A quote inside a literal is written `'` there, the
same spelling BigQuery uses. Spark and Databricks also have no `GROUPS` frame — the
frame units are `ROWS` and `RANGE` — so that frame is refused.

## Rewritten instead of refused

A construct the target cannot spell is **rewritten into equivalent SQL** wherever an
equivalent exists, so the language does not change with `--dialect`. Two are:

- `fullJoin` on the MySQL family. MySQL has only `LEFT`/`RIGHT` joins, so the join
  becomes `(l LEFT JOIN r ON p) UNION ALL (r` with no match`)`, and the second branch
  is an anti-join on the same predicate with the sides exchanged rather than
  `RIGHT JOIN … WHERE <some left column> IS NULL`. The anti-join is what makes it
  exact. The `IS NULL` test has to name a column, and is only correct if that column
  is non-NULL on every matched row — which no general predicate promises. Measured on
  SQLite with a matched pair whose left `name` is NULL, the `IS NULL` form returned
  that row twice; the anti-join returned it once, exactly as `FULL JOIN` did.
- `rollup`/`cube` on SQLite and the MySQL family. Grouping sets are a family of key
  lists — `ROLLUP(a, b)` is `{(a, b), (a), ()}` — so the rewrite enumerates them: one
  `agg` per set over the same input, `UNION ALL`ed, with the excluded keys written as
  NULL. Two shapes in one clause are their cross product, which is what the clause
  means. MySQL's `WITH ROLLUP` is *not* used: it rolls up the whole key list and
  cannot be combined with `ORDER BY`.

Both rewrites are in [`crates/cagara-sql/src/emulate.rs`](../crates/cagara-sql/src/emulate.rs)
and produce ordinary relational algebra, so the lowerer sees nothing new.

Prefer an equivalent spelling; refuse an operation rather than silently changing
its result type or losing precision:

- An empty `inList []` lowers to a constant `FALSE` (or `TRUE` when negated), because
  SQL has no empty `IN ()` anywhere.
- A `decimal` on SQLite, which has no exact numeric type, is
  refused rather than rewritten — a binary float wearing the type's name would be the
  exact failure the type exists to prevent, and there is no fixed-point representation to
  emit instead. That refusal names the target and the alternative.
- Decimal `avg` must fit the input scale exactly. DuckDB and PostgreSQL check this
  with exact arithmetic; other targets refuse it. A half cent at scale 2 is an
  error, not NULL (which means no non-NULL inputs).

The **formatting-only** specifiers in a `parseDate` format — the names `%b`/`%B`,
`%a`/`%A` and the day of the year `%j` — are refused on every target, not accepted on the
ones whose parser happens to read them. A name has no fixed width, so SQLite and T-SQL —
which have no format parser and rebuild the value from fixed-width slices — could not
read one back, and `%j` carries no year, which the targets default differently; a program
that compiled for one `--dialect` and not another would make the language's surface
depend on the target. That is the one gap the decomposition left, and closing it at the
front door is cheaper than a per-target difference. `formatDate` still takes all of
them, where the backend spells each in the target's own function.

`toInt`, `toFloat`, `tryInt`, and `tryFloat` cast to the language's widths
rather than the engine's default `INT`/`FLOAT`: the integer target is `BIGINT`
and the float target is a 64-bit double in the target's spelling
(`DOUBLE PRECISION`, `DOUBLE`, `FLOAT`, or `FLOAT64`). `toInt` of a float also
truncates toward zero in every dialect, rather than inheriting PostgreSQL or
MySQL rounding from a plain cast.

When targeting another engine, inspect the generated SQL and run representative
queries against that engine, especially if they use dates, string functions,
integer division, null ordering, or T-SQL-specific boolean handling. Add a
dialect rewrite and an expected-output or engine test when Cagara needs a
different intrinsic spelling or semantic adjustment.

## Bind placeholders

`--bind` emits a `(param "name" : t)` use as the target's placeholder rather than
its value. The spelling is the target's:

| target | placeholder |
|---|---|
| PostgreSQL, Redshift, DuckDB | `$1` |
| SQLite | `?1` |
| Oracle | `:1` |
| T-SQL, BigQuery | `@p1` |
| every other target | refused |

The placeholder carries its number (or name), which is what lets the parameter
list be ordered by name independently of where the text puts each occurrence. A
target whose only spelling is a bare positional `?` — MySQL, Snowflake,
Trino/Presto/Athena, Spark/Databricks/Hive, ClickHouse — refuses `--bind` with a
message naming `--param` as the way to inline the value: renumbering a positional
placeholder would be a guess about the client's API, not a fact about the SQL.

## Why the date and string intrinsics are spelled in Rust

It is tempting to write the prelude's date and string operations as ANSI SQL
and let `sqlglot-rust` transpile them. The pinned version (**0.13.2**) now does
most of it: `POSITION`/`STRPOS` take each target's function and argument order,
SQLite gets `CURRENT_TIMESTAMP`, `GREATEST`/`LEAST` and a `STRFTIME`-based
`EXTRACT` (including ClickHouse's `to*` forms and `dateDiff`), date arithmetic
keeps its operand on PostgreSQL and the Hive family, the date
format/truncation functions are chosen per target, and a `CAST` target is
spelled in each target's own type names (`SIGNED`, `INTEGER`, `INT64`, `FLOAT64`, `FLOAT`,
`NUMERIC`, `DOUBLE PRECISION`, `NUMBER(19)`, `BINARY_DOUBLE`). That is why
`CAGARA_STRPOS` and `CAGARA_NOW` were deleted: the prelude writes `STRPOS($2,
$1)` and `CURRENT_TIMESTAMP`, and the backend spells them.

What still needs a Rust intrinsic is the residue:

- **A date's type after arithmetic or truncation.** The SQL type is not the
  Cagara type: PostgreSQL's `d + INTERVAL` and `DATE_TRUNC` answer a timestamp,
  Spark's `DATE_TRUNC` does too, and SQLite's `CAST(… AS DATE)` is numeric
  affinity rather than a date. Cagara's `date` result has to stay a `date`, so
  the intrinsic chooses the target's form *and* its cast; a single template
  cannot. ClickHouse is the same problem from the other side: it has no
  `TIMESTAMP` type, so `dateAdd`/`toStartOf*` are used to keep the operand's own
  date/time type without a cast.
- **The format vocabulary.** `parseDate "%Y-%m-%d"`, `formatTimestamp`, and the
  other two pattern functions are a language-level vocabulary that is translated
  once for every target. SQLite and T-SQL have no format-driven parser at all,
  so the intrinsic slices the literal format instead; a template cannot.
- **A template can only spell one piece of text.** The prelude's `try*`
  functions call a `CAGARA_*` intrinsic rather than writing
  `sql "TRY_CAST($1 AS BIGINT)"`, because the two targets without `TRY_CAST`
  need *different* emulations and a template cannot branch. (It is not a parser
  limitation: sqlglot reads `TRY_CAST(x AS INT)` as `Expr::TryCast` correctly.)

  Two targets do not have the clause at all:

  - **SQLite** has no `TRY_CAST`, and `CAST('abc' AS INT)` there is `0` rather
    than an error, so no guard can turn a failed cast into NULL without also
    turning every other unparseable value into a silent `0`. The intrinsic
    emulates it by *validating* first — `TRIM(x, '0123456789')` is empty exactly
    when `x` is all digits — so `CAST` only runs on input that would succeed.
  - **PostgreSQL** has no `TRY_CAST` either — `TRY_CAST(x AS DATE)` is a syntax
    error there, measured on PGlite and on 16.4, not a NULL — and there the
    intrinsic emulates it with a shape test (`x ~ '^…$'`) beside the cast,
    because `pg_input_is_valid` needs PostgreSQL 16 and this project does not
    require it. The generic
    `ansi` target keeps `TRY_CAST` as the loose spelling.

  A template that spells `TRY_CAST` itself is refused at compile time on both
  targets, with a message saying which of the two to use instead. Letting it
  through would emit SQL the server rejects — measured: `sqlite> SELECT
  TRY_CAST('abc' AS INTEGER);` is `Parse error: near "AS": syntax error`.
- **Widths and spellings.** `CAGARA_TO_INT` and `CAGARA_TO_FLOAT` still pick
  the language's widths (64-bit `int`, a 64-bit double) rather than the engine's
  default `INT`/`FLOAT`, but the *names* those widths are written with now come
  from sqlglot: `BigInt`/`Double` become `SIGNED`, `INTEGER`, `INT64`, `FLOAT`,
  `REAL`, `FLOAT64`, `BINARY_DOUBLE` or `DOUBLE PRECISION` as the target says.
  Cagara keeps one override, `DOUBLE PRECISION` for its own portable `ansi`
  output, because the standard spelling is what portable SQL means.
  `CAGARA_TRUNC_INT` truncates toward zero, which is Cagara's definition rather
  than any one target's `CAST`. The `date` versus `timestamp` distinction in the
  date names is likewise the language's static type, not an SQL spelling.
- **A decimal cast where the target cannot state a precision.** BigQuery's
  `NUMERIC` is exact but fixed at 38 digits with 9 after the point, and its
  `CAST` accepts only the bare name. `toDecimal p s` therefore cannot be written
  there, and dropping `(p, s)` would keep more fractional digits than the
  language type promises, so the cast is refused with a message rather than
  approximated. A `decimal p s` column is still readable on BigQuery; the limit
  is the cast, not the type. (SQLite is refused for the opposite reason: its
  `NUMERIC` affinity is not exact at all.)

Re-parsing can still corrupt dialect-specific text: a `sql` template is parsed
by sqlglot and then rewritten for the target, so dialect-specific text does not
survive, and SQLGlot has no raw expression node that would let arbitrary text
through untouched. This is why a target's own spelling is built as an
expression tree in Rust rather than pasted into a template.

A `CAGARA_*` call the backend does not recognize is a compile error rather than
SQL that the engine would reject.

**What remains is a backlog of upstream fixes, not of sqlglot's design.** Python
sqlglot (30.37.0) already generates several of the spellings on the list above;
the port's README states parity with Python as its goal.
[`SQLGLOT-UPSTREAM.md`](SQLGLOT-UPSTREAM.md) is the measured list — `TRY_CAST`,
`REPEAT`/`LEFT`/`RIGHT`, SQLite interval arithmetic and `MOD`/`DIV` — with the
intrinsic each item retires. When
a fix lands, the intrinsic is deleted and the prelude writes the ANSI construct.

The exceptions that are Cagara's own semantics — exact decimal averages, the
truncation direction of `int` division, the `date`/`timestamp` distinction in a
template's name, the format vocabulary, and which targets may hold a `list` —
stay in this crate by design and are not proposed upstream.
