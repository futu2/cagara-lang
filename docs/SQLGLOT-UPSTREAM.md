# Upstreaming the `CAGARA_*` translations to sqlglot-rust

**A dated work list, not a specification.** Re-measured 2026-12-05 on cagara
`HEAD` (`sqlglot-rust = "=0.12.0"`), comparing against Python **sqlglot 30.37.0**
as the parity oracle. Tick items off as they land; when the list is empty, delete
it.

## The rule

`CAGARA_*` is a downstream FFI vocabulary: prelude templates name an operation,
and `crates/cagara-sql/src/intrinsics.rs` spells it per dialect. Nothing with that
name should ever be proposed upstream. What *can* be proposed is the **general
translation** underneath it — "this ANSI construct must become this SQL on
dialect D" — as a parser/generator fix with engine-verified tests.

The acceptance argument is already proven: PR #43 (`fix/groups-frame-log-base-array-index`,
merged as `a4be572`, released in 0.11.3) added `GROUPS` frame parsing, two-argument
`LOG` normalisation and array-subscript preservation the same way. The port's
README states it targets the 30 dialects of Python sqlglot, so **"Python sqlglot
generates X here"** is the strongest possible justification.

## How to submit

- One **family** per PR (the unit below), one branch, one commit; cite the Python
  output for every changed row and run the real engines the project already uses
  (PGlite, DuckDB, SQLite, MariaDB, Trino).
- Tests: `tests/test_transpile.rs` (or `tests/test_dialects.rs`) with
  `(sql, read, write, expected)` rows. Keep the existing style.
- Run what `CONTRIBUTING.md` asks: `cargo fmt --all`, `cargo clippy --locked
  --all-targets --all-features -- -D warnings`, `cargo test --locked`.
- Do not mention Cagara or `CAGARA_*` in the PR text. Say what the ANSI construct
  means and why the old output is wrong on the named engine.

## Where the code is (0.12.0)

| what | where |
|---|---|
| typed date/string/aggregate nodes → SQL | `src/generator/sql_generator.rs`, `gen_typed_function` and `gen_date_arithmetic`; date diffs in `src/generator/date_diff.rs` |
| data types inside `CAST` | `src/generator/sql_generator.rs`, `gen_data_type` |
| generic function-name mapping | `src/dialects/mod.rs` (~1825 `SUBSTR`, ~1903 `POSITION`/`CHARINDEX`) |
| time helpers | `src/dialects/time.rs` |
| tests | `tests/test_transpile.rs`, `tests/test_dialects.rs` |

## Landed in 0.12.0

