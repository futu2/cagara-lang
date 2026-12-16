# Running the engines the differential suite needs

`crates/cagara-sql/tests/engines.rs` compares *rows*, not SQL text: the same Cagara
queries are compiled per dialect and run on real engines, and a difference is a bug.
Two engines are provided by `nix develop`; three are not, and this is how to start
them.

| engine | how it runs | provided by `nix develop` |
|---|---|---|
| SQLite | `sqlite3` shell | yes |
| DuckDB | `duckdb` shell | yes |
| PostgreSQL | PGlite (Postgres in WebAssembly) through `node` | `npm install --no-save @electric-sql/pglite` |
| Trino | `tests/trino.sh` → a server on `http://localhost:18080` | no — see below |
| MySQL family | `tests/mysql.sh` → a MariaDB on `$MYSQL_SOCKET` | no — see below |
| T-SQL, BigQuery, Snowflake, ANSI | `tests/emulate.py` → DuckDB, via Python sqlglot | `uv pip install sqlglot` |

PGlite is Postgres compiled to WebAssembly, and it is what the suite runs by default
because it needs no server. A **real** PostgreSQL is worth reaching for when a
difference is suspected: some type rules are looser in the WASM build than in the
server. `roundTo` and `logBase` on a `float` were both found that way — PGlite and
PostgreSQL 16.4 disagreed about `round(double precision, integer)`, and only the real
one refused it. To use one, download a relocatable build (the `postgresql` and `libpq`
packages from conda-forge unpack and run in place — `bin/postgres -V` confirms it),
`initdb -D data`, and start it with a socket directory of your own:

```
./bin/initdb -D data -U postgres --no-locale -E UTF8
./bin/pg_ctl -D data -o "-k $PWD -p 55432 -c listen_addresses=''" -l log start
./bin/psql -h $PWD -p 55432 -U postgres -tA -f query.sql
```

Every test skips when its engine is missing, unless `CAGARA_REQUIRE_ENGINES` is set,
in which case a missing engine fails the run. `CAGARA_ENGINES` narrows the run to a
comma-separated allow-list. The tokens are engine *names*, not shells:

| token | what it runs |
|---|---|
| `sqlite` | the `sqlite3` shell (3.46 or newer) |
| `duckdb` | the `duckdb` shell |
| `postgres` | PGlite, through `node` |
| `trino` | a Trino server at `$TRINO_URL` |
| `mysql` | the MariaDB the MySQL family runs on |
| `emulated` | the Python-sqlglot translation to DuckDB |

Engines you do not name skip even when their shells are installed; with both variables
set, the engines named in the list must be present. An unknown token fails the run with
the list above, so a workflow typo cannot quietly execute less than it says — that is
worth the check, because a misspelled name would otherwise match nothing and the job
would pass having run fewer engines. `CAGARA_NO_ENGINES` still wins over both and skips
everything. That is what a full local run does:

```sh
CAGARA_REQUIRE_ENGINES=1 MYSQL_SOCKET=… MYSQL=… CAGARA_PYTHON=… \
  cargo nextest run --workspace
```

## What CI runs

Every push executes the two engines that need no server, at versions the workflow pins
itself:

| engine | pinned version | where the pin lives |
|---|---|---|
| SQLite | 3.54.1 | `.github/workflows/ci.yml`, with its SHA-256 |
| DuckDB | v2.0.1 | `.github/workflows/ci.yml`, with its SHA-256 |

The `engines` job downloads exactly those two, verifies the digests, fails if
`sqlite3 --version` or `duckdb --version` is not the pinned one, and then runs:

```sh
CAGARA_ENGINES=sqlite,duckdb CAGARA_REQUIRE_ENGINES=1 \
  cargo nextest run -p cagara-sql --test engines --locked
```

`CAGARA_ENGINES` is an allow-list: only the engines it names run, and the rest skip even
when their shells happen to be installed. `CAGARA_REQUIRE_ENGINES=1` then means "the
engines in the list must be present", so a failed install fails the job instead of
silently turning the whole suite into skips.

The SQLite/DuckDB row comparison requires every shared case to compile with and
without `--optimize`. The two `listAt` cases on SQLite must instead report that
the target lacks an array type. A different compiler error fails the test; if
SQLite support is added, replace the expected refusal with a row check.

