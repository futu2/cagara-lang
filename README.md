# Cagara

[![CI](https://github.com/futu2/cagara-lang/actions/workflows/ci.yml/badge.svg)](https://github.com/futu2/cagara-lang/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/futu2/cagara-lang?include_prereleases&sort=semver)](https://github.com/futu2/cagara-lang/releases)
[![Downloads](https://img.shields.io/github/downloads/futu2/cagara-lang/total)](https://github.com/futu2/cagara-lang/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-orange?logo=rust)](https://www.rust-lang.org)
[![Platform](https://img.shields.io/badge/platform-linux%20amd64%20%7C%20arm64-lightgrey?logo=linux)](https://github.com/futu2/cagara-lang/releases)
[![VS Code](https://img.shields.io/badge/VS%20Code-extension-007ACC?logo=visualstudiocode)](editors/vscode)

A small typed query language that compiles to SQL. Write queries as
pipelines, and the type checker catches mistakes like missing columns,
ungrouped fields in an aggregate, or `null` misuse before any SQL runs.

```cagara
orders : query { id = int, user_id = int, amount = float, status = string } =
  table "public" "orders"

main =
  orders
  & where (.status == "paid")
  & agg { user_id = group .user_id, revenue = sum .amount, n = count }
  & where (.n >= 5)
  & order [desc (coalesce 0.0 .revenue)]
```

`cagara --pretty your-file.cagara` compiles `main` — the file's entry point — to
the statement below (the default prints the same SQL on one line):

```sql
SELECT user_id, SUM(amount) AS revenue, COUNT(*) AS n
FROM public.orders
WHERE (status = 'paid')
GROUP BY user_id
HAVING COUNT(*) >= 5
ORDER BY COALESCE(SUM(amount), 0.0) DESC NULLS LAST;
```

The repository's [`examples/report.cagara`](examples/report.cagara) uses its
aggregate report as `main`; inspect one of its other named queries with, for
example, `cagara examples/report.cagara --only adults`.

## Features

- Pipelines with `&`: `where`, `select`, `agg`, `order`, `limit`, joins, window functions.
- Literal tables: `values [{ id = 1, name = "ada" }, …]` is a query whose rows are written out, with its row inferred from the records and lowered to portable `SELECT … UNION ALL`.
- Data files as literal tables: `values (csv "ids.csv")` (also `json`, `toml` and `yaml`) reads the file at compile time, infers the columns and embeds its rows in the SQL, so a list too large for the source can live beside it.
- Aggregates as values, modified by three combinators: `filtered p (sum .amount)`, `distinctAgg (count .id)` and `over spec (sum .amount)`. A filtered aggregate uses SQL's `FILTER (WHERE ...)` where the target has it and a portable `SUM(CASE ...)` equivalent where it does not.
- Nullable aggregates: `sum`/`avg`/`min`/`max` accept a `maybe` column under the same name and pass it to SQL's null-skipping aggregate without a semantics-changing `coalesce`; `countOfMaybe` is `COUNT(x)`.
- Math helpers: `abs`, `round`, `roundTo`, `floor`, `ceil`, `sqrt`, `power`, `sign`, `greatest`, `least`.
- Hindley–Milner type inference with extensible records, so column types flow through the pipeline.
- Local `let name = value in body` bindings for intermediate expressions.
- Explicit nulls: `nothing` is SQL NULL, `just` lifts a non-null value, and the right side of a left join and aggregates like `sum` are `maybe`.
- Multi-way conditionals: `case { cond => value; ...; true => default }`, which compiles to one searched `CASE`.
- `json` as an opaque value type, with `listToJson` and `jsonToList` bridging it to `list`.
- `list a` as a column type: `arrayAgg` collects a group's values, `[1, 2, 3]` is a literal, and `<>` concatenates two — on ANSI, PostgreSQL, DuckDB, Trino/Presto/Athena, Spark/Databricks, ClickHouse and BigQuery. `listMap f xs`, `listFilter p xs` and `listFlatMap f xs` apply an ordinary Cagara lambda to every element; DuckDB, Trino and Spark compile the lambda, ClickHouse spells it `arrayMap`/`arrayFilter`/`arrayFlatten`, PostgreSQL spells it as an ordered subquery over the list's indexes (and the flat map as ordered `UNNEST` plus `array_agg`); ANSI uses standard ordered `UNNEST` and `ARRAY_AGG`, with two ordinalities for the flat map; and BigQuery — which has no lambda — uses correlated `ARRAY(SELECT …)` subqueries.
- Modules via `import "file.cagara"`, plus a Cagara prelude written by topic and compiled as one module: a small functional base ([`prelude/core.cagara`](prelude/core.cagara)) followed by the SQL/query library ([`prelude/query.cagara`](prelude/query.cagara), [`join.cagara`](prelude/join.cagara), [`aggregate.cagara`](prelude/aggregate.cagara), [`scalar.cagara`](prelude/scalar.cagara), [`text.cagara`](prelude/text.cagara), [`math.cagara`](prelude/math.cagara), [`cast.cagara`](prelude/cast.cagara) and [`date.cagara`](prelude/date.cagara)).
- ANSI SQL by default, with dialect support and test coverage described in [`docs/SQL-DIALECTS.md`](docs/SQL-DIALECTS.md).
- A file's entry point is the definition named `main`, which must be a query and is the one statement `cagara` prints; a file without one is a library and prints nothing.
- A formatter (`cagara fmt`) and a language server (`cagara lsp`) with diagnostics, hover, go-to-definition, references, highlights, symbols, completion, formatting, quick fixes for the two diagnostic kinds that are mechanical to fix (a bare sort key, a name a "did you mean" resolved) and inlay hints for the inferred type of a definition that does not write one.
- Documentation carried by the source: `---` above a definition and `--!` above the file, printed by `cagara doc` as markdown or JSON — and shown on hover, so the words are written once. `cagara doc --prelude` prints the whole prelude reference, and `cagara doc --check` lists what is not documented yet.
- A build mode for a tree of sources: `cagara build` compiles **every** root query under a path, where `cagara file.cagara` compiles one file's `main`. The default prints a `-- path: name` block per query, `--json` is one document for the whole run (diagnostics included) so a build system needs no second parser, and `--out DIR` writes one `<source stem>.<definition>.sql` per definition.
- A project manifest: `cagara.toml` at or above the working directory supplies the default dialect and `build`'s output directory. A flag wins over it and `--no-config` ignores it; the language server reads the same dialect when the editor setting does not name one, so the squiggles match the next build.
- Typed parameters: `(param "name" : t)` is a value the run supplies, as a literal (`--param name=value`) or as a host placeholder (`--bind`, with the parameter list reported for the host). The type is the source's ascription, so a value that does not fit is a compile error, not a surprise at the server.

Cagara is intentionally a query language rather than a general-purpose
language: its types are built in, and users cannot declare new types.

## Install

The [VS Code extension](editors/vscode) bundles the language server, so
installing it needs no separate binary and nothing on `PATH` — download the
VSIX for your platform from
[Releases](https://github.com/futu2/cagara-lang/releases) and
`code --install-extension` it.

For the command line, download a static binary for Linux (amd64 / arm64),
macOS, or Windows from
[Releases](https://github.com/futu2/cagara-lang/releases), or build from
source:

```sh
cargo build --release    # -> target/release/cagara
```

The Rust toolchain is pinned in `rust-toolchain.toml`, so a build uses the same
compiler CI does — a locally installed `cargo` on a different `stable` can pass
`cargo clippy` on code CI rejects, which is what a `stable` channel does the day
a new lint ships. `cargo nextest run` runs the differential suite on SQLite, DuckDB,
PostgreSQL (PGlite), Trino and MariaDB when those are available and skips the
ones that are not.

## Usage

```sh
cagara file.cagara [--dialect NAME] [--only DEF|alias.DEF] [--arg VALUE]...
                    [--param NAME=VALUE]... [--bind]
                    [--pretty] [--optimize] [--types] [--list] [--no-config]
cagara -              # read the source from stdin
cagara fmt [--check] <files...>
cagara doc <path...|-> [--json] | --prelude | --check
cagara check [--json] [path]...   # default: the working directory
cagara build [--json] [--out DIR] [--dialect NAME] [--param NAME=VALUE]... [--bind] <path>...
cagara lsp
cagara --version
```

`check`, `fmt`, `doc` and `build` accept a directory as well as a file: the
sources under it are the ones with a `.cagara` extension, found by the same
walk.

### Project defaults

A `cagara.toml` at or above the working directory is read by `cagara`, `cagara
check`, `cagara doc` and `cagara build`:

```toml
[defaults]
dialect = "postgres"

[build]
out = "build/sql"
```

`dialect` is the target when `--dialect` is absent. `build.out` is where
`cagara build` writes when `--out` is absent, resolved against the manifest's
own directory so a command run deeper in the tree still writes to the project. A
flag wins over the file, `--no-config` ignores it for one run, and a manifest
that cannot be read or does not parse fails the run rather than falling back to
ANSI. A parameter is not a project setting: it is declared and typed where it is
used, and its value is supplied per run. `cagara fmt` does not read the
manifest; the language server does, as the fallback when the editor's
`cagara.dialect` setting is empty, so diagnostics and a command-line build agree
on the target.

### Parameters

`(param "name" : t)` is a value the run supplies, typed at the use:

```cagara-fragment
main =
  orders
  & where (.created_at >= (param "since" : date))
  & where (.amount > (param "floor" : float))
```

By default the value is compiled in as a literal:

```sh
cagara q.cagara --param since=2024-01-01 --param floor=10.5
```

`--bind` leaves the values to the host instead, emitting the target's
placeholders and reporting the parameter list above the statement:

```sh
$ cagara q.cagara --bind --dialect postgres
-- main
-- params: $1 since : date, $2 floor : float
SELECT ... WHERE (created_at >= ($1)) AND (amount > ($2));
```

A bind placeholder carries its number or name, so `--bind` is available where
the target has one: PostgreSQL, Redshift and DuckDB (`$1`), SQLite (`?1`),
Oracle (`:1`), T-SQL (`@p1`) and BigQuery (`@p1`). A target whose only spelling
is positional `?` refuses `--bind` rather than renumbering silently; `--param`
still inlines the values there. A value supplied with `--param` must fit the
declared type — `int`, `float`, `bool`, `string`, `date` or `timestamp` — and
the types a literal cannot spell (`list`, `json`, `maybe`, `decimal`) are the
ones `--bind` exists for.

`cagara fmt` normalizes line endings to LF and preserves a leading UTF-8 BOM.

## Learn more

- [A language guide](docs/LEARN.md), [nullability reference](docs/NULLABILITY.md),
  and [row type reference](docs/ROW-TYPES.md)
- [`CAGARA.md`](CAGARA.md): a single self-contained reference written for code-generating agents;
  paste it into an agent's context before asking for Cagara code
- [`examples/`](examples): filtering, aggregation, windows, joins, modules, error messages
- The compiler: [architecture](docs/ARCHITECTURE.md) ·
  [the kernel ledger](docs/KERNEL.md) · [compile-time semantics](docs/CORE.md) ·
  [diagnostics and their codes](docs/DIAGNOSTICS.md) ·
  [dialect support](docs/SQL-DIALECTS.md) ·
  [running the engines the tests need](docs/ENGINE-TESTS.md) ·
  [catalog scale and incremental compilation](docs/PERFORMANCE.md)
- [`docs/PLAN.md`](docs/PLAN.md): the current boundaries, what is open, and what the tests are for
- [Research records](docs/research/): the dated surveys the redesign rested on — reasoning,
  not rules
- Editor support: [VS Code](editors/vscode) · [Neovim](editors/nvim)

## License

[MIT](LICENSE)
