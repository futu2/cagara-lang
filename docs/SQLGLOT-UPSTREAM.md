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
- 0.11.4: T-SQL `CHARINDEX('a' IN (s))` — renamed but still `IN`;
  MySQL/SQLite/PG/DuckDB/Trino/BigQuery/Snowflake unchanged, though most need
  another function.
- Python: MySQL `LOCATE('a', s)`, SQLite `INSTR(s, 'a')`, T-SQL
  `CHARINDEX('a', s)`, DuckDB/Trino `STRPOS(s, 'a')`.
- Same family: `STRPOS` (`SELECT STRPOS(s,'a')`) is passed through unchanged
  where it needs `LOCATE`/`INSTR`/`CHARINDEX`.
- Retires: `CAGARA_STRPOS`, `CAGARA_POSITION` (if added).

### 0.5 `CURRENT_TIMESTAMP` → SQLite emits `NOW()`

- 0.11.4: SQLite `SELECT NOW()`; Python `SELECT CURRENT_TIMESTAMP`.
- Smallest possible PR: one row in `tests/test_transpile.rs` plus the
  `CurrentTimestamp` arm's dialect branch. Retires: `CAGARA_NOW`.

### 0.6 `REPEAT` and `LEFT` are not mapped on the targets that lack them

- `SELECT REPEAT(s, 2)`: 0.11.4 T-SQL `REPEAT(s, 2)` (needs `REPLICATE`);
  Python maps. SQLite has neither in Python nor 0.11.4 — leave it.
- `SELECT LEFT(s, 2)`: 0.11.4 Trino `LEFT(s, 2)` (needs `SUBSTR(s, 1, 2)`);
  Python maps `LEFT`/`RIGHT` to `SUBSTR` on Trino and the Hive family.
- Retires: `CAGARA_REPEAT`, `CAGARA_LEFT`, `CAGARA_RIGHT`.

### 0.7 `CAST` type spelling is only special-cased for Oracle

- `SELECT CAST(x AS BIGINT)`: 0.11.4 MySQL/SQLite/BigQuery keep `BIGINT`;
  Python: MySQL `SIGNED`, SQLite `INTEGER`, BigQuery `INT64`.
- `SELECT CAST(x AS BOOLEAN)`: 0.11.4 MySQL/SQLite keep `BOOLEAN`;
  Python: MySQL `SIGNED`, SQLite `INTEGER`, BigQuery `BOOL`, T-SQL `BIT` (Rust
  already gets T-SQL right).
- `SELECT CAST(x AS DECIMAL(10,2))`: Python lowers to SQLite `REAL(10, 2)`,
  T-SQL `NUMERIC(10, 2)`, BigQuery `NUMERIC`; 0.11.4 keeps `DECIMAL`.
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
- Retires: `CAGARA_PARSE_DATE`, `CAGARA_PARSE_TIMESTAMP`, `CAGARA_FORMAT_DATE`,
  `CAGARA_FORMAT_TIMESTAMP` (SQLite may keep a Cagara-side emulation).

### 1.3 `DATE_TRUNC` / `EXTRACT` are missing on MySQL and SQLite

- 0.11.4: both pass through for MySQL/SQLite. Python: MySQL `DATE_TRUNC` →
  `STR_TO_DATE(CONCAT(YEAR(x), ' ', MONTH(x), ' 1'), '%Y %c %e')`; SQLite also
  passes through in Python (gap in both). `EXTRACT` → MySQL native, SQLite needs
  `STRFTIME`/`DATE`.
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

## P2 — parity polish

- `ARRAY_AGG` → MySQL `GROUP_CONCAT` (Python); 0.11.4 passes through. SQLite/T-SQL
  are unimplemented in both.
- `ARRAY_LENGTH` → PG/Trino `CARDINALITY`, Snowflake `ARRAY_SIZE` (Python);
  0.11.4 passes through everywhere.
- `LPAD`/`RPAD`/`ASCII`/`CHR`/`REVERSE`/`STRING_AGG` name mapping (Python has the
  table in `FUNCTIONS`; the port has some entries only).
- `LOG2`/`LOG10`: Python leaves function names; Cagara's intrinsics compose
  `LN` so they work on SQLite. Lower value; keep unless the port grows a
  function table.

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