Pinning is not decoration. The runner ships its own `sqlite3`, older than the 3.46 that
the `floor` date modifier needs, so the engine is present and wrong rather than absent —
it would fail instead of skipping. That is also why the `rust` job sets
`CAGARA_NO_ENGINES=1`: it stays engine-free and runs every test that compares the
generated SQL *text* (`each_dialect_uses_the_spelling_it_has`,
`each_dialect_avoids_what_it_cannot_read`, `every_statement_is_well_formed_sql`, and the
rest), which catches a wrong dialect spelling without a server.

The engines that need a package rather than a server — PostgreSQL through PGlite and the
Python-sqlglot emulation — are not run by CI: run them locally with the setup above.
Trino and MariaDB still need downloads and servers, so the full five-engine matrix is a
local run: the command above with `CAGARA_ENGINES` left unset, plus the setup in the
sections below. The long fuzz sweep is manual too:

```sh
CAGARA_FUZZ_SEEDS=20000 cargo nextest run -p cagara-sql --test fuzz \
  --run-ignored=only --locked --no-capture
```

The ordinary `cargo nextest run` runs the fixed two-hundred-seed reachability ranges
and the four-hundred-seed never-panic ranges in that file; the sweep above is the
thousands-of-seeds version.

What CI still cannot catch is a dialect that is spelled correctly and still means
something else on an engine it does not run; that is what the rest of this document is
for.

## Trino

Trino is the strictest target in the family and the one worth the setup: no implicit
casts between numeric types, `OFFSET` before `LIMIT`, `||` for concatenation, and its
own spelling for half the functions. Two bugs were found the first time it ran — a
`date` literal reaching `DATE_DIFF` as a string, and the paging order — and both were
invisible to every text check.

A Trino distribution is ~680 MiB of jars, so it is not part of the dev shell. It needs
**Java 17**, and releases are built for one Java version: 435 is the newest that runs
on 17, and 450+ require 21+.

```sh
# 1. the tarball (Maven Central redirects to GitHub, which may not serve it; the
#    Google mirror does)
curl -o trino-server-435.tar.gz \
  https://maven-central.storage-download.googleapis.com/maven2/io/trino/trino-server/435/trino-server-435.tar.gz
tar xzf trino-server-435.tar.gz && cd trino-server-435

# 2. configuration: one node, the `memory` connector, and a fixed port
mkdir -p etc/catalog data
cat > etc/node.properties <<'P'
node.environment=test
node.id=cagara-test
node.data-dir=$PWD/data
P
cat > etc/jvm.config <<'P'
-server
-Xmx2G
-XX:+UseG1GC
-XX:+ExitOnOutOfMemoryError
P
cat > etc/config.properties <<'P'
coordinator=true
node-scheduler.include-coordinator=true
http-server.http.port=18080
discovery.uri=http://localhost:18080
query.max-memory=1GB
query.max-memory-per-node=512MB
P
echo 'connector.name=memory' > etc/catalog/memory.properties

# 3. run it (takes about a minute to answer)
./bin/launcher run

# 4. the schema and tables the tests use
curl -sS -X POST http://localhost:18080/v1/statement -H 'X-Trino-User: cagara' \
  --data-binary 'CREATE SCHEMA IF NOT EXISTS main'
```

`TRINO_URL` overrides the address. The harness needs `curl`, `node` and `bash`,
which the dev shell already has.

The `memory` connector has no `DELETE` and no `DROP SCHEMA … CASCADE`, so the setup
drops and recreates each table; a test run leaves them behind, which is harmless.

## MySQL

The MySQL dialect is worth checking by *execution* more than any other: its
expressions mean different things, not merely look different — `||` is boolean OR,
integer division and `%` round differently, `FULL JOIN` does not exist, a boolean is
`1`/`0`.

MariaDB is used because it is a drop-in for the dialect and ships as a self-contained
tarball, so none of this needs root, a package manager or a container:

