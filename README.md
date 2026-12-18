# Cagara

[![CI](https://github.com/futu2/cagara-lang/actions/workflows/ci.yml/badge.svg)](https://github.com/futu2/cagara-lang/actions/workflows/ci.yml)
[![Playground](https://img.shields.io/badge/playground-live-2a9d6e)](https://futu2.github.io/cagara-lang/)
[![Pages](https://github.com/futu2/cagara-lang/actions/workflows/pages.yml/badge.svg)](https://github.com/futu2/cagara-lang/actions/workflows/pages.yml)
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

- Pipelines with `&`: `where`, `select`, `update`, `agg`, `order`, `limit`, `offset`, joins and window functions.
- Literal tables `values [...]` and data files (`values (csv "ids.csv")`, also `json`, `toml`, `yaml`) embedded at compile time, with columns and types inferred.
- Aggregates as values, composed with `filtered`, `distinctAgg` and `over`; nullable aggregates (`sum`, `avg`, `min`, `max`) return `maybe`.
- Hindley–Milner type inference with extensible records; explicit `nothing`/`just` nulls; `case { ... }` conditionals; local binding blocks `{ name = value; body }`.
- `list a` and opaque `json` value types, with `arrayAgg`, list literals, `listMap`/`listFilter`/`listFlatMap` and `unnest`.
- Modules via `import "file.cagara"`, plus a Cagara prelude written by topic in [`prelude/`](prelude).
- ANSI SQL by default; dialect support and verification levels are described in [`docs/SQL-DIALECTS.md`](docs/SQL-DIALECTS.md).
- Entry points: a definition named `main` must be a query; a file without one is a library and prints nothing.
- Source documentation (`---` above a definition, `--!` above a file) printed by `cagara doc` and shown on hover.
- Tooling and editor support: `cagara fmt`, `cagara lsp` (diagnostics, hover, navigation, completion, formatting, quick fixes and inlay hints), `cagara check` and `cagara build`.
- A project manifest (`cagara.toml`) for the default dialect and build output directory; typed `(param "name" : t)` values via `--param` or `--bind`.
- An in-browser [playground and interactive tutorial](playground/): the compiler, DuckDB and PGlite (PostgreSQL) run as WebAssembly, with no backend.

Cagara is intentionally a query language rather than a general-purpose
language: its types are built in, and users cannot declare new types.

## Install

The [VS Code extension](editors/vscode) bundles the WebAssembly language
server, so one universal VSIX works on every platform and installing it needs
no separate binary and nothing on `PATH` — download
`cagara-vscode-<tag>.vsix` from
[Releases](https://github.com/futu2/cagara-lang/releases) and
`code --install-extension` it. To run a local native build instead, set
`cagara.path` or enable `cagara.useLocalBinary`.

For the command line, download the archive for your platform from
[Releases](https://github.com/futu2/cagara-lang/releases): the assets are
`cagara-<tag>-<platform>.tar.gz` for `linux-amd64`, `linux-arm64`, `darwin-amd64`,
`darwin-arm64`, `windows-amd64`, and `windows-arm64`, each carrying `cagara` or
`cagara.exe`. There is no bare binary asset; build from source if you prefer:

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
cagara completions <SHELL>   # bash, zsh, fish, elvish or powershell completions
cagara --help                # per-command help: cagara fmt --help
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

## Playground

Try it online at **[futu2.github.io/cagara-lang](https://futu2.github.io/cagara-lang/)**.
The site is deployed from `master` by
[`.github/workflows/pages.yml`](.github/workflows/pages.yml).

[`playground/`](playground/) is a pure-frontend playground and eight-lesson
tutorial built with Bun and TypeScript. Bun's built-in bundler builds both the
HTML entry and the worker bundles — no Vite or other build tool. The Cagara
compiler, DuckDB and PGlite (PostgreSQL) all run as WebAssembly in the page:
edits compile to SQL, run against a small seeded dataset in the selected
in-page engine, and show results without a server. The web editor runs the real
`cagara lsp` for inline diagnostics, completion and hover. The UI and tutorial
are available in English, 简体中文, 日本語 and Español, with the choice saved
locally.

```sh
# from the repository root, once
rustup target add wasm32-wasip1
cargo build --release --locked --target wasm32-wasip1 -p cagara-cli

cd playground
bun install
bun run dev          # http://localhost:5173
```

`bun run build` writes a static site to `playground/dist/`. See
[`playground/README.md`](playground/README.md) for how the in-browser compiler,
DuckDB/PGlite engines, tests and generated assets fit together.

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
