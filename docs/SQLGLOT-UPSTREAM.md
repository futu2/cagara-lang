# Upstreaming the `CAGARA_*` translations to sqlglot-rust

**A dated work list, not a specification.** Re-measured 2026-12-11 on cagara
`HEAD` (`sqlglot-rust = "=0.13.2"`), comparing against Python **sqlglot
30.37.0** as the parity oracle. Tick items off as they land; when the list is
empty, delete it.

## The rule

`CAGARA_*` is a downstream FFI vocabulary: prelude templates name an operation,
and `crates/cagara-sql/src/intrinsics.rs` spells it per dialect. Nothing with that
name should ever be proposed upstream. What *can* be proposed is the **general
translation** underneath it — "this ANSI construct must become this SQL on
dialect D" — as a parser/generator fix with engine-verified tests.

The acceptance argument is proven six times over: PRs
[#43](https://github.com/protegrity/sql-glot-rust/pull/43),
[#46](https://github.com/protegrity/sql-glot-rust/pull/46)–[#56](https://github.com/protegrity/sql-glot-rust/pull/56),
[#61](https://github.com/protegrity/sql-glot-rust/pull/61) and
[#62](https://github.com/protegrity/sql-glot-rust/pull/62) were merged and
released. The port's README states that it targets the 30 dialects of Python
sqlglot, so **"Python sqlglot generates X here"** is the strongest possible
justification.

## How to submit

- One **family** per PR, one branch, tests for every changed row. Larger PRs
  are fine when the rows share one generator arm; say in the description which
  parts are independently reviewable.
- Cite the Python output for every changed row and run the real engines the
  project already uses (PGlite, DuckDB, SQLite, MariaDB, Trino, ClickHouse).
  Where no local engine exists, say so and mark the row as text-checked rather
  than measured.
- Tests: `tests/test_transpile.rs` (or `tests/test_dialects.rs`) with
  `(sql, read, write, expected)` rows. Keep the existing style.
- Run what `CONTRIBUTING.md` asks: `cargo fmt --all`, `cargo clippy --locked
  --all-targets --all-features -- -D warnings`, `cargo test --locked`.
- Do not mention Cagara or `CAGARA_*` in the PR text. Say what the ANSI construct
  means and why the old output is wrong on the named engine.

## Where the code is (0.13.2)

| what | where |
|---|---|
| typed date/string/aggregate nodes → SQL | `src/generator/sql_generator.rs`, `gen_typed_function`; date diffs in `src/generator/date_diff.rs` |
| data types inside `CAST` | `src/generator/sql_generator.rs`, `gen_data_type_impl(_, for_cast)` |
| generic function-name mapping | `src/dialects/mod.rs` (~1825 `SUBSTR`, ~1903 `POSITION`/`CHARINDEX`) |
| time helpers | `src/dialects/time.rs` |
| standalone expression parsing | `src/parser/sql_parser.rs`, `parse_expression` |
| tests | `tests/test_transpile.rs`, `tests/test_dialects.rs` |

## Landed in 0.13.2

| item | PR | what 0.13.2 does | Cagara |
|---|---|---|---|
| dialect rewriting inside nested blocks | [#64](https://github.com/protegrity/sql-glot-rust/pull/64) | `transform` rewrites every query block (CTE bodies, derived tables, set-operation branches, expression subqueries) and every expression slot (projection, `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY`, `JOIN … ON`, `QUALIFY`, window definitions, pagination); containers such as `CASE` are traversed, and identifier quoting happens in the same pass | `dialect.rs` calls `transform` once per statement instead of once per block; `block()` still recurses because it lowers the `CAGARA_*` intrinsics per block, and a small walk respells Trino pagination after the transform |

The release also contains a T-SQL `SIMILAR TO`/`ILIKE` and null-`||`
correctness fix that was not proposed from this list; Cagara's T-SQL output is
unchanged by it in the test suite.

## Landed in 0.13.1

Both of these were opened from this list, reviewed, merged and released.

| item | PR | what 0.13.1 does now | Cagara |
|---|---|---|---|
| ClickHouse `EXTRACT`/`DATEDIFF` | [#61](https://github.com/protegrity/sql-glot-rust/pull/61) | `WEEK` → `toISOWeek`, `DOW` → `toDayOfWeek(x, 2)` (0 = Sunday), `DOY` → `toDayOfYear`, `EPOCH` → `toDecimal128(toDateTime64(…), 6)`, non-elapsed `DATEDIFF` → `dateDiff`; fractional and Sunday/ISO week modes are explicit, and MySQL's elapsed `TIMESTAMPDIFF` stays refused | **`CAGARA_PART_*` has one arm**: the typed `EXTRACT` (plus PostgreSQL's `::INT` and SQLite's integer second); `daysBetween` compiles on ClickHouse |
| `CAST` type spelling | [#62](https://github.com/protegrity/sql-glot-rust/pull/62) | MySQL/SingleStore `SIGNED`, SQLite `INTEGER`/`REAL`, BigQuery `INT64`/`BOOL`/`FLOAT64`, T-SQL `FLOAT`/`BIT`, Oracle `NUMBER(19)`/`BINARY_DOUBLE`, PostgreSQL family `DOUBLE PRECISION`; DDL keeps the declared type, and a parameterized BigQuery `NUMERIC` cast is refused | **`int_type` and `float_type` are gone**; only an ANSI `DOUBLE PRECISION` word stays, and a BigQuery `toDecimal` is refused in the language's terms |

The 0.13.1 release also made ClickHouse string-literal escaping consistent and
kept function-name case, which Cagara relies on for `char`.

## Landed in 0.13.0

The four PRs before those.

| item | PR | what 0.13.0 does | Cagara |
|---|---|---|---|
| `POSITION`/`STRPOS` | #53 | each target's function and argument order, ClickHouse's haystack-first `POSITION` included | **`CAGARA_STRPOS` retired** |
| SQLite `CURRENT_TIMESTAMP` | #53 | bare keyword, not `NOW()` | **`CAGARA_NOW` retired** |
| SQLite `GREATEST`/`LEAST` | #53 | `MAX`/`MIN` over rotating `COALESCE`s | upstream-only; Cagara composes from `>=` |
| SQLite/MySQL `EXTRACT`, DOW/DOY | #53 | `STRFTIME` rewrite; MySQL `DAYOFWEEK`/`DAYOFYEAR`; numbering per target | folded into the 0.13.1 ClickHouse fix above |
| postfix cast of an operator | #54 | PostgreSQL family uses `::` only for primaries | unblocked |
| Spark/Hive date arithmetic | #54 | `TIMESTAMPADD`/interval forms that keep the time | unblocked; the date-vs-timestamp result stays |
| date format/parse | #55 | each target's function and argument order | the language's pattern vocabulary stays |
| `DATE_TRUNC` | #55 | MySQL/SQLite/BigQuery/T-SQL forms | the date-preserving result stays |
| `NULLS FIRST/LAST` | #56 | `CASE` key where the default disagrees | Cagara's `emulate.rs` rule removed |
| `FULL OUTER JOIN` on MySQL | #56 | refused (checked transpilation) | `emulate.rs` replaces the refusal |

## What is still Cagara's, measured on 0.13.2

| gap | 0.13.2 | Python 30.37.0 | why the name stays |
|---|---|---|---|
| a date's type after arithmetic or truncation | PostgreSQL's `d + INTERVAL` and `DATE_TRUNC` answer a timestamp, Spark's `DATE_TRUNC` does too, SQLite's `CAST(… AS DATE)` is numeric affinity, and ClickHouse has no `TIMESTAMP` type | casts/`TRUNC` where the target has them | the intrinsic keeps the checker's `date`/`timestamp`; a single template cannot |
| T-SQL's civil timestamp | `DataType::Timestamp` still renders the `TIMESTAMP` token, which is `ROWVERSION` on SQL Server | `DATETIME2` for a temporal cast | `CAGARA_TO_TIMESTAMP`/`TRY_TIMESTAMP` choose `DATETIME2` |
| format patterns | the function is right, but patterns are read in the target's own syntax; SQLite and T-SQL parse refuse | same | Cagara's language-level pattern vocabulary is translated once |
| `TRY_CAST` | passed through everywhere | MySQL/SQLite `CAST` with a warning; PostgreSQL left alone | Cagara's contract is NULL on failure: SQLite validates first, PostgreSQL uses a shape regex |
| a parameterized BigQuery decimal cast | refuses it (checked transpilation) | silently drops `(p, s)` to `NUMERIC` | Cagara refuses earlier, in terms of `decimal p s`, and keeps `decimal` columns readable |
| ANSI's portable double word | `DOUBLE` for an unspecified target | `DOUBLE PRECISION` | one spelling stays for Cagara's own `ansi` output |
| `REPEAT`, `LEFT`, `RIGHT` | T-SQL `REPEAT`, Trino `LEFT`, and SQLite keeps all three | mapped; SQLite still has no `REPEAT` | SQLite's exact `hex(zeroblob())` grow and `SUBSTR` arms stay (PR 1 below removes the T-SQL/Trino/Hive names) |
| SQLite interval arithmetic | `DATE '2024-01-01' + INTERVAL '1' DAY` left unchanged (invalid) | `DATE(DATE('…'), '1 DAY')` | the `CAGARA_ADD_*` SQLite arm |
| `MOD` / `DIV` | passes through; `DIV` becomes float division | target-specific spellings | Cagara keeps truncated-division semantics; the spelling could move upstream |
| `LENGTH`, `LPAD`/`RPAD`, `ASCII`/`CHR`, `LOGBASE`/`LOG2`/`LOG10` | partial name map | broader table | P2; small target-specific spellings with an engine test |
| `daysBetween`'s literal cast | the typed `DateDiff` is right | — | `CAGARA_DAYS_BETWEEN` only casts a string literal where Trino, Spark and BigQuery do not coerce one |

## Recommended next PRs

In impact order, measured on this tree. "Impact" is what the landed PR would
let Cagara stop spelling in Rust.

| order | PR | what 0.13.2 does | Python | impact |
|---|---|---|---|---|
| 1 | `REPEAT`/`LEFT`/`RIGHT` (**submitted**) | T-SQL `REPEAT`, Trino `LEFT`, SQLite unchanged | mapped; SQLite still has no `REPEAT` | T-SQL `REPEAT`, and Trino/Hive `LEFT`/`RIGHT`, can be delegated; SQLite keeps its emulation |
| 2 | `TRY_CAST` on MySQL/SQLite/PostgreSQL | passes through | `CAST` + warning; SQLite `CAST` is `0`, so a guard is needed | retires `CAGARA_TRY_*`; needs a typed node rather than a spelling |
| 3 | T-SQL `CAST(x AS TIMESTAMP)` | emits `TIMESTAMP`, which is `ROWVERSION` | `DATETIME2` | retires the T-SQL half of `CAGARA_TO_TIMESTAMP` |
| 4 | `MOD`/`DIV` spelling | unchanged / float division | target-specific | retires the spelling half of `CAGARA_MOD`/`IDIV` |
| 5 | SQLite interval arithmetic | unchanged (invalid) | `DATE(x, 'n unit')` | retires part of `CAGARA_ADD_*` |

The first is open as
[`feat/left-right-repeat`](https://github.com/futu2/sql-glot-rust/compare/master...futu2:feat/left-right-repeat):
it maps Presto/Trino `LEFT`/`RIGHT` to `SUBSTR`, Hive's to `SUBSTRING`, and
T-SQL `REPEAT` to `REPLICATE`, all matching Python. It deliberately leaves
SQLite alone, so Cagara's SQLite emulations stay after it lands.

`LEFT`, `RIGHT` and `REPEAT` are small and measured: SQLite's `LEFT` is
`SUBSTR` with the negative-length arm preserved, its `RIGHT` is `SUBSTR` from
the end, and its `REPEAT` is `replace(hex(zeroblob(n)), '00', s)` — all three
were executed there. The remaining date family (`ADD`, `TRUNC`) is not an
upstream gap; it is the `date`/`timestamp` result type, which would be a
type-system change rather than a translation.

## Not for upstream (Cagara semantics — keep)

- `CAGARA_EXACT_AVG(x, scale)`: exact decimal average plus inexact detection is a
  language policy, not a translation.
- The truncation *semantics* of `CAGARA_IDIV`/`CAGARA_TRUNC_INT`.
- `date` vs `timestamp` in the ADD/TRUNC/PART names: that is Cagara's static type;
  upstream only needs `CAST(... AS DATE/DATETIME)` to be right.
- The language-level date **format vocabulary** and the refusal of a parse on a
  target that has no parser.
- `list` capability refusals: Cagara's `dialect.rs` decides which targets can hold
  a `list`; sqlglot has no such type.

## End state

| family | spellings now | after the list |
|---|---|---|
| `ADD_*`, `TRUNC_*` | ~25 generated names | stay (result type) |
| `PART_*` | 0 arms per target: one typed `EXTRACT` plus two integer corrections | 0 |
| `DAYS_BETWEEN` | 1 | 1 (literal cast only) |
| `TO_*`, `TRY_*` | ~9 | ~1 (`TRUNC_INT`, kept for its semantics) |
| date parse/format | 4 | 4 (language pattern vocabulary) |
| strings (`LEFT`, `RIGHT`, `REPEAT`, `LENGTH`, `LPAD`, `RPAD`, `LIKE`, `ILIKE`) | 8 | ~5 after PR 1 (`LIKE`/`ILIKE`, T-SQL `LENGTH`, SQLite's three) |
| `NOW`, `STRPOS` | 0 | 0 (landed) |
| `LOGBASE`, `LOG2`, `LOG10`, `ROUND` | 4 | 0–2 |
| lists (`LIST`, `ARRAY_AGG`, `LIST_*`) | 7 | 7 (capability checks stay) |
| `EXACT_AVG` | 1 | 1 |