```sh
curl -o mariadb.tar.gz \
  https://archive.mariadb.org/mariadb-11.4.14/bintar-linux-systemd-x86_64/mariadb-11.4.14-linux-systemd-x86_64.tar.gz
tar xzf mariadb.tar.gz
M=mariadb-11.4.14-linux-systemd-x86_64

# a data directory of its own, and a root user with no password
./$M/scripts/mariadb-install-db --no-defaults --basedir=$PWD/$M --datadir=$PWD/data \
  --auth-root-authentication-method=normal

# the server: a socket, a private port, and no grants to configure
./$M/bin/mariadbd --no-defaults --basedir=$PWD/$M --datadir=$PWD/data \
  --port=13306 --socket=$PWD/mysql.sock --skip-grant-tables &

# the schema the shared cases use
./$M/bin/mariadb --no-defaults --socket=$PWD/mysql.sock -u root \
  -e 'CREATE DATABASE IF NOT EXISTS main'

# then the test, with the two variables it looks for
# `--exact` is nextest's `-- <filter>`: one test, by full name.
MYSQL_SOCKET=$PWD/mysql.sock MYSQL=$PWD/$M/bin/mariadb \
  cargo nextest run -p cagara-sql --test engines -- mysql_agrees
```

`MYSQL_DB` overrides the database (default `main`, because that is the schema the
shared cases name). The harness runs the client with `-N -B -r`: no header, batch
mode, and *raw* output — without `-r` the client escapes a backslash as `\\`, which
looks exactly like a dialect bug and is not one.

## SQL Server

SQL Server is the one target the suite cannot download and start like SQLite or
DuckDB: there is no self-contained archive and the package expects a container or
a root install. It can still be run for a manual pass, and one was worth doing. The
first such run — 2022 Developer, `16.0.4315.2`, on Linux — found four wrong
answers that no text check or emulation had seen:

- `dayName` emitted `FORMAT(d, 'EEEE')`; .NET reads that as the **literal text**
  `EEEE`, not a weekday name. The same for `dayAbbrev`.
- `formatDate "%j"` emitted `'DDD'`, which .NET also copies literally.
- `formatDate "100%%"` answered NULL: .NET reads `%%` as an invalid pattern.
- `order [asc .label]` after a projection emitted `ORDER BY CASE WHEN label IS
  NULL …` (the `NULLS LAST` emulation), which is "Invalid column name 'label'" —
  T-SQL allows the alias as a whole key but not inside an expression. A sort key
  that is itself a condition (`nullsFirst`) failed the same way.

All four are fixed and pinned in `cagara-sql/src/tests.rs`.

A second manual pass ran the *whole* shared differential suite rather than the
report example: 140 cases, of which 135 compile for T-SQL (the other five are the
list and frame refusals), and found six more function names and one type that no
text check had seen (the case dumps were produced by an ignored test removed after
the pass):

- `LN` and `LOG2` are not T-SQL functions: `ln` is `LOG(x)`, and `log2` is
  `LOG(x, 2)`.
- The two-argument `LOG` is value-first on SQL Server, while `logBase base x`
  is base-first — `logBase 2.0 8.0` emitted `LOG(2.0, 8.0)`, which is log base 8
  of 2 and rounded to `0` instead of `3`.
- `CHR` is `CHAR`, `REPEAT` is `REPLICATE`, and `LPAD`/`RPAD` do not exist on
  SQL Server 2022 at all; they are now `RIGHT(REPLICATE(fill, n) + s, n)` and
  `LEFT(s + REPLICATE(fill, n), n)`, with the length measured as
  `LEN(s + 'x') - 1` because T-SQL's `LEN` ignores trailing spaces.
- `TIMESTAMP` there is `ROWVERSION`, so the civil type is `DATETIME2`:
  `toTimestamp` and the date functions that cast to a timestamp were failing
  with "Explicit conversion from data type timestamp to date is not allowed".

After those fixes all 135 returned the same rows on SQL Server 2022 as on
DuckDB. Three had differed only in row order before the fixes: two sorted a
user-supplied `"~"` sentinel for NULL, whose position relative to letters depends
on the collation (`'~'` sorts before `i` on SQL Server, after it on SQLite and
DuckDB), and one ordered on tied sort keys with no tie-break. Those shared cases
now use `nullsLast` and an explicit secondary key, so the suite tests the
languages' semantics rather than one engine's collation; this was a correction to
the expectation, not a compiler change.

With Docker or Podman:

```sh
podman run -d --name cagara-mssql \
  -e ACCEPT_EULA=Y -e MSSQL_SA_PASSWORD='…' -p 1433:1433 \
  mcr.microsoft.com/mssql/server:2022-latest
# any TDS client works; mssql-tools18 provides sqlcmd
```

Compile with `--dialect tsql` and compare rows with DuckDB's. Two setup notes: the
example's `public` schema is not usable there (a schema cannot share its name with
the built-in `public` role), so create the tables under `dbo`; and a boolean column
is `BIT`. The shared `main` schema is fine. The shared setup maps as `INTEGER` →
`INT`, `TEXT` → `NVARCHAR(4000)`, `DOUBLE` → `FLOAT`, `TIMESTAMP` → `DATETIME2`,
and a `maybe` column stays nullable. Point the client at the database instead of
issuing a `USE`: a pooled TDS client may run each statement on a different
connection, and the tables then appear to be missing. The suite does not run this
automatically — CI should not pull a server on every push — so T-SQL's `VERIFIED`
entry stays `Emulated`, and this manual pass is evidence for the fixes rather than
a standing differential.

## The local engine matrix (2026-12-06)

A single machine ran the shared suite against every engine that can be started
without a cloud account. The point of the table is not the count; it is that four of
these engines had never run the *shared* cases, and every one of them found something
the text checks could not.

| engine | version | how it ran | result |
|---|---|---|---|
| SQLite | 3.54.1 | `sqlite3` shell | shared cases pass |
| DuckDB | 2.0.1 | `duckdb` shell | shared cases pass |
| PostgreSQL | PGlite 0.5.16 (WASM) | `node` harness | shared cases pass |
| MariaDB | 11.4.14 | cached tarball, socket + `--skip-grant-tables` | shared cases pass after two fixes |
| Trino | 435, Java 17 | `memory` connector on `:18080` | shared cases pass after the setup fix |
| SQL Server | 2022 (16.0.4315.2) | manual T-SQL pass (above) | 135 of 140 cases pass; 5 refusals |
| ClickHouse | 24.8.4.13 | `clickhouse local` | 129 of 129 executed cases pass; 11 refusals |
| Spark | 3.5.3 | PySpark in `local[2]` mode | 137 of 137 executed cases pass; 3 refusals (two lists, `GROUPS`) |

The four engines that had never run the shared cases found:

- **MariaDB could not cast to `BIGINT`.** `toInt`, `sign`/`cbrt` and `CAGARA_IDIV`
  emitted `CAST(… AS BIGINT)`, which MariaDB rejects as a syntax error; the target is
  `SIGNED`. The integer cast type is now one table.
- **The MySQL and Trino setup scripts had drifted.** Both were missing `weeks` and
  `unicode_names`, which the shared `TABLES` had gained; the cases failed on a table
  that did not exist, which looks like a wrong row until the error is read. This is a
  maintenance hazard of copying `SETUP` per engine; the copies now match the shared
  tables.
