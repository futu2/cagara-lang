# Upstreaming the `CAGARA_*` translations to sqlglot-rust

**A dated work list, not a specification.** Re-measured 2026-12-06 on cagara
`HEAD` (`sqlglot-rust = "=0.13.0"`), comparing against Python **sqlglot
30.37.0** as the parity oracle. Tick items off as they land; when the list is
empty, delete it.

## The rule

`CAGARA_*` is a downstream FFI vocabulary: prelude templates name an operation,
and `crates/cagara-sql/src/intrinsics.rs` spells it per dialect. Nothing with that
name should ever be proposed upstream. What *can* be proposed is the **general
translation** underneath it — "this ANSI construct must become this SQL on
dialect D" — as a parser/generator fix with engine-verified tests.

The acceptance argument is proven four times over: PRs
[#43](https://github.com/protegrity/sql-glot-rust/pull/43) and
[#46](https://github.com/protegrity/sql-glot-rust/pull/46)–[#56](https://github.com/protegrity/sql-glot-rust/pull/56)
were merged and released. The port's README states that it targets the 30
dialects of Python sqlglot, so **"Python sqlglot generates X here"** is the
strongest possible justification.

## How to submit

- One **family** per PR, one branch, tests for every changed row. Larger PRs
  are fine when the rows share one generator arm; say in the description which
  parts are independently reviewable.
- Cite the Python output for every changed row and run the real engines the
  project already uses (PGlite, DuckDB, SQLite, MariaDB, Trino). Where no local
  engine exists, say so and mark the row as text-checked rather than measured.
- Tests: `tests/test_transpile.rs` (or `tests/test_dialects.rs`) with
  `(sql, read, write, expected)` rows. Keep the existing style.
- Run what `CONTRIBUTING.md` asks: `cargo fmt --all`, `cargo clippy --locked
  --all-targets --all-features -- -D warnings`, `cargo test --locked`.
- Do not mention Cagara or `CAGARA_*` in the PR text. Say what the ANSI construct
  means and why the old output is wrong on the named engine.

## Where the code is (0.13.0)

| what | where |
|---|---|
| typed date/string/aggregate nodes → SQL | `src/generator/sql_generator.rs`, `gen_typed_function`; date diffs in `src/generator/date_diff.rs` |
| data types inside `CAST` | `src/generator/sql_generator.rs`, `gen_data_type` |
| generic function-name mapping | `src/dialects/mod.rs` (~1825 `SUBSTR`, ~1903 `POSITION`/`CHARINDEX`) |
| time helpers | `src/dialects/time.rs` |
| standalone expression parsing | `src/parser/sql_parser.rs`, `parse_expression` |
| tests | `tests/test_transpile.rs`, `tests/test_dialects.rs` |

## Landed in 0.13.0

All four PRs came out of this list. The review passes also tightened the
emulation and made checked transpilation refuse rather than write SQL a target
cannot run.

| item | PR | what 0.13.0 does now | Cagara |
|---|---|---|---|
| 0.4 `POSITION`/`STRPOS` | #53 | each target's function and argument order: `LOCATE`, `INSTR`, `CHARINDEX`, `POSITION … IN`, `STRPOS`; ClickHouse's haystack-first `POSITION` included | **`CAGARA_STRPOS` retired**; `strpos` writes `STRPOS($2, $1)` |
| 0.5 SQLite `CURRENT_TIMESTAMP` | #53 | bare keyword, not `NOW()` | **`CAGARA_NOW` retired**; `currentTimestamp` writes `CURRENT_TIMESTAMP` |
| 0.10 SQLite `GREATEST`/`LEAST` | #53 | `MAX`/`MIN` over the rotating `COALESCE`s, preserving NULL-skipping | upstream-only; Cagara composes from `>=`, no name to delete |
| 1.7 SQLite/MySQL `EXTRACT`, DOW/DOY | #53 | `STRFTIME` rewrite with ISO week; MySQL `DAYOFWEEK`/`DAYOFYEAR`; Trino/Spark/BigQuery/Snowflake numbering | intrinsic stays only because of ClickHouse |
| 0.8 postfix cast of an operator | #54 | PostgreSQL family uses `::` only for primaries, `CAST(…)` for operators | unblocked; the intrinsic keeps its type-preserving casts |
| 0.9 Spark/Hive date and timestamp arithmetic | #54 | `TIMESTAMPADD`/interval forms that keep the time; Hive refuses what it cannot express | unblocked; Spark still needs the date-vs-timestamp choice |
| 1.2 `DATE_FORMAT`/`STR_TO_DATE` | #55 | each target's function and argument order; Trino gets MySQL patterns | the **format vocabulary** and parse/format refusal stay |
| 1.3 `DATE_TRUNC` | #55 | MySQL/SQLite/BigQuery/T-SQL forms; Hive refuses a timestamp | the date-preserving and ClickHouse forms stay |
| 1.5 `NULLS FIRST/LAST` | #56 | MySQL/T-SQL `CASE` key where needed, dropped where the default agrees | Cagara's `emulate.rs` rule can be removed |
| 1.6 `FULL OUTER JOIN` on MySQL | #56 | refused (checked transpilation), not emitted | Cagara's `emulate.rs` rewrite can replace the refusal |

`daysBetween` already builds the typed `DateDiff` (0.12.0); the `CAGARA_DAYS_BETWEEN`
name survives only to cast a *string literal* operand where Trino, Spark and
BigQuery do not coerce one.

## What is still Cagara's, measured on 0.13.0

| gap | 0.13.0 | Python 30.37.0 | why the name stays |
|---|---|---|---|
| ClickHouse `EXTRACT` fields | `EXTRACT` works for `YEAR` … `MILLISECOND`; 24.8 rejects `WEEK`, `DOW`, `DOY` and `EPOCH` | Python leaves all four as `EXTRACT`, which 24.8 also rejects | the intrinsic spells them `toISOWeek`, `(toDayOfWeek(x) % 7)`, `toDayOfYear` and `toUnixTimestamp`; the fix is in the submitted ClickHouse PR |
| a date's type after arithmetic or truncation | PostgreSQL's `d + INTERVAL` and `DATE_TRUNC` answer a timestamp, Spark's `DATE_TRUNC` does too, SQLite's `CAST(… AS DATE)` is numeric affinity, and ClickHouse has no `TIMESTAMP` type | casts/`TRUNC` where the target has them | the intrinsic keeps the checker's `date`/`timestamp`; a single template cannot |
| format patterns | the function is right, but patterns are read in the target's own syntax; SQLite and T-SQL parse refuse | same, and Python also leaves SQLite unparsed | Cagara's language-level pattern vocabulary (`%Y-%m-%d`) is translated once, for every target |
| `TRY_CAST` (1.1) | passed through everywhere | MySQL/SQLite `CAST` with a warning; PostgreSQL left alone | Cagara's contract is NULL on failure: SQLite validates first, PostgreSQL uses `pg_input_is_valid` |
| `CAST` type spelling (0.7) | `BIGINT`, `BOOLEAN`, `DECIMAL(10,2)` passed through | `SIGNED`, `INTEGER`, `INT64`, `NUMERIC(p,s)` | Cagara's width contract (`int` is 64-bit, `float` is a double) and `DECIMAL(p,s)` |
| `REPEAT`, `LEFT`, `RIGHT` (0.6) | T-SQL `REPEAT`, Trino `LEFT`, and SQLite keeps all three | mapped; SQLite still has no `REPEAT` | the intrinsic supplies SQLite and the names those targets lack |
| SQLite interval arithmetic (0.11) | `DATE '2024-01-01' + INTERVAL '1' DAY` left unchanged (invalid) | `DATE(DATE('…'), '1 DAY')` | the `CAGARA_ADD_*` SQLite arm |
| `MOD` / `DIV` (1.4) | passes through; `DIV` becomes float division | target-specific spellings | Cagara keeps truncated-division semantics; the spelling could move upstream |
| `LENGTH`, `LPAD`/`RPAD`, `ASCII`/`CHR`, `LOGBASE`/`LOG2`/`LOG10` | partial name map | broader table | P2; each is a small target-specific spelling with an engine test |

## Recommended next PRs

In impact order, measured on this tree. "Impact" is what the landed PR would
let Cagara stop spelling in Rust.

| order | PR | what 0.13.0 does | Python | impact |
|---|---|---|---|---|
| 1 | ClickHouse `EXTRACT` fields (submitted) | `EXTRACT` misses `WEEK`/`DOW`/`DOY`/`EPOCH` on 24.8 | leaves them as `EXTRACT`, also invalid | retires `CAGARA_PART_*`; `ADD`/`TRUNC` stay for the result type |
| 2 | `TRY_CAST` on MySQL/SQLite | passes through | `CAST` + warning; SQLite `CAST` is `0`, so a guard is needed | retires `CAGARA_TRY_*` |
| 3 | `CAST` type spelling | keeps `BIGINT`/`DECIMAL` | `SIGNED`/`INTEGER`/`INT64`/`NUMERIC` | retires the type half of `CAGARA_TO_*` |
| 4 | `REPEAT`/`LEFT`/`RIGHT` | T-SQL `REPEAT`, Trino `LEFT`, SQLite unchanged | mapped | retires `CAGARA_REPEAT`/`LEFT`/`RIGHT` |
| 5 | SQLite interval arithmetic | unchanged (invalid) | `DATE(x, 'n unit')` | retires part of `CAGARA_ADD_*` |
| 6 | `MOD`/`DIV` spelling | unchanged / float division | target-specific | retires the spelling half of `CAGARA_MOD`/`IDIV` |

The ClickHouse `EXTRACT` fix is small and measured on `clickhouse local`
24.8.4.13: `WEEK` → `toISOWeek`, `DOW` → `(toDayOfWeek(x) % 7)`, `DOY` →
`toDayOfYear`, `EPOCH` → `toUnixTimestamp`, and `DATEDIFF` (non-elapsed) →
`dateDiff(unit, start, end)`. The other fields stay native `EXTRACT`. The
remaining date family (`ADD`, `TRUNC`) is not a ClickHouse gap; it is the
result type. Retiring it would need sqlglot to carry the `date`/`timestamp`
result of `DateAdd`/`DateTrunc`, which is a type-system change rather than a
translation.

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
| `ADD_*`, `TRUNC_*`, `PART_*` | ~35 generated names | `PART_*` 0 after the ClickHouse `EXTRACT` fix; `ADD`/`TRUNC` stay for the result type |
| `DAYS_BETWEEN` | 1 | 1 (literal cast only) |
| `TO_*`, `TRY_*` | ~9 | ~1 (`TRUNC_INT`, kept for its semantics) |
| date parse/format | 4 | 4 (language pattern vocabulary; the target spelling still branches on SQLite/T-SQL slicing) |
| strings (`LEFT`, `RIGHT`, `REPEAT`, `LENGTH`, `LPAD`, `RPAD`, `LIKE`, `ILIKE`) | 8 | ~5 (`LIKE`/`ILIKE`, T-SQL `LENGTH`, SQLite pads) |
| `NOW` | 1 | 0 (landed) |
| `LOGBASE`, `LOG2`, `LOG10`, `ROUND` | 4 | 0–2 |
| lists (`LIST`, `ARRAY_AGG`, `LIST_*`) | 7 | 7 (capability checks stay) |
| `EXACT_AVG` | 1 | 1 |