- **0.1 and 0.2**, PR [#46](https://github.com/protegrity/sql-glot-rust/pull/46):
  date arithmetic keeps the value and the unit, and `DATE_ADD` is normalised to
  `(value, unit)` before the target is written.
- **0.3**, PR [#47](https://github.com/protegrity/sql-glot-rust/pull/47):
  `DATEDIFF` takes the argument order and the form of each dialect.
- The per-dialect table in **`CAGARA_DAYS_BETWEEN`** is gone: it now builds the
  typed `DateDiff` and lets the generator spell it. The name survives as a
  one-line adapter because it still casts a *string literal* operand to a date
  (a `date` parameter accepts one, and Trino/BigQuery/Spark do not coerce it);
  a template cannot cast selectively. The seconds/minutes/hours counts were
  never intrinsics — they are prelude arithmetic over `daysBetween`.
- `CAGARA_ADD_*` **stays** until the two gaps below close: the generated date
  arithmetic is right for most targets, but PostgreSQL/Redshift need a cast the
  generator writes without parentheses (0.8), and Spark/Hive need a timestamp
  form it does not choose (0.9).

## Recommended next PRs

Measured 2026-12-05 with this tree (`sqlglot-rust 0.12.0`), Python `sqlglot
30.37.0`, and `sqlite3 3.54.1` for the SQLite rows. "Impact" is what the
landed PR would let Cagara stop spelling in Rust.

| order | PR | what 0.12.0 does | Python | impact |
|---|---|---|---|---|
| 1 | Cast of date arithmetic (0.8) | `d + INTERVAL '3 DAY'::DATE` — the cast binds to the interval | `(d + INTERVAL '3 DAY')::DATE` | unblocks moving `ADD_*` to templates |
| 2 | Timestamp arithmetic on Spark/Hive (0.9) | `DATE_ADD(ts, 3)` drops the time; `DATE_ADD(ts, INTERVAL 4 HOUR)` is not Hive | `TIMESTAMPADD`/`+ INTERVAL` where the grammar allows | unblocks the timestamp half too |
| 3 | SQLite `CURRENT_TIMESTAMP` (0.5) | `NOW()`, and SQLite says `no such function: NOW` | `CURRENT_TIMESTAMP` | `CAGARA_NOW` |
| 4 | `GREATEST`/`LEAST` on SQLite (0.10) | `GREATEST(a,b)`, and SQLite says `no such function: GREATEST` | `MAX(COALESCE(a,b), COALESCE(b,a))` | upstream-only; Cagara composes it from `>=` |
| 5 | `POSITION`/`STRPOS` (0.4) | `POSITION('a' IN (s))`; T-SQL `CHARINDEX('a' IN (s))`; both SQLite and T-SQL reject | `LOCATE`/`INSTR`/`STRPOS`/`CHARINDEX` | `CAGARA_STRPOS` (and `CAGARA_POSITION` if added) |
| 6 | `DATE_FORMAT`/`STR_TO_DATE` (1.2) | SQLite/DuckDB `TO_CHAR`; BigQuery `FORMAT_TIMESTAMP(d, fmt)` has the arguments reversed | `STRFTIME`/`DATE_FORMAT`/`PARSE_DATE`, in the target's order | 4 parse/format names |
| 7 | `DATE_TRUNC` (1.3) | MySQL/SQLite pass it through; BigQuery has the arguments reversed | MySQL rewrite, BigQuery `DATE_TRUNC(d, MONTH)`, Spark `TRUNC` for a date | ~14 trunc names |
| 8 | `EXTRACT` on SQLite/MySQL (1.7) | SQLite has no `EXTRACT`; MySQL has no `EXTRACT(DOW/DOY)` | SQLite still passes it through — a gap in both | ~8 part names |
| 9 | `NULLS FIRST/LAST` (1.5) | MySQL/T-SQL get the clause and reject it | a leading `CASE WHEN x IS NULL` key for `NULLS LAST` | Cagara's `emulate.rs` rule |
| 10 | `FULL OUTER JOIN` on MySQL (1.6) | MySQL gets `FULL JOIN` and rejects it | LEFT plus anti-RIGHT, `UNION ALL` | Cagara's `emulate.rs` rule |

The two date-arithmetic gaps (1 and 2) are follow-ups to the 0.12.0 work and the
cheapest to review; 3 and 4 are one-arm fixes with an engine-checkable test.

## P0 — silently wrong SQL (fix first; these are correctness bugs)

### 0.1 `TIMESTAMPADD` loses its value argument — fixed in 0.12.0

- Input (MySQL): `SELECT TIMESTAMPADD(DAY, 3, d)`
- 0.11.4: PG/MySQL/SQLite/DuckDB/Trino → `DATE_ADD(DAY, 3)`; T-SQL/Snowflake →
  `DATEADD(DAY, 3, DAY)` — **both drop `d` and put the unit in its place**.
- Python: PG `d + INTERVAL '3 DAY'`, MySQL `DATE_ADD(d, INTERVAL 3 DAY)`,
  SQLite `TIMESTAMP_ADD(d, 3, DAY)` (Python's own SQLite row is also wrong),
  T-SQL `DATEADD(DAY, 3, d)`.
- Retires: `CAGARA_ADD_*` (with 0.2) — the argument bug is gone, but the name
  stays until 0.8 and 0.9 are fixed.

### 0.2 MySQL `DATE_ADD` keeps `INTERVAL` text in the wrong slots — fixed in 0.12.0

- Input (MySQL): `SELECT DATE_ADD(d, INTERVAL 3 DAY)`
- 0.11.4: PG `DATE_ADD(d, INTERVAL 3 DAY)` (needs `d + INTERVAL '3 DAY'`),
  T-SQL `DATEADD(DAY, INTERVAL 3 DAY, d)`, BigQuery
  `DATE_ADD(d, INTERVAL INTERVAL 3 DAY DAY)`.
- Python: PG `d + INTERVAL '3 DAY'`, T-SQL `DATEADD(DAY, '3', d)`, BigQuery
  `DATE_ADD(d, INTERVAL '3' DAY)`.
- Same generator arm as 0.1: the interval must be normalised to
  `(value, unit)` before it is written.

### 0.3 `DATEDIFF` argument order is mangled — fixed in 0.12.0

- Input (T-SQL): `SELECT DATEDIFF(day, a, b)`
- 0.11.4: PG/MySQL/SQLite/DuckDB/Trino → `DATEDIFF(a, b, DAY)` (invalid
  everywhere — no `DATEDIFF` takes a third unit argument there); BigQuery is right.
- Python: PG `CAST(EXTRACT(epoch FROM b - a) / 86400 AS BIGINT)`,
  MySQL `DATEDIFF(b, a)`, SQLite `CAST(JULIANDAY(b) - JULIANDAY(a) AS INTEGER)`,
  DuckDB/Trino `DATE_DIFF('DAY', a, b)`.
- Retires: the per-dialect spelling in `CAGARA_DAYS_BETWEEN` (done in 0.12.0;
  the name stays for the literal cast only). The seconds/minutes/hours variants
  are prelude arithmetic over `daysBetween`.

### 0.4 `POSITION … IN` is rendered with the wrong separator, and the name map is incomplete

- Input: `SELECT POSITION('a' IN s)`
- 0.11.4 and 0.12.0: T-SQL `CHARINDEX('a' IN (s))` — renamed but still `IN`;
  MySQL/SQLite/PG/DuckDB/Trino/BigQuery/Snowflake unchanged, though most need
  another function. Measured on `sqlite3 3.54.1`: `no such function: POSITION`;
  BigQuery has `STRPOS`/`INSTR`, not `POSITION`.
- Python: MySQL `LOCATE('a', s)`, SQLite `INSTR(s, 'a')`, T-SQL
  `CHARINDEX('a', s)`, DuckDB/Trino `STRPOS(s, 'a')`.
- Same family: `STRPOS` (`SELECT STRPOS(s,'a')`) is passed through unchanged
  where it needs `LOCATE`/`INSTR`/`CHARINDEX`.
- Retires: `CAGARA_STRPOS`, `CAGARA_POSITION` (if added).

### 0.5 `CURRENT_TIMESTAMP` → SQLite emits `NOW()`

- 0.11.4 and 0.12.0: SQLite `SELECT NOW()`; Python `SELECT CURRENT_TIMESTAMP`.
  Measured on `sqlite3 3.54.1`: `no such function: NOW`.
- Smallest possible PR: one row in `tests/test_transpile.rs` plus the
  `CurrentTimestamp` arm's dialect branch. Retires: `CAGARA_NOW`.

### 0.6 `REPEAT` and `LEFT` are not mapped on the targets that lack them

- `SELECT REPEAT(s, 2)`: 0.11.4 and 0.12.0 T-SQL `REPEAT(s, 2)` (needs
  `REPLICATE`); Python maps. `sqlite3 3.54.1` has no `REPEAT`, and Python leaves
  it there too, so SQLite is an enhancement rather than parity.
- `SELECT LEFT(s, 2)`: 0.11.4 and 0.12.0 Trino `LEFT(s, 2)` (needs
  `SUBSTR(s, 1, 2)`); Python maps `LEFT`/`RIGHT` to `SUBSTR` on Trino and the
  Hive family. SQLite has no `LEFT`/`RIGHT` either (measured), and Python leaves
  it, so the SQLite row is the same kind of enhancement.
- Retires: `CAGARA_REPEAT`, `CAGARA_LEFT`, `CAGARA_RIGHT`.

### 0.7 `CAST` type spelling is only special-cased for Oracle

- `SELECT CAST(x AS BIGINT)`: 0.11.4 MySQL/SQLite/BigQuery keep `BIGINT`;
  Python: MySQL `SIGNED`, SQLite `INTEGER`, BigQuery `INT64`.
- `SELECT CAST(x AS BOOLEAN)`: 0.11.4 MySQL/SQLite keep `BOOLEAN`;
  Python: MySQL `SIGNED`, SQLite `INTEGER`, BigQuery `BOOL`, T-SQL `BIT` (Rust
  already gets T-SQL right).
- `SELECT CAST(x AS DECIMAL(10,2))`: Python lowers to SQLite `REAL(10, 2)`,
  T-SQL `NUMERIC(10, 2)`, BigQuery `NUMERIC`; 0.11.4 and 0.12.0 keep `DECIMAL`.
- These are **valid but non-canonical**: SQLite and MySQL accept `BIGINT`/
  `BOOLEAN` as type names. The value is a stable spelling across targets, not a
  rejection to fix; that is why this section stays below the invalid-SQL items.
- Site: `gen_data_type`. Retires: the type half of `CAGARA_TO_INT`,
  `CAGARA_TO_FLOAT`, `CAGARA_TO_BOOL`, `CAGARA_TO_DECIMAL`.

### 0.8 Casting date arithmetic puts the cast on the interval

- Input (ANSI): `CAST(DATE_ADD(d, INTERVAL 3 DAY) AS DATE)`
- 0.12.0 PostgreSQL/Redshift: `d + INTERVAL '3 DAY'::DATE` — the cast binds to
  the interval, so the result is a timestamp (and a type error, in the second
  case), not a date. Python: `(d + INTERVAL '3 DAY')::DATE`.
- Found downstream because Cagara types `addDays` on a `date` as a `date`; the
  prelude's `CAGARA_ADD_DATE_*` keeps the cast itself until this is fixed.
- Fix: parenthesise a non-atomic operand when a cast is written postfix, or use
  the `CAST(…)` spelling when the inner expression is a date/time binary form.

### 0.9 Timestamp arithmetic on Spark and Hive

- Input: `TIMESTAMPADD(DAY, 3, ts)` and `TIMESTAMPADD(HOUR, 4, ts)`
- 0.12.0 Spark/Hive: `DATE_ADD(ts, 3)` and `DATE_ADD(ts, INTERVAL 4 HOUR)`.
  `date_add` returns a `date` (dropping the time) and Hive's `date_add` does not
  take an `INTERVAL` at all, so the first is silently wrong and the second is
  invalid. Python emits `DATE_ADD(ts, 3)` too for the first (its own gap) and
  `TIMESTAMPADD(…, ts)`/`ts + INTERVAL …` where the grammar allows it.
- Cagara's `CAGARA_ADD_TIMESTAMP_*` covers Spark with `MAKE_INTERVAL` and keeps
  the time, which is why that name is still there.
- Fix: a timestamp operand must pick the timestamp form (`TIMESTAMP_ADD` /
  `+ INTERVAL`), not the `DATE_ADD` day form.

### 0.10 `GREATEST` / `LEAST` on SQLite

- Input: `SELECT GREATEST(a, b), LEAST(a, b) FROM t`
- 0.12.0 SQLite: `GREATEST(a, b)`, and `sqlite3 3.54.1` says
  `no such function: GREATEST`.
- Python: `MAX(COALESCE(a, b), COALESCE(b, a))` and the `MIN` twin — the
  COALESCEs keep `GREATEST`'s NULL-skipping, which plain `MAX(a, b)` does not.
- Cagara has no `CAGARA_GREATEST`: its prelude composes the function from
  `>=`/`ifThenElse`, so this is value for the port generally rather than a name
  retired downstream.
- Site: the SQLite function map needs a generator arm; a rename is not enough.

### 0.11 SQLite interval arithmetic

- Input: `SELECT DATE '2024-01-01' + INTERVAL '1' DAY`
- 0.12.0 SQLite: unchanged, and `sqlite3 3.54.1` says `near "+": syntax error`.
- Python: `DATE(DATE('2024-01-01'), '1 DAY')`.
- This is the same family as #46: the ANSI `date + interval` form is right for
  PostgreSQL/DuckDB, but the SQLite rewrite that Python has was not part of the
  fix. Cagara's `CAGARA_ADD_*` covers it today.

## P1 — missing generation (valid SQL, wrong or unportable)

### 1.1 `TRY_CAST` is passed through to targets without it

- 0.11.4: every target keeps `TRY_CAST(x AS …)`.
- Python: PG `CAST`, MySQL `CAST(… AS SIGNED)`, SQLite `CAST(… AS INTEGER)`,
  BigQuery `SAFE_CAST` — with a warning that `CAST` is not NULL-on-failure.
  Cagara's intrinsics go further (SQLite validates with `TRIM`; PG uses
  `pg_input_is_valid` on 16+), which is a *stricter* contract than Python's.
- Recommend two PRs: (a) MySQL/SQLite `TRY_CAST` → Python's behaviour, with the
  warning; (b) discuss PostgreSQL separately — a `pg_input_is_valid` rewrite is
  PostgreSQL-16-only and may be rejected as a default, but it is the only
  correct form and Cagara has engine evidence.
- Retires: `CAGARA_TRY_INT`, `CAGARA_TRY_FLOAT`, `CAGARA_TRY_DATE`,
  `CAGARA_TRY_TIMESTAMP`, `CAGARA_TRY_DECIMAL`.

### 1.2 `DATE_FORMAT` and `STR_TO_DATE` are unportable on SQLite/DuckDB

- `DATE_FORMAT(d, '%Y-%m')`: 0.11.4 SQLite `TO_CHAR(d, '%Y-%m')` (invalid),
  DuckDB `TO_CHAR(d, '%Y-%m')` (needs `STRFTIME`); Python: SQLite
  `STRFTIME('%Y-%m', d)`, DuckDB `STRFTIME(CAST(d AS TIMESTAMP), '%Y-%m')`,
  T-SQL `FORMAT(CAST(d AS DATETIME2), 'yyyy-MM')`.
- `STR_TO_DATE(s, '%Y-%m-%d')`: 0.11.4 SQLite/T-SQL `TO_TIMESTAMP(…)` (invalid);
  Python: PG `TO_DATE`, DuckDB `STRPTIME`, Trino `DATE_PARSE`,
  BigQuery `PARSE_DATE`; SQLite is unimplemented in Python too.
- 0.12.0 adds two target-specific faults: BigQuery gets
  `FORMAT_TIMESTAMP(d, '%Y-%m')` with the **arguments reversed** (the format is
  first in BigQuery), and Trino gets `TO_CHAR(d, 'yyyy-MM')`, which Trino does
  not have (Python emits `DATE_FORMAT`).
- Retires: `CAGARA_PARSE_DATE`, `CAGARA_PARSE_TIMESTAMP`, `CAGARA_FORMAT_DATE`,
  `CAGARA_FORMAT_TIMESTAMP` (SQLite may keep a Cagara-side emulation).

### 1.3 `DATE_TRUNC` / `EXTRACT` are missing on MySQL and SQLite

- 0.11.4 and 0.12.0: both pass through for MySQL/SQLite. Python: MySQL
  `DATE_TRUNC` → `STR_TO_DATE(CONCAT(YEAR(x), ' ', MONTH(x), ' 1'), '%Y %c %e')`;
  SQLite also passes through in Python (gap in both). BigQuery is worse than
  passthrough: 0.12.0 emits `DATE_TRUNC('MONTH', d)`, but BigQuery's signature is
  `DATE_TRUNC(d, MONTH)` (Python gets that order). Spark gets a timestamp back
  where a `date` was asked for; Python uses `TRUNC(d, 'MONTH')`. `EXTRACT` is
  native on MySQL for YEAR/MONTH/DAY, but `EXTRACT(DOW …)` and `EXTRACT(DOY …)`
  are passed to MySQL, which spells them `DAYOFWEEK`/`DAYOFYEAR`; SQLite has no
  `EXTRACT` at all (measured: `near "FROM": syntax error`), and Python does not
  rewrite it either.
- Retires: `CAGARA_TRUNC_*` and `CAGARA_PART_*` (with date-vs-timestamp kept as a
  `CAST` in the template).

### 1.4 `MOD` / `DIV` semantics

- `SELECT MOD(a, b)`: 0.11.4 passes through; SQLite has no `MOD(...)` function.
  Python: `a % b` on every target except BigQuery (`MOD`).
- `SELECT a DIV b` (MySQL): 0.11.4 rewrites to `a / b` everywhere — **wrong
  semantics** (float division); Python: PG `DIV(a, b)` (also odd), SQLite
  `CAST(CAST(a AS REAL) / b AS INTEGER)`, DuckDB `a // b`, Trino
  `CAST(TRUNCATE(… ) AS BIGINT)`.
- Retires: the spelling half of `CAGARA_MOD`, `CAGARA_IDIV` (Cagara keeps the
  truncated-division *semantics*).

### 1.5 `NULLS FIRST` / `NULLS LAST` on MySQL and T-SQL

- Input: `SELECT x FROM t ORDER BY x NULLS LAST`
- 0.12.0 passes the clause through; MySQL, MariaDB and T-SQL do not have it
  (MariaDB 11.4 was already measured for Cagara's capability table).
- Python rewrites `NULLS LAST` to a leading
  `CASE WHEN x IS NULL THEN 1 ELSE 0 END` key; its `NULLS FIRST` output drops the
  modifier, which is only right where the target's default already is first.
- Cagara's `emulate.rs` has the rewrite (the NULL key plus the ordering rules
  that depend on the sort direction); adopting it upstream would let that rule
  go. Needs engine tests on MariaDB and T-SQL, not just text checks.

### 1.6 `FULL OUTER JOIN` on the MySQL family

- Input: `SELECT t1.id FROM t1 FULL OUTER JOIN t2 ON t1.id = t2.id`
- 0.12.0 emits `FULL JOIN` for MySQL/Doris/SingleStore/StarRocks, which reject it.
- Python rewrites to `LEFT JOIN UNION ALL` of the anti-right rows.
- Cagara's `emulate.rs` already does this for the MySQL family (its capability
  table says `Emulated`, not `Unsupported`), so the transform has a reference
  implementation and engine coverage to borrow.

### 1.7 `DATE_TRUNC` / `EXTRACT` on SQLite

- 0.12.0 and Python 30.37.0 both pass `DATE_TRUNC('month', d)` and
  `EXTRACT(YEAR FROM d)` through; `sqlite3 3.54.1` says
  `no such function: DATE_TRUNC` and `near "FROM": syntax error`.
- The rewrite is `DATE(d, 'start of month')` / `STRFTIME('%Y', d)`, with the
  hard parts being `DOW`/`DOY` (0 = Sunday, 1-based day of year) and ISO weeks.
  Cagara's `CAGARA_TRUNC_*`/`CAGARA_PART_*` implement those rules and are
  measured on SQLite, so there is a reference.
- This is an enhancement rather than parity — Python has the same gap — so it is
  the largest date family but not the first PR.

## P2 — parity polish

- `ARRAY_AGG` → MySQL `GROUP_CONCAT` (Python); 0.11.4 passes through. SQLite/T-SQL
  are unimplemented in both.
- `ARRAY_LENGTH` → PG/Trino `CARDINALITY`, Snowflake `ARRAY_SIZE` (Python);
  0.11.4 passes through everywhere.
- `LPAD`/`RPAD`/`ASCII`/`CHR`/`REVERSE`/`STRING_AGG` name mapping (Python has the
  table in `FUNCTIONS`; the port has some entries only).
- `LOG2`/`LOG10`: 0.12.0 leaves the names; Python maps both to a
  `LOG(base, x)` call where the target has no native one. `sqlite3 3.54.1`,
  MySQL and DuckDB do have `LOG2`/`LOG10` (SQLite measured), so this is a
  T-SQL/BigQuery parity item only; verify before proposing.

## Not for upstream (Cagara semantics — keep)

- `CAGARA_EXACT_AVG(x, scale)`: exact decimal average plus inexact detection is a
  language policy, not a translation.
- The truncation *semantics* of `CAGARA_IDIV`/`CAGARA_TRUNC_INT`.
- `date` vs `timestamp` in the ADD/TRUNC/PART names: that is Cagara's static type;
  upstream only needs `CAST(... AS DATE/DATETIME)` to be right.
- `list` capability refusals: Cagara's `dialect.rs` decides which targets can hold
  a `list`; sqlglot has no such type.

## End state

Landing P0 and P1 removes roughly:

| family | spellings | after |
|---|---|---|
| `ADD_*`, `TRUNC_*`, `PART_*` | ~35 generated names | 0 (a `CAST` stays in the template for date-vs-timestamp, once 0.8 is fixed) |
| `DAYS_BETWEEN` | 1 | 0 spelled here — the name builds the typed `DateDiff` |
| `TO_*`, `TRY_*` | ~9 | ~1 (`TRUNC_INT`, kept for its semantics) |
| date parse/format | 4 | 0–1 (SQLite may stay) |
| strings (`LEFT`, `RIGHT`, `STRPOS`, `REPEAT`, `LENGTH`, `LPAD`, `RPAD`, `LIKE`, `ILIKE`) | ~11 | ~0 |
| `NOW` | 1 | 0 |
| `LOGBASE`, `LOG2`, `LOG10`, `ROUND` | 4 | 0–2 |
| lists (`LIST`, `ARRAY_AGG`, `LIST_*`) | 7 | 7 (capability checks stay) |
| `EXACT_AVG` | 1 | 1 |

That leaves the intrinsic table at roughly `EXACT_AVG`, the division/truncation
semantics, the list capability, and at most one or two SQLite-specific
emulations — a set small enough that every entry has a one-sentence reason, which
is what the boundary argument in `CORE.md` §5 asks for.