- **ClickHouse** needed the two `SETTINGS` that make NULL and aliases mean what the
  SQL says, `UNION DISTINCT`, `intDiv`, `position`/`char`, a logarithm ratio, the
  `to*` date functions, grouped-set enumeration, and refusals for `GROUPS` and
  correlated subqueries. The full list is in [SQL-DIALECTS.md](SQL-DIALECTS.md#clickhouse).
- **Spark** uses backslash escapes, not SQL's doubled quote, and has no `GROUPS`
  frame. Both are measured on 3.5.3.

One case (`frame_rows`) also ordered rows inside a peer group without a tie-break;
that is not a wrong result in any engine, but it is not a portable expectation, so it
now orders by `n` as well.

To repeat a sweep, the ignored dumper writes the shared cases, the shared setup and the
table declarations for any dialect:

```sh
CAGARA_DUMP_DIALECT=clickhouse CAGARA_DUMP_DIR=/tmp/cases   cargo test -p cagara-sql --test engines dump_dialect_cases -- --ignored
```

The runner itself is engine-specific and stays outside the repository: ClickHouse was
driven with `clickhouse local --multiquery --format JSONEachRow`, Spark with a PySpark
script that calls `spark.sql` for each file, MariaDB and Trino through their committed
harnesses. The translated setup differs per engine in types and quoting, which is why
the per-engine setup is hand-written rather than derived from `SETUP`.

Not run locally: Presto/Athena (no account, and the 2 GiB Presto tarball is
rate-limited from Maven Central), BigQuery and Snowflake (cloud accounts), and the
Official dialects with no self-contained distribution (Oracle, Redshift, StarRocks).
Hive and Databricks are Spark-family spellings and are covered by the Spark run. The 12
upstream Community dialects are not exposed at all, so they have no row in this
matrix; their claims stay what the `VERIFIED` table says.

## The emulated dialects

T-SQL, BigQuery, Snowflake and ANSI have no server here. They are still *executed*, by
translating them to DuckDB with an independent implementation:

```sh
uv pip install sqlglot        # or: CAGARA_PYTHON=/path/to/python cargo nextest run ...
```

Python is a **test-only** dependency and only for this harness: the compiler, CLI and
language server are Rust, and nothing in a normal build or in the `rust`/`engines`
CI jobs imports `emulate.py`. The harness is skipped when `sqlglot` cannot be
imported, so a machine without Python still gets a full green run; only the four
emulated dialects lose their second opinion.

`tests/emulate.py` reads our output in the target dialect and writes it as DuckDB;
`the_emulated_dialects_mean_the_same_thing` runs those statements on DuckDB and compares
the rows with what the real engines return for the same case. 527 statements go through
it with sqlglot 30.37.0.

**What it is worth.** It found two BigQuery bugs on its first run, both invisible to a
text check because the SQL looks right: a bare `UNION`, which that dialect's grammar
does not allow, and a doubled `''` quote, which it parses as two adjacent literals.

**What it is not.** A second opinion, not the server:

- A construct *both* implementations misunderstand passes. The Rust generator and
  Python sqlglot share a lineage.
- DuckDB computes every dialect's answer, so a semantic difference DuckDB also has is
  invisible.
- It cannot judge a type. `a / b` on two integers is integer division in ANSI and
  T-SQL and float division in DuckDB, and the emulator has no column types to know
  which — `annotate_types` with the real schema still emits `a / b`. Those cases are
  listed in `EMULATION_BLIND` and are run on the real engines instead.

Three T-SQL statements cannot run through it at all (`EMULATION_UNREADABLE`), each for
a limit of the second opinion rather than of our output: `+` on strings, `CAST(… AS
VARCHAR(MAX))`, and `@@DATEFIRST`. The set is pinned, so a statement that stops running
fails the test rather than quietly shrinking the coverage.

## Why not the other dialects

SQL Server has no self-contained archive (a manual run is described above), and
BigQuery and Snowflake need a cloud account — so those three are covered by the
emulation above plus the two text checks in `engines.rs`
(`each_dialect_avoids_what_it_cannot_read`, `each_dialect_uses_the_spelling_it_has`).

## How strong each claim is, as code

The table above is prose, and prose drifts. `engines.rs` carries the same information as
a `VERIFIED` table — one entry per dialect the crate accepts, each `Engine(name)`,
`Emulated` or `Text` — and two tests keep it honest:

- `every_dialect_says_what_verifies_it` — the table covers every accepted dialect (a new
  one that is not described fails), names no dialect the crate does not accept, claims no
  engine that has no harness, and its `Emulated` set is what
  `the_emulated_dialects_mean_the_same_thing` actually iterates.
- `a_text_only_target_is_a_deliberate_choice` — every `Text` target still compiles, so
  the entry cannot come to mean "this one is broken and nobody noticed".

`Text` is for the aliases: `presto` and `athena` are Trino's spelling in another era,
`hive` and `databricks` are Spark's, `doris`/`starrocks`/`singlestore` are the MySQL
family's. Each is covered by its family's engine; no separate server here speaks it.

**Why this exists.** The `range`/`groups` work found two limits that no emulation could
have shown — MariaDB rejects `GROUPS` outright, and refuses a `range` frame with two sort
keys because its `NULLS LAST` emulation adds a second. Both were found by running a
server, and both would have shipped if the only evidence had been "sqlglot translated it
and DuckDB agreed". The table makes that distinction a test instead of a paragraph.
