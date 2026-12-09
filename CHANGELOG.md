# Changelog

## Unreleased

- **A `values` table can come from a data file.** `values (csv "ids.csv")` —
  also `json`, `toml` and `yaml` — reads the file at compile time and embeds
  its rows in the SQL, inferring the columns and types. CSV cells are text;
  the typed formats keep their scalars, with `null` as `nothing` and a
  `maybe` column when any row is absent. The path is relative to the writing
  file, and saving the file changes the query.

## 0.7.0 — 2026-12-09

- **Every command runs compilation on a thread with a documented stack.** A
  compile is recursive in the *program*, not in a counter: the normalizer reduces
  nested definitions, and the SQL backend walks the finished statement with
  sqlglot's recursive `Expr::transform`. A predicate composed from several stages
  is one deep `AND` tree however it was written, so the only budget that bounds
  it is the stack. The parallel workers of `cagara check` and the language
  server's analysis thread used to get the 2 MiB a freshly spawned thread gets,
  while the single-file path got the platform's main stack; a debug build
  aborted with `fatal runtime error: stack overflow` on the port in
  `res/icmidle` (23 hand-written modules beside 713 generated ones), and an abort
  cannot be reported, deduped or acted on. The budget is now
  `cagara_hir::COMPILATION_STACK` (32 MiB, four times the measured
  worst case) and every entry point uses it: `cagara` wraps its whole command,
  `check`'s workers set it explicitly, and the language server's analysis thread
  does the same. A regression test checks a pair of deliberately deep
  predicates through the parallel path.

- **A lambda parameter reused at a second row names itself in the error.** A
  bare parameter is one type variable that its first use settles; when that use
  is an expression it becomes an expression over *that* row, so a second use
  after a `select` disagrees and the failure was reported at a column with the
  old row's columns — `no column k2; available k, status` — naming neither the
  parameter nor the reason. The diagnostic now adds the parameter's name and the
  two annotations that fix it: `(p : t)` makes it a value lifted at each use,
  and `(p : expr ?g ??r t)` gives it a row per use. Inference is unchanged: the
  alternative tried here — defaulting a bare parameter to a value — breaks a
  lambda that is expected to take a column expression (`(f => upper f) .name`),
  which the suite pins, so the parameter stays an expression and the message
  carries the fix instead.

- **`??r` and `??g` are documented.** The row-per-use and phase-per-use markers
  existed and were the only workaround for the case above, but appeared nowhere
  in the manual or the agent reference; the one place that mentioned them quoted
  the pre-phases spelling (`expr ??r t`, which the checker now refuses because
  `expr` takes three arguments). `LEARN.md` has a "Parameters that read a row"
  section and `CAGARA.md` states the rule and the two annotations.

- **A diagnostic's kind is in the JSON.** `check --json` and `build --json` now
  carry `"kind"`: the stable slug (`unknown-column`, `type-mismatch`, …) that the
  language server already published as `code`, instead of leaving a script to
  match the message's wording. `build --json` also carries `"version": 1` so a
  build system can tell a shape change from an added field. [`DIAGNOSTICS.md`](docs/DIAGNOSTICS.md)
  is the new reference: the fields, the thirteen kinds, and the exit codes.

- **A `---` block that trails a line of code is a warning.** It documents
  nothing — a doc block belongs on the line(s) above the item — and it used to
  disappear silently: the text never reached `cagara doc`, hover or the
  reference, and no diagnostic said so. The warning names the position and the
  fix. The marker is found by the lexer, so a `---` inside a string or a block
  comment is not mistaken for one.

- **An import that cannot be read says which path was tried.** Imports resolve
  against the importing *file's* directory, so a path that looks right from the
  shell can miss; the message named only the written path, and a reader
  concluded the existing file had been refused. It now appends the resolved
  path when it differs, e.g. `` cannot import `lib/aam.cagara` (resolved to
  `/work/src/lib/aam.cagara`): No such file or directory ``.

- **A nightly workflow runs the engines that need a package, and a long fuzz
  sweep.** `.github/workflows/nightly.yml` runs SQLite, DuckDB, PGlite and the
  Python-sqlglot emulation with `CAGARA_REQUIRE_ENGINES=1`, and
  `CAGARA_FUZZ_SEEDS=20000` through the new ignored `nightly_sweep` test, which
  splits the range across the machine. The pins for SQLite and DuckDB are checked
  against `ci.yml` before the download, so the two workflows cannot drift. Trino
  and MariaDB still need servers a schedule does not provide.

- **`cagara check` with no path checks the working directory.** The command
  exists for a pre-commit hook and for "is this tree sound", and both run from
  the project root; a path narrows it.

- **A nullable column can be narrowed: `requirePresent .email`.** It is `WHERE
  email IS NOT NULL` whose output row records `email` as `string`, so an
  operation that refuses a `maybe` accepts it afterwards:
  `contacts & requirePresent .email & select { normalized = upper .email }`.
  Every other column keeps its type and position, and the stage takes the
  column *reference* rather than a string, so the column tested and the column
  narrowed cannot disagree. This is the one operation that removes a `maybe`;
  `where (isNotNull .email)` filters the same rows but leaves the type nullable,
  which is why the two are separate stages. The row former is `present ?k ?r`,
  stated as its own obligation (`Cons::Present`) so a missing column and a
  column that is already non-null are reported by the stage that owns them.
  `lookupJoin` joins `leftJoin` on the way: the same operation under the name
  its usual pipeline gives it, so a nullable right-hand summary is narrowed
  with `requirePresent .n` where the pipeline needs a match. The engine suite,
  the CLI round trip and the checker's row tests cover both.

- **A projection with only constant group keys emitted SQL that engines
  reject.** `agg { x = group 1 }` dropped the literal key and kept
  `HAVING COUNT(*) > 0` to say "nothing from nothing", but a projection with no
  aggregate is not an aggregate query, and SQLite answers "HAVING clause on a
  non-aggregate query". The stage now emits `LIMIT 1` over the input instead —
  the same rows for a non-empty input, none for an empty one — and keeps
  `HAVING` only when a real aggregate is present and the last key was dropped.

- **Two `offset`s whose sum overflows `i64` are no longer folded.** The rewrite
  added them unchecked, so an overflowing pair wrapped to a small offset and
  returned the wrong rows; it now leaves the pair as two stages, which is
  slower and correct.

- **An unknown column in a wide row names the nearest columns, not all of
  them.** A warehouse table can have two hundred columns, and the diagnostic
  used to answer one wrong name with the entire row: 234 names in a single
  line, which a reader skims and a code-generating model spends on every
  repair turn. Rows of 24 columns or fewer still list every column — a
  hand-written record is short enough to read and the full set is often what
  the author needs. Above that the message reports the row's width and the
  eight nearest names, e.g. ``no column `loan_balance`; this row has 234
  columns; closest: owe_balance, lm_balance, …, balance; did you mean
  `owe_balance`?``, which is what the correction is actually made from. The
  suggestion itself is unchanged, so the language server's rename quick fix
  still finds it.

- **Every stable dependency is at its latest release, and `url` 2.5.9 clears
  RUSTSEC-2026-0592.** The direct upgrades are `salsa` 0.28.7, `serde_json`
  1.0.157, `logos` 0.16.2 and `similar` 3.2.1. `similar` is the one major
  version: the language server uses `TextDiff` with `Algorithm::Patience`,
  whose produced diffs 3.2.1 leaves unchanged (it only makes them faster).
  The `url` advisory was that `Url::origin()` recursed through nested `blob:`
  URLs until the stack overflowed; Cagara never calls `origin()` — the language
  server only parses and builds `file://` URIs — so the advisory was
  unreachable, but the pin is now on the patched 2.5.9 and the scheduled audit
  can close its issue. `rowan` stays at 0.17.0, because upstream has only a
  `0.18.0-alpha.2` pre-release.
- **`cagara-lsp` no longer pins `serde_json` a second time.** It was
  `=1.0.154` beside the workspace's pin, so the two could not be updated
  independently and `cargo update` failed once the workspace moved to 1.0.157;
  it now takes the workspace dependency like every other crate.
- **The normalizer's value is boxed, and a deep pipeline no longer spends
  megabytes of stack.** `Value` was 216 bytes and a `sql` template's payload
  alone was 200; every nested definition's frame copied several of them, so the
  400-link recursion test needed more than the test thread's 8 MiB once the
  `param` variant was added. The large payloads — a template, a checked
  expression, a closure, a stage, a join, an ordered aggregate and a `table`
  call — now live behind a `Box`, which makes `Value` 56 bytes. The same chain
  normalizes within about the stack it needed before parameters existed, and
  the test is back on the ambient stack.
- **Parameters are typed at the use: `(param "name" : t)`, with `--bind` for the
  host.** The old `--param` — a definition appended to the file and rewritten
  textually — and `cagara.toml [params]` are gone. A parameter is now declared
  where it is used and typed by its ascription; the value is supplied per run. A
  literal-mode compile substitutes it, and the value must fit one of `int`,
  `float`, `bool`, `string`, `date` or `timestamp`. `--bind` instead emits the
  target's placeholder (`$1`, `?1`, `:1`, `@p1`) and reports the ordered
  `(name, type, placeholder)` list above the statement and in `build --json`.
  One name takes one type, an untyped `param` is refused rather than guessed, a
  target with only positional `?` placeholders refuses `--bind`, and `--bind`
  refuses `--optimize`. `list`, `json`, `maybe` and `decimal` parameters are
  available under `--bind` only. The kernel gains one primitive, `__param`; the
  prelude's `param` is its one-line definition.
- **Compilation only compiles queries.** `--only` on a definition that is not a
  query is an error now, instead of printing the definition's type; `--types`
  remains the explicit type report. A manifest that still has `[params]` is
  refused as an unknown field, so a project cannot silently keep the old meaning.
- **`cagara build` compiles a tree, not one `main`.** `cagara build <path>...`
  builds every root query in every source under the paths, in walk order, and
  prints one `-- path: name` block per query. `--json` is one document for the
  whole run — `dialect`, `files[].queries[]` and the same `diagnostics` objects
  `check --json` writes, so a build system needs one parser and a failing run
  still has an answer on stdout. `--out DIR` writes one file per definition,
  named `<source stem>.<definition>.sql`, and refuses a stem collision rather
  than choosing one of the two sources silently; with `--json` the manifest
  names every file written. A scalar helper is not a query and produces no
  artifact, so a directory of table declarations builds to nothing and
  succeeds; a warning is reported and does not fail the run.
- **`cagara.toml` states a project's defaults.** The nearest `cagara.toml` at or
  above the working directory supplies the dialect a run compiles for when
  `--dialect` is absent, the definitions a source leaves to its caller
  (`[params]`, the same injection `--param` performs, including replacing a
  declared default while keeping the declared type), and the directory
  `cagara build --out` writes to when the flag is absent — relative to the
  manifest, so a command run deeper in the tree writes to the project. A flag
  wins over the file and `--no-config` ignores it for one run. Unknown keys, an
  unknown dialect, a non-scalar parameter or a file that does not parse fail the
  run instead of falling back to ANSI. `check` and `doc` read the parameters
  too, so a source that uses one is not reported as an unknown name by the tools
  that inspect it; `fmt` and the language server do not read the file.
- **`cagara doc` walks a directory.** `cagara doc --check prelude` — the
  command the manual tells a writer to run — failed with `Is a directory
  (os error 21)`, while `cagara fmt --check prelude` walked the same tree. The
  three commands that take a path now agree on what one means: `check`, `fmt`,
  `doc` and the new `build` walk the sources under it and read no other files.

## 0.6.0 — 2026-12-07

- **`values` makes a table of literal rows.** `values [{ id = 1, name = "ada" },
  { id = 2, name = "bob" }]` is a query source whose row is inferred from the
  records, so it can be filtered, joined, grouped and reused like a declared
  table. Every field must be a constant: a column reference, aggregate or
  window is refused when the query compiles, while `toDate`, `toDecimal`,
  `nothing` and `just` still build the typed literals a column needs. An empty
  `values []` takes its columns from the annotation. SQL has no portable
  table-valued `VALUES` constructor, so the compiler emits one `SELECT` per row
  joined by `UNION ALL`; a `nothing` column is cast to its declared type, and an
  empty table is one all-NULL row with `WHERE 1 = 0`. Trino/Presto/Athena,
  PostgreSQL and DuckDB get the native table-valued `VALUES` constructor with
  a quoted column list; the other targets keep the portable `UNION ALL`. The
  new kernel primitive is `__values`; the lowering lives in `Rel::Values`.
- **sqlglot-rust is 0.13.1, and three tables of target spellings are gone.**
  The two upstream fixes this work had already proposed
  ([#61](https://github.com/protegrity/sql-glot-rust/pull/61) ClickHouse
  `EXTRACT`/`DATEDIFF`, [#62](https://github.com/protegrity/sql-glot-rust/pull/62)
  `CAST` type names) landed in 0.13.1, so Cagara no longer spells them itself.
  - **One `EXTRACT` for every target.** ClickHouse's `toISOWeek`,
    `toDayOfWeek(x, 2)`, `toDayOfYear` and `dateDiff` are now generated by
    sqlglot, so `CAGARA_PART_*` is a typed `EXTRACT` everywhere; the
    PostgreSQL/ANSI `::INT` and SQLite's integer second are the only
    adjustments left, and both are about the language's `int` result rather
    than the target's field spelling. `daysBetween` now compiles on ClickHouse
    as `dateDiff(DAY, …)` instead of being refused.
  - **The type tables are one width rule.** `int_type` (`SIGNED` on MySQL) and
    the per-family half of `float_type` are deleted: a 64-bit cast is
    `DataType::BigInt` and a double is `DataType::Double`, which sqlglot spells
    `SIGNED`/`INTEGER`/`INT64` and `FLOAT`/`REAL`/`FLOAT64`/`BINARY_DOUBLE`/
    `DOUBLE PRECISION` per target. Cagara keeps only its own ANSI word,
    `DOUBLE PRECISION`, because the standard spelling is what portable output
    means there. A cast to `int` on Oracle, which used to say `BIGINT` and fail,
    now says `NUMBER(19)`; `toFloat` says `BINARY_DOUBLE`.
  - **T-SQL casts a decimal as `NUMERIC`, and BigQuery cannot cast one at all.**
    The target's type name now comes from sqlglot, so `toDecimal` on SQL Server
    says `NUMERIC(10, 2)` — its synonym for `DECIMAL`. BigQuery is refused:
    its `CAST` target is the bare `NUMERIC` (fixed at 38 digits, 9 after the
    point) and `NUMERIC(p, s)` is not accepted, so the declared `decimal p s`
    cannot be written. Cagara says that before generating SQL, in the language's
    own terms, instead of surfacing sqlglot's
    "does not support parameterized NUMERIC cast targets"; a `decimal` column is
    still readable there.
- **`json` is a value type, with `listToJson` and `jsonToList`.** `listToJson`
  builds a JSON array from a list (`to_jsonb`, `to_json`, `TO_JSON`,
  `CAST(… AS JSON)`, `toJSONString`, depending on the target); `jsonToList`
  reads a JSON array back as `maybe (list json)`, answering `nothing` when the
  value is valid JSON but not an array. The elements stay `json` values rather
  than being decoded into some guessed scalar type. The type is added to the
  scalar family (`json` in a column or signature), and the pair is lowered for
  PostgreSQL, DuckDB, Trino/Presto/Athena, BigQuery, Materialize and RisingWave.
  Spark/Databricks and ClickHouse can build the value but cannot hold a nullable
  array of JSON values, so `jsonToList` refuses there; ANSI has no JSON value and
  refuses both. `jsonToList` is strict on invalid JSON, like `parseDate`; a
  `try` spelling is not part of this round.
- **Materialize and RisingWave get the list mapping functions.** Both are
  PostgreSQL-flavoured and expose `UNNEST ... WITH ORDINALITY`, so
  `listMap`/`listFilter`/`listFlatMap` use the same ordered-UNNEST lowering as
  ANSI. Their empty array is the untyped `'{}'` literal rather than ANSI's
  `ARRAY[]`. This closes the last target that had the array type without a
  mapping lowering; the list functions now cover every target the capability
  table gives arrays.
- **ANSI lists can be mapped, filtered and flattened.** ANSI has arrays but no
  lambda, so `listMap`/`listFilter` lower to a scalar subquery over standard
  `UNNEST(xs) WITH ORDINALITY`, aggregating in index order with `ARRAY_AGG`; the
  empty list is the empty-array constructor, because `ARRAY_AGG` answers NULL on
  no rows. `listFlatMap` chains a second correlated ordered `UNNEST` and orders
  by the outer then inner ordinality. The `UNNEST` column list is the part
  sqlglot's table function cannot express, so a `CAGARA_ANSI_UNNEST` marker (and
  a flat-map variant) carries it to `finalize`. ANSI is no longer a target that
  refuses these functions; only a dialect with no array type does.
- **The list functions now reach BigQuery, and ClickHouse sorts any key
  list.** BigQuery has no lambda, but it does have array subqueries: `listMap`,
  `listFilter` and `listFlatMap` lower to correlated
  `ARRAY(SELECT … FROM UNNEST(xs) AS x)`, with a second `UNNEST` for the flat
  map and a `WHERE` for the filter. The element is the `UNNEST` range variable,
  so an outer column is still a correlated reference and the empty list is an
  empty array. sqlglot has no `ARRAY(subquery)` node, so the backend emits a
  `CAGARA_BQ_ARRAY_SUBQUERY` marker and `finalize` rewrites it. ClickHouse's
  `arrayAggBy` previously refused every `desc` key because `arraySort` has no
  comparator; an all-descending key list is now one `arrayReverseSort`, with a
  leading `isNotNull` flag per key so the reverse keeps NULLs last, and an
  all-ascending list still uses `arraySort`. A mixed `asc`/`desc` list cannot be
  one sort, so ClickHouse ranks each key's sorted distinct values and sorts once
  by the rank tuples — negated for a descending key — which puts both directions
  and NULLS LAST into one order. BigQuery's `ARRAY_AGG … ORDER BY`
  takes no `NULLS LAST`, and its ascending default is NULLS FIRST, so an
  ascending key gains a leading `key IS NULL` key and a descending key simply
  drops the clause (its default is already NULLS LAST).
  ANSI remains the one list target with neither a lambda nor an array subquery,
  and refuses both.
- **`listFlatMap` maps to a list and flattens one level.** One symbolic element
  is still enough: the function's body is a `list ?b`, and the target's own
  flatten concatenates the packets — DuckDB `flatten(list_transform(…))`, Trino
  and Spark `flatten(transform(…))`, ClickHouse
  `arrayFlatten(arrayMap(…))`. PostgreSQL has no flatten function either, so it
  uses ordered `UNNEST(...) WITH ORDINALITY` plus `array_agg`; BigQuery has no
  flatten either, so it expands the inner list with a second correlated `UNNEST`
  (see the entry above). The `__list` primitive gains a `flatMap` tag; the surface count
  is unchanged.
- **DuckDB 2 is the only DuckDB now, and its lambda syntax is the current one.**
  DuckDB 2 reads `lambda x: body`; the `x -> body` form that 1.x used is a
  deprecation that 2.0 rejects by default. sqlglot 0.13 still generates the arrow
  for every target and has no dialect hook, so the backend builds a uniquely named
  `CAGARA_LAMBDA(x, body)` marker and `dialect::finalize` rewrites it to
  `lambda x: body` with a quote-aware, parenthesis-balanced scan. The marker is in
  the internal `CAGARA_*` namespace, which a user `sql` template cannot reach. The
  CI pin moves from v1.5.6 to v2.0.1, and the archive from the 1.x
  `duckdb_cli-*.zip` to 2.x's `duckdb-cli-linux-amd64.tar.gz`; the workflow's
  SHA-256 is for that archive, and `duckdb --version` still prints the pinned
  `v2.0.1`.
- **`list` is native on Trino, Spark/Databricks and ClickHouse.** The array type
  and the list functions were limited to ANSI, PostgreSQL and DuckDB; the three
  higher-order-function targets get their own spellings: Trino
  (`ARRAY[…]`, `array_agg`, `cardinality`, `contains`, `element_at`, `concat`,
  `transform`/`filter`), Spark/Databricks (`array`, `collect_list`, `size`,
  `array_contains`, `element_at`, `concat`, `transform`/`filter`) and ClickHouse
  (`array`, `groupArray`, `length`, `has`, `arrayElement` behind an out-of-range
  guard, `arrayConcat`, `arrayMap`/`arrayFilter`). `distinctAgg (arrayAgg …)`
  becomes `collect_set` on Spark and stays `groupArray(DISTINCT …)` on ClickHouse;
  `filtered` is already the portable `CASE` on both, and `collect_list`/
  `groupArray` drop the NULLs the `CASE` makes, so it keeps its meaning.
  **BigQuery follows the same round**: `[…]` literals, `ARRAY_AGG`, `ARRAY_LENGTH`,
  `value IN UNNEST(xs)`, `SAFE_OFFSET`, `ARRAY_CONCAT`, and
  `CROSS JOIN UNNEST(xs) AS value`. It has no lambda, so the mapping functions
  use the array subquery described above. A filtered `arrayAgg` is
  `ARRAY_AGG(CASE … IGNORE NULLS)`: the CASE's
  NULLs are exactly the rows the predicate rejects, and IGNORE NULLS drops them.
  `arrayAggBy` works on Spark/Databricks by collecting
  `named_struct('v', value, 'k0', key0, …)` and sorting it with `array_sort` and
  a comparator that walks the keys in order and puts NULL last in both
  directions. ClickHouse sorts `groupArray(tuple(value, key…))` with
  `arraySort`/`arrayReverseSort`, as the entry above describes. `unnest` is also lowered for
  Trino/Presto/Athena: `CROSS JOIN UNNEST(xs) AS t(value)` names its column with
  a column list sqlglot's `TableSource` cannot express, so the lowerer emits a
  `CAGARA_UNNEST` marker and `finalize` appends `(value)` after the alias.
  ClickHouse gets `ARRAY JOIN xs AS value` from a `CAGARA_ARRAY_JOIN` marker, and
  Spark/Databricks get `LATERAL VIEW explode(xs) t AS value` from a
  `CAGARA_LATERAL_VIEW` marker. Spark's generator is a clause, not a join, so
  `Stage::has_generator` makes a later join wrap the stage rather than write a
  JOIN after the LATERAL VIEW. The capability table, `Prelude` docs and the dialect table in
  `docs/SQL-DIALECTS.md` carry the new rows.
- **Lists can be mapped and filtered with an ordinary lambda.** `listMap f xs` and
  `listFilter p xs` apply a compile-time Cagara function to every element, in order;
  the body may read the enclosing row (`x => x * .factor`). A Cagara lambda
  beta-reduces, so the normalizer applies it to a **symbolic element** — a name with
  the element's type, not a column — and the backend binds that name in the target's
  scope. DuckDB gets `list_transform`/`list_filter` with a real lambda. PostgreSQL has
  no lambda, so it gets an ordered scalar subquery over `generate_subscripts(xs, 1)`
  with `array_agg` (`generate_subscripts`, not a bare `unnest`, because the order is
  the point), and the empty list is `array_agg`'s NULL coalesced with `'{}'`. ANSI has
  the array type but no lambda and refuses with a message naming the targets that
  have one. A list produced by `arrayAgg` in the same `agg` is refused as well: the
  aggregate is not a column yet, and a later stage is the spelling. The binder name is
  chosen against the body's own column list, so an outer column called
  `cagara_elem_1` cannot be shadowed (`listMap (x => x + .cagara_elem_1) .xs` binds
  `cagara_elem_2`). PostgreSQL's subquery index alias is chosen the same way
  (`cagara_idx_N`), because that alias is in scope over both the body and the list
  expression. Measured on DuckDB and PGlite: `[1,2,3]` maps to `[2,3,4]` and
  filters to `[3]`, the empty list stays empty, and a closure over a row column
  agrees on both. The kernel gains `__list` (one primitive, two tags); the surface is
  28 primitives.

- **sqlglot-rust is 0.13.0, and `CAGARA_NOW` and `CAGARA_STRPOS` are gone.**
  The four upstream PRs Cagara's differential had argued for
  ([#53](https://github.com/protegrity/sql-glot-rust/pull/53),
  [#54](https://github.com/protegrity/sql-glot-rust/pull/54),
  [#55](https://github.com/protegrity/sql-glot-rust/pull/55),
  [#56](https://github.com/protegrity/sql-glot-rust/pull/56)) all landed in
  0.13.0: `POSITION`/`STRPOS` use each target's function and argument order,
  SQLite gets `CURRENT_TIMESTAMP` and `STRFTIME`-based `EXTRACT`, PostgreSQL
  casts operator operands, the Hive family keeps the time of day, date
  formatting and truncation use the target's functions, and NULL ordering and
  `FULL JOIN` are exact. Two names no longer need Rust: `currentTimestamp`
  writes `CURRENT_TIMESTAMP` and `strpos` writes `STRPOS(haystack, needle)`,
  so the backend spells them as `CURRENT_TIMESTAMP`/`NOW()`/`GETDATE()` and as
  `POSITION(needle IN haystack)`/`LOCATE`/`INSTR`/`CHARINDEX` (ClickHouse's
  haystack-first `POSITION` included). The date arithmetic and truncation
  names stay for the result type, not because ClickHouse lacks the functions:
  PostgreSQL's `d + INTERVAL` and `DATE_TRUNC` answer a timestamp, Spark's
  `DATE_TRUNC` does too, SQLite's `CAST(… AS DATE)` is numeric affinity, and
  ClickHouse has no `TIMESTAMP` type, so a single template cannot preserve the
  `date`/`timestamp` the checker assigned. `CAGARA_PART_*` stays only for
  ClickHouse's four rejected `EXTRACT` fields; `TRY_CAST`, the format patterns
  and the width-aware casts are separate. The per-family `PART` table for the
  other targets is gone: 0.13.0 already spells them, including SQLite's
  `STRFTIME` and the DOW/DOY numbering, so the intrinsic emits the typed
  `EXTRACT` and keeps only the ANSI numeric cast and SQLite's integer second.
  The PostgreSQL expectation changed from `STRPOS(s, '@')` to
  `POSITION('@' IN s)`.
- **The dialect surface is the 18 upstream Official dialects.** `sqlglot-rust`
  recognizes 30 names, but 12 of them are *Community* dialects (`doris`, `dremio`,
  `drill`, `druid`, `exasol`, `fabric`, `materialize`, `prql`, `risingwave`,
  `singlestore`, `tableau`, `teradata`). Cagara exposed all 30 while only ever
  testing a few, so `--dialect` advertised targets whose date/string rewrites were
  never more than a parser spelling. The list is now the Official set; a Community
  name is an unknown dialect, while the usual aliases (`postgresql`, `mssql`,
  `sqlserver`) still resolve. The VS Code settings, the coverage tables in
  `docs/SQL-DIALECTS.md` and the engine matrix were trimmed to match, and
  `only_the_official_dialects_are_exposed` pins both the count and the refusal.
  The internal capability table still matches the upstream enum exhaustively, so an
  upstream dialect is a compile-time decision rather than a target that silently
  appears.
- **A local sweep ran the shared suite on MariaDB, Trino, ClickHouse and Spark,
  and fixed the dialect bugs it found.** The engines were set up by hand
  (MariaDB 11.4.14 from its tarball, Trino 435 on Java 17, ClickHouse 24.8.4.13
  `local`, Spark 3.5.3 in local mode), and each ran the same `engines_agree`
  cases as SQLite, DuckDB, PostgreSQL and SQL Server.
  - **The MySQL family could not cast to `BIGINT`.** `toInt`, `sign`/`cbrt` and
    the integer division helper emitted `CAST(… AS BIGINT)`; MariaDB rejects that
    as a syntax error (`SIGNED` is the cast target). The integer type is now one
    table, `int_type`, and every integer cast uses it.
  - **Two per-engine setup scripts had drifted from the shared tables.** Both the
    MySQL and Trino setups were missing `weeks` and `unicode_names`, so those
    cases failed on a table that the shared `TABLES` declares; they are added, and
    the frame case that ordered rows inside a peer group without a tie-break now
    has one.
  - **ClickHouse is not ANSI with a different accent.** `join_use_nulls = 1` and
    `prefer_column_name_to_alias = 1` are now in the query's `SETTINGS`: without
    the first, an unmatched outer-join side is `0`/`''` instead of NULL (and
    `countOf` counts it); without the second, `SELECT a AS id, id AS a` is a
    cyclic-alias error and a later expression reads the output alias. A bare
    `UNION` gets `DISTINCT`; `/` is float division, so `CAGARA_IDIV` uses
    `intDiv`; `STRPOS`/`CHR` are `position`/`char`; two-argument `log` does not
    exist, so `logBase` divides natural logs; `EXTRACT(part FROM x)` does not
    exist at all, so date parts, truncation and arithmetic use `to*`/`dateAdd`.
    Grouping sets are `Emulated` into `UNION ALL` because a ClickHouse subtotal
    fills a missing key with the type's default, not NULL. `GROUPS` frames and
    correlated subqueries (which `markExists`/`semiJoin`/`antiJoin` lower to) are
    refused with a message naming what to write.
  - **Spark, Databricks and Hive do not read a doubled quote.** `WHERE name =
    'it''s'` is a string, a second string and a parse/concatenation, not an
    apostrophe; the PostgreSQL-family backslash spelling is used there now.
    Measured on Spark 3.5.3. Spark and Databricks also have no `GROUPS` frame,
    and now refuse it instead of leaving it to the parser.
- **The sqlglot emulation runs again on sqlglot 30.37.0, with its blind spots
  recorded.** Enabling the Python route (`CAGARA_PYTHON`) immediately failed on
  four integer-division cases, the two ANSI list cases and one T-SQL float case.
  Those are now in `EMULATION_BLIND` with the measurement on the real engine that
  checks them, and the statements sqlglot cannot translate (`@@DATEFIRST` and
  ANSI `INTERVAL '1' DAY`) are in `EMULATION_UNREADABLE`. 527 statements go
  through the emulator.
- **The shared differential suite ran on a real SQL Server, and six functions it
  compiles were wrong.** A manual pass on SQL Server 2022 (`16.0.4315.2`, Linux)
  executed the 135 cases in `engines_agree` that compile for it (the other five
  are list and frame refusals by design), which until now had only been
  translated to DuckDB. Six function names are not what SQL Server has — measured
  as "not a recognized built-in function name" — and one type is something else:
  `LN` is `LOG(x)`, `LOG2` is `LOG(x, 2)`, `CHR` is `CHAR`, `REPEAT` is
  `REPLICATE`, and `LPAD`/`RPAD` do not exist at all (they are now
  `RIGHT(REPLICATE(fill, n) + s, n)` / `LEFT(s + REPLICATE(fill, n), n)`, with
  T-SQL's trailing-space-insensitive `LEN` corrected the same way `length` is).
  The two-argument `LOG` is value-first on SQL Server and BigQuery while the
  language's `logBase base x` is base-first, so `logBase 2.0 8.0` answered
  `LOG(2.0, 8.0)` — log base 8 of 2, rounded to `0` — instead of `3`.
  `TIMESTAMP` on SQL Server is `ROWVERSION`, so `toTimestamp` and every date
  function that casts to a timestamp now cast to `DATETIME2`; `weekOfYear
  (toTimestamp …)` had failed with "Explicit conversion from data type timestamp
  to date is not allowed". After the fixes all 135 cases return identical rows on
  SQL Server 2022 and DuckDB. Three were order-only before: two sorted a
  user-chosen `"~"` NULL sentinel, whose place among letters is collation-
  dependent, and one had an unspecified tie order; those shared cases now use
  `nullsLast` and an explicit tie-break, so the comparison is portable rather
  than recorded from one engine's collation.
- **T-SQL's `FORMAT` gets .NET patterns, not Java's.** `FORMAT` reads .NET custom
  date strings, and the backend was sending Java's. Measured on a real SQL Server
  2022: `dayName` returned the literal text `EEEE` instead of `Wednesday`,
  `formatDate "%j"` returned `DDD`, and `formatDate "100%%"` returned NULL
  (`.NET` reads `%%` as an invalid pattern). Weekday names are now `ddd`/`dddd`,
  a literal percent is the quoted `'%'`, and `%j` — which .NET has no token for —
  is decomposed into a zero-padded `DATEPART(DAYOFYEAR, …)` joined with `+`
  (`CONCAT` would turn a NULL date into text). The report example's ten queries
  now return the same rows on SQL Server 2022 and DuckDB.
- **A T-SQL sort key cannot be an alias inside an expression, or a condition.**
  Measured: `ORDER BY CASE WHEN label IS NULL …`, which is how `NULLS LAST` is
  emulated on T-SQL, is "Invalid column name 'label'" even though `ORDER BY label`
  is fine — `adults` in the report example failed. The emulation now substitutes
  the projection's expression inside the CASE and leaves the plain key as the
  alias. `nullsFirst (asc .name)` lowers to a boolean key (`ORDER BY name IS NULL
  DESC`), which T-SQL also rejects; sort keys that are conditions now become the
  same 1/0 CASE a boolean column gets.
- **Release builds are one LTO unit and stripped**, and the workspace no longer
  claims an MSRV a dozen minor versions behind the toolchain it builds with:
  `rust-version` names the pinned compiler's minor (1.100). CI also runs the
  language's own formatter over `prelude/` and `examples/`, so the sources a
  reader copies cannot drift from canonical formatting.
- **`weekOfYear` is the ISO week, including at the year's edges.** The formula
  read the day of the year of the date itself, so a January 1 that starts a week
  in the previous ISO year answered `0` — outside the `1–53` the function
  promises — and the last days of a December answered `53` where the ISO year
  says `1`. It now finds the Thursday of the date's week and numbers *that*
  week, which is the number `EXTRACT(WEEK …)` returns: 2021-01-01 is 53,
  2023-01-01 is 52, and 2024-12-30 is 1. `week_of_year` in `engines.rs` runs
  those boundaries on SQLite and DuckDB, with the middle-of-year and Thursday
  cases as controls. The timestamp overload the field-reader table already
  promised is there too: it drops the time of day first.
- **A formatting-only specifier is refused in a parse format.** `parseDate "%B %d"`
  compiled for the targets whose parser reads a name and was refused on SQLite
  and T-SQL, so whether a program compiled depended on `--dialect` — and the
  parsers that accept one disagree about spelling, case and locale. `%j` was
  worse: `parseDate "%Y%j" "2024060"` answered `2024-02-29` on DuckDB and
  `2024-01-01` on SQLite and T-SQL, whose slicing path had no width to read the
  field into and dropped it silently. Both are now one message on every target,
  checked before either target's own path; `formatDate` still takes
  `%b`/`%B`/`%a`/`%A`/`%j`.
  `a_date_format_is_written_once_and_spelled_per_target` pins both refusals on
  DuckDB, SQLite and PostgreSQL.
- **A column read no longer reorders a query.** `users & where (.age > 1)`
  printed `query { age, id, name, active }` while its SQL selected `id, name,
  age, active`: the predicate was checked before the subject, and `.age` bound
  its row to `{ age | ?tail }` immediately, so closing the tail appended the
  remaining fields after `age`. A reference is now a deferred `Cons::Field`
  requirement, checked when the subject's closed row is known, so the subject
  decides the order and the type. The requirement travels in a helper's scheme
  (`adult = .age >= 18` still says it needs `age`) and is rendered by
  `--types`; diagnostics for a missing column now point at the reference.
- **`Prim::contract()` is the only contract table.** The nine primitives the
  checker types itself are named once, by `Prim::contract()`; `prim_type`
  matches the `Contract` value exhaustively and `has_stage_contract` is derived
  from it. A new contract can no longer be added to one list and missed in the
  other.
- **The four joins are one primitive with a kind tag.** `__innerJoin`,
  `__leftJoin`, `__rightJoin` and `__fullJoin` become `__join` with the tag
  `inner`/`left`/`right`/`full`. They already shared a constructor, an IR node,
  a lowering arm and one type rule; the tag keeps the word as data and removes
  three `PRIMS` rows. `PRIMS` is now 27.
- **`nullsLast` and `valuemapper` stay, after evaluation.** `nullsLast` is `id`
  and is kept because the name states an otherwise invisible default;
  `valuemapper` is the kind that lets `mapValue ?w ?r` quantify its wrapper, not
  a spelling. `docs/MINIMALITY.md` records both.

- **One spelling per stage.** The ten stage aliases (`&?`, `&=`, `&+`, `&*`,
  `&.`, `&-`, `&|`, `&!`, `&^`, `&~`) and the four join symbols (`?`, `<?`,
  `?>`, `<?>`) are removed; a stage is its named definition applied with `&`.
  They were wrappers with no rule of their own, and the language paid for them
  in grammar, documentation and tests that existed only to keep the spellings in
  step. The operator table drops from 34 spellings to 20.
- **`mapValue` is a type former, not a stage.** `q & mapValue "nullable"` and
  its `"list"`/`"id"` siblings are gone; `mapValue ?w ?r` remains in the
  signatures of `select`/`update`/`agg` and in a join's null-extended row, which
  is the use that carried the rule. The stage had no uses in the reference port,
  and `"nullable"` restated what an outer join already produces. This removes a
  primitive, a constraint, a row stage, an arena payload and the `valueLabel`
  type constructor.
- **The stage classification lives with the primitives.** `RowStage` and
  `Prim::stage` now sit in `primitive.rs`, so "which primitive is a stage" and
  "which has a compiler-side contract" are asked of one table instead of a list
  in the checker that could drift from it. `docs/MINIMALITY.md` records the
  criteria, the budget and what was removed.

- **A repeated `--param` is a usage error, not a corrupted query.** The
  override edits were collected one per flag and applied from the end without
  coalescing equal spans, so `--param n=1 --param n=2` on a file that declares
  `n` either panicked (`range end index 13 out of range for slice of length
  11`) or wrote one value into the other's span — `--param n=12345 --param n=2`
  emitted `LIMIT 245`. One value per name is checked when the flags are parsed:
  exit 2, and no statement is produced.
- **`--param` behaves the same on a BOM file.** The wrapper parsed the raw
  bytes while the workspace strips the BOM, so a declared parameter was not
  found and the flag appended a second definition — "`n` is defined more than
  once" for a file that declares it once. The text is stripped before the body
  spans are read, which is what the rest of the tool does.
- **`--param` supplies definitions; it does not ask for `main` to be called.**
  Any parameter used to force the `__cagara_args` wrapper, so a library with an
  unused parameter failed with "unknown name `main`" and a scalar `main` passed
  because the wrapper hid the entry-point check. The wrapper is now built only
  for `--arg` and for a dotted `--only`, which are the two requests that
  actually name a call.
- **An unreadable directory is not a clean check.** The `ignore` walk's errors
  were all discarded, including `Permission denied`, so `cagara check dir/` and
  `cagara fmt dir/` exited 0 for a tree they never read — the one answer a
  pre-commit gate must not give. A missing file (a dangling link, or an entry
  that vanished during the walk) is still skipped, and a symlink loop still
  stops at the loop; every other walk error fails the command.
- **A closed stdout keeps the exit status the command computed.** `BrokenPipe`
  was mapped to success in `main`, so `cagara fmt --check . | head` and
  `cagara check --json . | grep` exited 0 after finding a failure. A write to a
  closed stdout is now dropped and the command finishes, so its own verdict is
  still the exit status.
- **A failed stderr write is not an internal error.** `eprintln!` panics on a
  write error, so `cagara q.cagara 2>/dev/full` and `... 2>&1 | head -0` exited
  101 with a panic message for a condition the exit status already covers. Every
  diagnostic now goes through one helper that ignores the write error.
- **`--types` prints each diagnostic once, in source order.** The erasure
  diagnostics were collected in a `HashSet` and printed by iterating it, so the
  same finding could appear twice and the order changed between runs. They are
  now deduped in definition order, and every diagnostic — syntax error,
  warning, `--types` error, `check` output — is rendered against the path the
  user typed instead of the canonical one.
- **An unknown `--dialect` lists the targets.** The message named only the
  value; it now ends with the list `cagara_sql::DIALECT_NAMES` holds. That list is new and single: the CLI's
  error and the engine-verification table both read it, so a name added upstream
  has one place to be added here, and a test checks every entry parses.
- **A document opened with a parse error or a missing import is reported on the
  first publish.** `Workspace::add_buffer` adds a new module through `add`,
  which records its parse and import diagnostics in `file_diags` but never folds
  them into `ws.diags` — only the constructors and `set_source` did. The editor
  showed a clean file until the first keystroke while `cagara check` rejected
  it: the green-editor, red-CI failure the server exists to prevent.
- **Incremental changes clamp a column past the end of its line.** The protocol
  says a character beyond the line's length means the line's end; the server
  dropped such an edit instead, leaving the document one edit behind while the
  version advanced. A range that cannot be placed at all — a line that does not
  exist, or a column inside a UTF-16 surrogate pair — now drops the whole
  notification *without* committing the partial burst or the version, and logs
  a warning asking for the file to be reopened; the rest of a burst used to be
  applied to the unmodified text.
- **Formatting an astral character at the end of a file no longer corrupts it.**
  The last position of a text without a trailing newline was counted in
  Unicode scalar values while every other range is in UTF-16 units, so a file
  whose last line ends in an emoji got an end position one unit short of the
  text. It counts UTF-16 units now.
- **A late `$/cancelRequest` does not cancel the next request that reuses its
  id.** A cancel read after its request had been answered was remembered as if
  it were early, so a client that reused the id (legal JSON-RPC) had the new
  request answered `RequestCanceled`. Recently answered ids are remembered too,
  so a late cancel is recognised and ignored while an early one still works.
- **Find references, rename and go-to-symbol see every open document.** The three
  project-wide questions searched `modules_reachable_from(ws.root)`, which is the
  tab that was last selected and what it imports. A library does not import the
  files that use it, so renaming from the defining file rewrote the declaration and
  missed every importer — a rename that looked complete and broke the project — and
  "find all references" on a shared definition listed only itself. With two
  unrelated files open, `workspace/symbol` could not find the names in the first
  one at all. The server now passes every open document as a root, and the analysis
  takes the union; the old single-root entry points remain for one-file callers.
- **Creating a library clears the importer's "cannot import" error.** Imports were
  linked when a module was added and never afterwards: `reload_from_disk` only
  re-reads modules already loaded, and `set_source` changes text rather than links.
  Opening the missing library — or creating it outside the editor, which arrives as
  a `didChangeWatchedFiles` event — left the error on screen until the import line
  was touched. Opening a buffer that satisfies a failed import now asks for a
  rebuild, and a watcher event for a file the graph does not know does the same.
- **Documentation brought back in line with the compiler.** `toDecimal` returns
  `decimal p s`, not `float`; `try*` casts do compile on SQLite; `filtered`
  emits native `FILTER` where the target has it (the `CASE` form is the
  fallback); `list` also exists on ANSI, Materialize and RisingWave; `like` is
  case-sensitive except on the MySQL family, where it follows the column's
  collation; `--dialect` *can* decide whether a program compiles; `markExists`
  is `merge ?r { exists = bool }`; the nullable `sum`/`avg`/`min`/`max`
  overloads and the decimal `round`/`roundTo` are written out; the normalizer's
  depth limit is 64 and its fault class is `Control::Program`; `README` and
  `CAGARA` list `--param`, `check` and `doc`; `ENGINE-TESTS` counts two engines
  from `nix develop`, not three; `CONTRIBUTING` and the CI comment match the
  current test/binaries counts. The catalog test now also covers every dialect
  the crate accepts (30 names, 8 of them previously missing from `VERIFIED`),
  and one broken relative link and one duplicated section number are fixed. The
  pipeline snapshot was re-recorded because the corrected prelude comments moved the
  byte spans of the definitions after them; the erased queries are unchanged.
- **`sqlglot-rust` 0.12.0, and `daysBetween` uses its `DATEDIFF`.** The 0.12.0
  release fixes date arithmetic keeping its value and unit, and gives `DATEDIFF`
  the argument order and form of each dialect. The per-dialect table in
  `CAGARA_DAYS_BETWEEN` is gone; the intrinsic now builds the typed `DateDiff`
  and keeps only the cast from a string literal to a date, which a template
  cannot apply selectively. The emitted SQL follows upstream on each target
  (PostgreSQL date subtraction, SQLite `UNIXEPOCH`, Trino `DATE_DIFF` over
  day-truncated operands), and the targets with no exact translation — Oracle,
  ClickHouse, Teradata — now refuse instead of writing an unverified date
  subtraction. `CAGARA_ADD_*` stays until the two remaining date-arithmetic gaps
  in `docs/SQLGLOT-UPSTREAM.md` (0.8 and 0.9) close.
- **`countDistinct` is an equation, not a second template.** It is now
  `distinctAgg (countOf e)` in the prelude, the combinator spelling of the same
  query, instead of two `sql "COUNT(DISTINCT $1)"` bodies. The emitted SQL is
  unchanged; the pipeline snapshot was re-recorded only because the prelude's
  text length moved the spans of the definitions that follow it.
- **The kernel has a ledger.** [`docs/KERNEL.md`](docs/KERNEL.md) lists every
  primitive and says why it cannot be a prelude equation.
  `the_kernel_ledger_lists_every_primitive` fails when `PRIMS` changes without
  the page, so adding a primitive is a deliberate edit to both rather than a
  quiet one.
- **The toolchain is 1.100.1, and the workspace is formatted with it.**
  `rust-toolchain.toml` and both workflows name the same exact version, and the
  workspace is laid out by that rustfmt — a few match arms and `unreachable!`
  bodies that 1.100.0 left alone moved. The pin exists so a local `cargo fmt`
  on a different stable cannot be what decides CI.
- **The language server's formatting edits use `similar`.** The line-level
  patience diff that turns a whole-file format into the edits for the lines that
  changed was a hand-written compare/anchor/LIS pass; it is now `similar`'s
  `Algorithm::Patience`. The edit shape is unchanged, and the tests that pin it
  are the ones that checked the old implementation.
- **Diagnostic carets line up under wide characters.** The excerpt's padding and
  underline are counted in display columns (`unicode-width`) rather than
  characters, so a CJK glyph — two columns wide — no longer draws the carets one
  place to the left of the text they name.
- **A directory check follows the repository's ignore files.** The source walk
  that `cagara check` and `cagara fmt` share uses `ignore`, so `target/`,
  `node_modules/` and any other `.gitignore`d directory are not walked: a
  directory check reports the project's diagnostics instead of those of
  generated files, and a project that ignores a generated directory needs no
  rule from the tool. Hidden directories are still skipped and hidden *files*
  are still sources; a file named on the command line is still checked as
  itself.
- **`--json` output is written by `serde_json`.** `check --json` and `doc --json`
  no longer hand-roll string escaping; the escaping rules were the part easy to
  get wrong (control characters, quotes), while the layout stays line-oriented
  for the consumers that read it a line at a time. A `check` object's fields are
  now in alphabetical order, which no JSON consumer should depend on.
- **The `IS NULL` rewrite moved into the SQL backend.** `x == nothing` used to be
  rewritten to `x IS NULL` by the normalizer, which matched the `_==_`
  template's text (`$1 = $2`) — the one place the kernel still read a library's
  spelling to decide a meaning. The kernel now normalizes the comparison to the
  template as written, with the `nothing` literal as its argument, and the
  backend rewrites the *parsed* template: an equality with a NULL literal becomes
  `IS [NOT] NULL`, whatever spelling the template used (`$1=$2`, `$1 != $2`).
  That is where the rule belongs: it is a fact about SQL's `=`, not about the
  language. The emitted SQL is unchanged, the checked type stays `maybe bool`,
  and `nothing == nothing` is still left as `NULL = NULL` (unknown).
- **`nothing` is a literal, not a prelude definition.** It was
  `nothing : expr ?g ?r (maybe ?a) = sql "NULL"` in the prelude, and the
  normalizer recognised the NULL *value* by matching that template's text
  (`sql.trim() == "NULL"`) to rewrite `x == nothing` as `x IS NULL`. `nothing`
  is now one of the language's literals, beside `true` and `false`:

  ```cagara
  -- no prelude
  n : expr ?g ?r (maybe int) = nothing
  ```

  Its type is `expr ?g ?r (maybe ?a)` — the scheme the prelude used to declare —
  and the rewrite tests the checked term (`Lit::Null`), so an alias is the same
  value and no library body is read. A prelude-free file can now write `nothing`,
  which is what a value of the language should allow. The emitted SQL is
  unchanged, and a definition that happens to be named `nothing` cannot shadow
  the literal (the same way `true`/`false` cannot).
- **The four set operations are one primitive with a checked tag.** `union`,
  `unionAll`, `intersect` and `except` share one type rule and one arity; only
  the SQL word differs. The word is now a tag on the definition:

  ```cagara
  union   : query ?b -> query ?a -> query ?a = primitive "__set:union"
  unionAll: query ?b -> query ?a -> query ?a = primitive "__set:unionAll"
  ```

  The tag is validated against a closed table, so `__set:nope`, a missing tag on
  `__set`, and a tag on a primitive that takes none are all errors at the
  definition, with the alternatives in the message. Primitives go 34 to 31, the
  emitted SQL is unchanged, and the checker still records the stage from the
  definition because the body form is still a primitive application. This is the
  variant-as-data rule without the arity change a label argument would have
  forced on the checker's combine recording.
- **A grouping set and a sort direction are data, not variants.** `rollup e` and
  `cube e` differed only in the SQL word, and so did `asc e` and `desc e`; each
  pair shared one type rule. They are now one primitive each, with the word as a
  **label** the prelude passes:

  ```cagara
  sortKey : symbol ?k -> expr col ?r ?a -> sortkey ?r = primitive "__sortKey"
  asc : expr col ?r ?a -> sortkey ?r = e => sortKey "asc" e
  desc : expr col ?r ?a -> sortkey ?r = e => sortKey "desc" e

  grouping : symbol ?k -> expr col ?r ?a -> expr agg ?r (maybe ?a) = primitive "__grouping"
  rollup : expr col ?r ?a -> expr agg ?r (maybe ?a) = e => grouping "rollup" e
  cube : expr col ?r ?a -> expr agg ?r (maybe ?a) = e => grouping "cube" e
  ```

  Primitives go 36 to 34, and the surface syntax is unchanged: `asc .x`,
  `order [desc .y]`, `agg { k = rollup .kind }` read and emit exactly as before.
  A word outside the two is a program error (`"up" is not a sort direction`),
  not a compiler gap. This is the "variant-as-data" rule: a variant that only
  selects a SQL word and shares the type rule is data, so it belongs in a label
  and an equation.
- **A template can name its type parameters.** A `sql` body may write a *type
  hole* `$name` beside its value holes `$1`…: `name` is a variable of the
  definition's declared signature, and the template is lowered with the type
  that variable got **at that use**, spelled as ANSI SQL (`BIGINT`,
  `DOUBLE PRECISION`, `VARCHAR`, `BOOLEAN`, `DATE`, `TIMESTAMP`,
  `DECIMAL(p, s)`, or a decimal parameter's digits):

  ```cagara
  castAs : expr col ?r ?a -> expr col ?r ?b = sql "CAST($1 AS $b)"
  ```

  Two uses at two result types emit two different casts, which is what makes the
  hole a piece of typing rather than a name for one fixed spelling. The
  substitution reads the checker's recorded instantiation; it is not a second
  inference. A row, phase, or mapper variable has no spelling and is a program
  error at the template, as is `maybe`/`list`.

  This removes the last place the kernel recognised a prelude template's text.
  `avg` over `decimal` used to write `CAGARA_EXACT_AVG($1)` and the normalizer
  injected the scale by matching that exact string; the definition is now
  `sql "CAGARA_EXACT_AVG($1, $s)"`, the rule is stated in the signature, and the
  emitted SQL is unchanged.

- **Frames are data: eight primitives and two types leave the kernel.** A window
  frame was built by `rows`/`range`/`groups` and five bound primitives, with a
  `frame` and a `bound` type of its own. It is now an ordinary record that the
  prelude builds and the core interprets:

  ```cagara
  bound : { at = string, offset = int }
  frame : { unit = string, start = bound, end = bound }
  ```

  `preceding`/`following` take a compile-time `int`, so a column offset is a
  **type** error at the call site instead of `internal error in main`, and a
  constant offset such as `preceding (1 + 2)` now folds to `3 PRECEDING`
  instead of being refused. The kernel keeps one frame rule — the
  well-formedness check `checked::frame` — and one decoder that rejects a word
  naming no unit or bound. `frame` and `bound` are no longer type names: a
  signature that annotated one must write the record type instead, and
  `docs/CORE.md`, `docs/LEARN.md`, `CAGARA.md` and the prelude reference say so.

  The count the change is for: primitives 44 to 36, type constructors 34 to 32,
  and `normalize/frame.rs`, the `Fold` accumulator, and three `Value` variants
  are gone. The move also changes the diagnostic for a malformed frame from a
  compiler fault to a program error at the window spec.
- **`just` is a constructor again, not an overloaded coercion.** It had two
  definitions:

  ```cagara
  just : expr ?g ?r ?a         -> expr ?g ?r (maybe ?a) = sql "$1"
  just : expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a) = id
  ```

  The second one is wrong in the way that matters: `maybe` is idempotent, so
  `just` of an already-nullable value is the identity — which means the overload
  turned a *type error* ("this value is nullable, and `just` lifts present
  values") into a silent no-op. `just x` on a `maybe` now says so, and `nothing`
  has no `just` (there is no `just nothing`: SQL has one NULL, and the type says
  `maybe (maybe a)` is `maybe a`).

  Code that relied on it was lifting a value that was already nullable: `mean
  (just x)` over a `maybe` column — which is just `mean x` — and `coalesce
  (just .a) .b`, which is `coalesce .a .b`. Three tests and one engine test were
  written that way and now spell what they mean. The prelude's own uses are
  unaffected (`just true`, `just (a / b)`), and the language is one overlap
  smaller: `just` is no longer an overload set, so it no longer contributes a
  "hole" to the language server's overload numbering.
- **Complex templates are gone: 48 to 6.** A template's body is a string the
  type checker never sees, so anything whose meaning is a *composition* belongs in
  the language, where it is checked. The sweep measured every `sql` body against a
  small definition of complexity (contains `CASE`, contains `COALESCE`, repeats a
  placeholder, or nests calls) and then removed the ones that had an equation:

  * `greatest`/`least` are `ifThenElse (x >= y) x y` — the conditional that *is*
    the operation, and `GREATEST` does not exist on SQLite anyway;
  * `eqMaybe` is `(isNull x && isNull y) || isTrue (x == y)` — the three cases it
    decides, instead of one `COALESCE(…, FALSE)` hiding them;
  * `safeDiv`/`safeMod` are `ifThenElse (b == 0) nothing (just (a / b))`; the
    `CASE` template evaluated the divisor the same two times;
  * `tryBoolTrue`/`tryBoolFalse` are `case { inList [...] (lower s) => just true;
    true => nothing }`, so the spellings they accept are checked code.

  The 35 date templates carried their **type tag inside the string** —
  `CAGARA_ADD('DATE', 'DAY', $2, $1)`. The tag cannot be an argument (a
  `date`/`timestamp` choice is the operand's type, and a field is not an
  expression), but it does not have to be *unchecked* data either: it is now part
  of the intrinsic's name, `CAGARA_ADD_DATE_DAY($2, $1)`, parsed and validated in
  the name table. Every date template is therefore one call with no literal, the
  emitted SQL is byte-identical on all nine targets, and a misspelt kind — which
  used to mean `date`, because the old reader accepted any string except
  `TIMESTAMP` — is now an unknown intrinsic.

  What is left is six templates, and none is a composition: `ifThenElse` and
  `_??_` are the language's conditional and coalesce (two overloads each), `sign`
  is one function plus the cast that keeps it an `int`, and `_<>_` on `maybe
  string` is SQL's three-argument `COALESCE(a || b, a, b)`, which has no binary
  composition — its nearest equation is a nested `CASE` that evaluates both sides
  four times.
- **Seven more prelude templates became equations.** A sweep of all 206 `sql`
  definitions asked the same question the last change asked of `greatest`/`least`
  — can the body be an equation with the SQL *unchanged* — and found seven:
  `_<>_` on `string` is `_++_`; `just` on a `maybe` is `id`; `toString` on a
  `bool` is `ifThenElse x "true" "false"`; `addWeeks` is `addDays (n * 7)`;
  `addQuarters` is `addMonths (n * 3)`. Verified byte-identical across all nine
  targets (the interval's count carries the arithmetic, so `2 * 7` lands where
  `7` did), and `--types`, the corpus snapshots and `doc --prelude` are
  unchanged; only the prelude's byte offsets moved.

  The sweep also measured where the remaining bulk is, and it is not redundancy
  of this kind. Of 330 prelude definitions over 237 names, 199 are `sql`
  templates, 78 are expressions and 53 are `primitive` bindings; the 93
  *extra* definitions are overloads, and they exist because the type language
  cannot say one signature: 31 add a `maybe` (the nullable tax — `sum`,
  `min`/`max`, `countOf`, `just`, `ifThenElse`, `group`/`rollup`/`cube`,
  `filtered`/`distinctAgg`/`over`, `asc`/`desc`, …), 13 differ only in the
  `'DATE'`/`'TIMESTAMP'` literal of `CAGARA_ADD`/`CAGARA_TRUNC`/`CAGARA_PART`,
  and 31 are numeric or cast overloads (`_+_` on `int`/`float`/`decimal`,
  `abs`, `round`, `toInt`, `toString`, …). Removing those needs nullable type
  variables, a temporal kind, or a numeric tower — not a different body.

  A further group *is* expressible but emits different SQL, and stays a template
  deliberately: `!=` as `not (==)` gives `NOT (a = b)` for `a <> b`; `<=` as
  `not (>)` gives `NOT (a > b)`; `negate` as `0 - x`; `nullIf` as a conditional;
  `greatest`/`least` as `ifThenElse` (one extra pair of parentheses); `eqMaybe`
  as `isNull`/`==`/`||` (a different, longer predicate); `safeDiv`/`safeMod`
  (which would evaluate the divisor twice). The rule stays: an equation when the
  SQL does not change, a template when the target's own spelling is better.
- **The checker's primitive typing loses the copies nothing read.**
  `Prim::prim_type` carried a type for all 39 variants, but `check_def` asks it
  only for the ten stages that have a *contract* (`where`, `select`, `update`,
  `agg`, the joins, the set operations, `omit`, `prefix`, `suffix`, `mapValue`).
  The other 23 arms — `table`, `unnest`, `lift`, `asc`/`desc`, the frames, the
  window spec, `group`/`rollup`/`cube`, `in`, `distinct`, `order`, `limit`,
  `markExists`, `filtered`/`distinctAgg`/`over`, `rename`, `arrayAggBy`,
  `nullsFirst`, `limit`/`offset` — were a second spelling of the prelude's own
  signatures that no path read and no test could fail. Measured before deleting:
  mutating the `group` and `order` arms left all 306 checks green, while mutating
  the `where` arm failed many.

  They are gone, along with `Cons::Within` (the row constraint `order` used to
  push, which its signature `list (sortkey ?r) -> query ?r -> query ?r` already
  states). A contract stage is now one arm plus one entry in
  `has_stage_contract`; every other primitive's declaration is its type.

  The same review found `has_stage_contract` and `Prim::arity` were the only
  remaining hand-written tables — `arity` is still needed by normalization, which
  reads a primitive's argument count off its declaration rather than off a table.
- **`omit` of a query's last column was a compiler panic, and is now a
  diagnostic.** `t : query { a = int } … q = t & omit "a"` aborted in the stage
  check ("did not produce its output row from its input row"): the row reducer
  built `Row([], Empty)` for the emptied row while every other spelling of "no
  fields" is `Ty::Empty`, so the two were compared for equality. `SELECT  FROM
  t` is what the one-line fix emitted, and no target accepts a zero-column
  `SELECT` — so the answer is the same kind of refusal `select {}` already gets.

- **The join family stops lying about its own row, and three primitives become
  equations.** `join`, `crossJoin`, `_?_` and the outer-join operators declared
  `merge ?r ?s` while the compiler computed `joinOverlay ?r ?s` — the *opposite*
  collision rule. The declaration was also discarded for joins and set
  operations, so nothing ever compared the two: `a & join b true & where (.id ==
  "abc")` type-checked with `id : string` while the SQL emitted the left
  `t1.id` (`int`) and renamed the right one to `right_id`. Every join signature
  now says `joinOverlay`, the declarations are checked against the compiler's
  rule, and the type, the row the checker computes and the emitted `AS` are one
  rule again (`crates/cagara-hir/tests/corpus/snapshots/joins.snap`'s `inner_op`
  gains the `right_id` column it always had in SQL).

  Three things that were primitives are now ordinary prelude definitions:

  * `semiJoin`/`antiJoin` are `markExists` + `where` + `omit`. The `EXISTS`
    spelling is unchanged (byte-identical SQL; the anti join drops one
    redundant parenthesis because `EXISTS (…)` is a primary expression).
    `JoinKind::{Semi,Anti}`, `Cons::JoinOut`'s `left_only`, two `unreachable!()`
    arms in the lowerer and the semi/anti branch in `fullJoin`'s emulation are
    gone: the emulation now spells "right rows with no match" as `MarkExists`
    and a filter, which is what it meant.
  * `nullsLast` is `id`. NULLs sort last in both directions, so stating the
    default is the identity on a sort key — emitting identical SQL on all eight
    targets. `Prim::NullsLast` and `NullOrder::Last` are gone; `NullsFirst` is a
    `bool` on the key rather than an `Option<NullOrder>`.
  * `contains`, `startsWith`, `endsWith` and `isTrue` are the equations their
    templates already spelled (`strpos sub s > 0`, `left (length p) s == p`,
    `x ?? false`), byte-identical SQL on every target.
  `greatest`/`least`/`isNotNull` stay templates on purpose: the equation would
  emit `CASE WHEN (a >= b)` / `NOT (x IS NULL)` instead of the tighter
  `CASE WHEN a >= b` / `x IS NOT NULL`, and the prelude's rule is that a
  definition becomes an equation when its SQL does not change.

  Fixing the declarations exposed three checker bugs, all fixed:

  * the row algebra had no `joinOverlay` reduction at all, so an outer join
    over a closed pair of tables answered with open row variables;
  * `maybe` was not idempotent when *unifying* (`maybe (maybe string)` stayed
    doubled through a left join over an already-nullable column), although the
    two other spellings of the same rule — `ScalarType::maybe` and
    `ValueMap::apply` — already were;
  * a definition annotated with a join row former (`join = innerJoin`, and the
    prelude's own aliases) answered `?a` for every column read out of it, because
    the annotation is a closed term and a closed term cannot bind the join's two
    inputs. Such an alias is now checked like the stage it names.

  `docs/ROW-TYPES.md` gains `joinOverlay` as a row former and `CAGARA.md`'s
  stage table names it, so the reference no longer teaches `merge` for joins.

- **The standard prelude is split by topic; `prelude/std.cagara` is gone.**
  It had grown to 1638 lines and 88 KB, of which 833 were `---` documentation,
  so finding `roundTo` meant scrolling past every string function and the file
  no longer answered "what is in the library" at a glance. It is now
  `query.cagara`, `join.cagara`, `aggregate.cagara`, `scalar.cagara`,
  `text.cagara`, `math.cagara`, `cast.cagara`, `date.cagara` and
  `shorthand.cagara`, each opening with a plain `--` note saying what it holds
  and pointing at the neighbouring files, alongside `core.cagara` (unchanged).

  The split is only about where the text lives. The checker still sees one
  module: `cagara_syntax::PRELUDE_SRC` joins the files in a fixed order
  (`core`, `query`, `join`, `aggregate`, `scalar`, `text`, `math`, `cast`,
  `date`, `shorthand`) and every crate that needs the text reads that constant
  rather than `include_str!`-ing files itself, so the list is one edit rather
  than one per crate. Forward references already worked within the prelude, so
  the move needed no dependency reordering; every definition, doc block and
  standalone note was moved verbatim. `cagara doc --prelude` prints the same
  238 definitions with the same signatures and documentation, and the pipeline
  snapshot differs only in prelude byte offsets — verified by erasing the
  `Span` payloads from both sides and getting an identical file.

  `toBool` was the one name that had overloads in two topics (number→bool in
  `cast`, text→bool in `text`); the text forms moved to `cast.cagara` to keep
  one name in one file. `cagara-hir`'s `prelude_split` test now checks that the
  joined text is exactly the listed files in order, that the directory holds
  those files and nothing else, and that every prelude name is defined in
  exactly one of them.

## 0.5.1 — 2026-11-30

- **The Rustdoc job was failing.** Three doc comments on public items linked to private
  ones (`MAX_DEPTH`, `MAX_WORK`), and `RUSTDOCFLAGS="-D warnings"` turns that into an
  error. They name the constants in backticks instead. The workflow has had this step
  since it was written; it had not run against these files.

- **`roundTo` and `logBase` on a `float` are `numeric` on PostgreSQL and Redshift.**
  PostgreSQL has no `round(double precision, integer)` and no `log(numeric, double
  precision)`, so both were SQL the server rejects with `function … does not exist` —
  `showPercent` in the loan report, which is `roundTo 2 (x * 100)`, was among them.
  Both now go through a `CAGARA_*` intrinsic that casts where it must. Found by running
  every prelude math function against a real PostgreSQL 16.4; the existing engine case
  for `logBase` used two literals, which PostgreSQL reads as `numeric`, and so passed.
- **A `sql` template that spells `TRY_CAST` is refused on SQLite.** SQLite has no such
  function, so the template reached it intact and the server rejected the statement —
  one where the prelude's own `tryInt` was emulated correctly, because it does not go
  through the text. PostgreSQL was already refused; SQLite now is too, and the message
  names `tryInt`/`tryFloat`/`tryDate`.
- **`sqlglot-rust` 0.11.4, and the workaround it made unnecessary is gone.** A
  `TypedFunction` used to be lowered to the plain call it prints as before every
  dialect transform, because `transform_quotes` descended one twice and the cost
  doubled per level of nesting: a 52-level `replaceAll` chain — `normalize_name` —
  never finished. Upstream now visits a nested operand once per pass, so `expr` no
  longer rewrites the tree first. Generating SQL for that report went from not
  finishing in five minutes to 2.06 s, with byte-identical output.

- `coalesce fallback value` and `value ?? fallback` now both accept a nullable fallback
  and give a nullable result in that case. `coalesce 0` still works as a reusable default.
  Applying `just` to an already nullable value leaves it unchanged.
- Physical table columns require concrete SQL value types, including inside lists and `maybe`.
- `mapValue "list"` constructs singleton lists rather than just changing field types.
- Decimal `avg` is exact at the input scale on PostgreSQL and DuckDB.
  An unrepresentable mean raises an error; other targets refuse decimal `avg`.
- **A limit of the implementation is no longer reported as a defect.** Three kinds of
  failure were indistinguishable: a mistake in the program, a gap in what the
  compiler knows how to build, and the edge of what it can hold. The third now has
  its own vocabulary.
  - `Fault::Limit` and `DiagKind::Limit` (diagnostic code `limit`), so a limit reaches
    the editor as `limit` rather than as `syntax` or as `internal error in …`. The
    compiler-gap prefix stays reserved for actual gaps, which is the only thing that
    makes it worth reading.
  - Reaching the parser's nesting budget used to print `syntax error: expression is
    nested too deeply`, which sends a reader looking for a typo that is not there. It
    now says which budget was reached and what to do: *"this expression nests more
    than 128 levels deep, which is past the depth this compiler parses; split it into
    definitions to go deeper"*, and likewise for an over-long operator chain or
    application.
  - The normalization budgets, the unifier's depth bound and the overload-origin
    encoding are tagged the same way.
- **An integer literal widens to `decimal`**, as it already did to `float`. The
  widening arm was guarded on `args.is_empty()` and a decimal carries its precision
  and scale, so it could not reach it — which made the two numeric types disagree
  for no visible reason: `.a > 2` typed against a `float` column and was rejected one
  line later against a `decimal` one. An int is exactly representable as a decimal,
  so this is the same concession, and still one-directional: a float literal is not
  accepted where a decimal is expected.

## 0.5.0 — 2026-11-18

**This release renames things, so it is a minor bump rather than a patch.** Three
spellings changed, one comparison behaves differently, and the comment syntax is
different from the one every existing file uses. The migration is mechanical and
`cagara fmt --canonical` is not yet able to do all of it, so the steps are listed
here in full.

### Fixed in 0.5.0 after the first CI run

The 0.5.0 CI run found that the engine suite only worked on a machine that happened
to have every engine installed. Two jobs failed for the same underlying reason — a
test deciding for itself whether an engine was missing — in eight tests across two
different jobs:

- `a_catalog_declaration_is_a_table` and six others had no guard at all, so the
  `rust` job (which sets `CAGARA_NO_ENGINES=1`) panicked with "duckdb is not
  installed" instead of skipping.
- `a_lifted_value_keeps_its_nulls_on_the_engines` gated the whole test on "DuckDB or
  Postgres", then ran both unconditionally; the `engines` job wants DuckDB and not
  Postgres, so the Postgres half failed. A whole-test guard cannot express that.
- `every_construct_we_emit_is_one_the_engine_reads` looped over a matrix of engines
  and panicked on the first absent one, taking the other engine's coverage with it.

The decision now lives in `rows_or_skip` and `pg_rows_or_skip`, which distinguish
three outcomes rather than two: this run does not want the engine (skip), the engine
is wanted but absent (skip, unless `CAGARA_REQUIRE_ENGINES` makes that a lie), and
the engine ran and refused the SQL (always a failure). A new test scans the file and
fails if a `None` arm panics again, because the bug only appears in an environment
most local runs do not have — which is exactly why it reached a release.

Two smaller fixes from the same run: an engine that exits non-zero without writing
stderr used to produce a failure message of nothing but the SQL (this is what
"`postgres: `" with an empty explanation was), so the exit status is now part of the
message; and the emulated-dialect test gates on `sqlglot` but executes its results on
DuckDB, which it never checked for.

### One program, one answer

`docs/SQL-DIALECTS.md` states the prelude's purpose as "the language does not change
with `--dialect`". Seven functions broke that, all silent except one, and all found by
running the same program on SQLite, DuckDB and PostgreSQL and diffing the rows.

- **`formatTimestamp` returned NULL for every row on SQLite.** It emitted
  `STRFTIME(value, fmt)`; SQLite's order is `(fmt, value)`, and it answers NULL for an
  unparseable time rather than rejecting the statement. The *date* branch two lines
  below already had it right. A column of NULLs under a non-null `string` type.
- **`monthName`/`dayName`/`monthAbbrev`/`dayAbbrev` were NULL for every row on
  SQLite.** They are `formatDate "%B"`; SQLite's `strftime` has no name specifiers and
  answers NULL rather than failing. Now a compile error on SQLite, because a silent
  NULL column is worse than an error that names the dialect.
- **PostgreSQL carried a trailing space** on those names: `TO_CHAR(…, 'Month')`
  blank-pads to nine characters, so `formatDate "%B %d"` gave `February  29` there and
  nowhere else. The `FM` prefix is the unpadded form.
- **`cbrt 0.0` failed the query** on DuckDB and PostgreSQL with `cannot take logarithm
  of zero`, from an emulation whose type says non-null `float`. The answer is 0 by
  definition; the zero case is now written out.
- **`like` matched case-insensitively on SQLite**, because SQLite's `LIKE` does. It is
  now a `GLOB` with the pattern translated (`%`→`*`, `_`→`?`, literal `*`/`?`/`[`
  escaped), which is the case-sensitive matcher SQLite has.
- **`left`/`right` with a negative length** returned `''` on SQLite where the others
  drop that many from the end or the front.
- **`lpad`/`rpad` are refused on SQLite** instead of emitting `LPAD`, which the engine
  rejects at run time. It has neither `LPAD` nor `REPEAT`, and the fill needs a
  recursive query.

`roundTo` on an exact half is the one left: SQLite has no decimal type, so
`roundTo 1 0.35` is `0.3` there and `0.4` on the others, and the emitted SQL is
identical — nothing in the compiler can reconcile it. `CAGARA.md` now says so.

### `cagara fmt` formats `catalog`

A `catalog` declaration fell through the formatter's item dispatch to the verbatim
fallback, so the whole item was echoed byte for byte and `fmt --check` called a file of
them formatted. The test covering it asserted `fmt(x) == x` on already-canonical input,
which a formatter that does nothing satisfies trivially — it now feeds deliberately
misformatted input, and reverting the fix makes it fail.

### Migrating from 0.4.x

| Was | Now | How to find it |
|---|---|---|
| `month .d`, `day .d`, `year .d` | `monthOfYear .d`, `dayOfMonth .d`, `yearOfDate .d` | grep for the bare names; the compiler reports an unknown name |
| `t : query { a = int }` where `a`–`c` was a *type variable* | `t : query { a = int }` is a column; type variables are `?a` | the compiler reports an unknown type |
| `# comment` | `-- comment` (and `{- … -}` for a block) | the compiler reports "`#` is not a comment" at the first one |
| `/* … */` | `{- … -}` | not a comment any more, so it is a syntax error |
| `x == nothing` | unchanged source, different SQL: `x IS NULL` | behaviour only — the old form compiled and returned no rows |
| `& innerJoin q (.<id == .>id)` with a shared `id` | the right one is `right_id` | the output row gains a column |

Mechanically, for the comment spelling — all three forms at once, because doing
them one at a time turns `##` into `--#`:

```sh
grep -rl '^[[:space:]]*#' --include='*.cagara' . | xargs sed -i -E \
  -e 's/^([[:space:]]*)##/---/' \
  -e 's/^([[:space:]]*)#!/--!/' \
  -e 's/^([[:space:]]*)#($|[^#!])/\1--\2/'
```

Run it on a copy first. It is line-anchored, so a trailing `#` comment survives and
needs a second pass or a manual edit; `#` inside a string literal is untouched
because the line does not begin with it.

### Seven wrong answers, and the words to say what you meant

Each of these compiled and produced a wrong answer, or refused something the
language plainly has. The first group is the reason for the release.

**A join whose inputs share a column dropped the right one.** `users & innerJoin
orders (.<id == .>user_id)` kept `users.id` and discarded `orders.id` with a
warning. `.<x`/`.>x` name the inputs only inside the predicate, so the right column
was *unreachable* afterwards and `.id` silently meant the left one — following the
warning's own advice produced a query that read the wrong column and looked right.
It is `right_id` now, the prefix the warning suggested, so both routes give the same
query. A name already taken is prefixed again (`right_right_id`) rather than
numbered, because `id_2` says nothing about why.

**`x == nothing` was `x = NULL`, which is never true.** It is `x IS NULL` now, and
`x != nothing` is `IS NOT NULL`. The comparison is rewritten rather than emitted,
because SQL cannot compare against NULL and an aggregate over the result was quietly
empty.

**`filtered` and `distinctAgg` were dropped on `arrayAgg`.** The predicate reached
the intrinsic and the rebuilt call had no room for it, so `filtered p (arrayAgg .x)`
emitted a plain `ARRAY_AGG(x)` — the filter silently ignored. Both are re-attached
after the rebuild.

**A zero divisor raised on PostgreSQL and returned NULL everywhere else.** `/` is
typed `int` and cannot be undefined, so the disagreement was a target-dependent
error. Every target answers NULL now, and `safeDiv`/`safeMod` say so in the type:
`expr ?r (maybe int)`.

**`month`, `day` and `year` meant two things.** `month .d` was the field 1–12 and
`truncMonth .d` was the bucket, so `group (month .d)` put January 2024 and January
2025 in one row. The field readers are `monthOfYear`, `dayOfMonth` and `yearOfDate`;
`truncMonth` and its siblings are unchanged. A name that says *which* question it
answers cannot be misread.

**A join predicate could not see a nullable key.** `.<bid == just .>bid2` failed to
type, so joining on a column an outer join had made nullable had no spelling.
A join predicate is a *condition* now (`isTrue (.<a == just .>b)`), and `==` has
mixed-nullability overloads.

**A bare lowercase letter was a type variable.** `t : query { a = int }` worked by
luck and `a`/`b`/`c` were silently variables, so `{ id = a }` meant something
entirely different from `{ id = b }`. Type variables are written `?a`, and a name is
a name.

### Words that were missing

- `arrayAggBy [asc .ts] .id` — an ordered list aggregate (`ARRAY_AGG(id ORDER BY ts)`).
  `arrayAgg` has no order of its own, so "the last three ids" could not be said.
- `nullsFirst (asc .m)` / `nullsLast` — NULLs sort last in both directions by default;
  this moves them, expanding to `m IS NULL DESC, m ASC`.
- `between`, `ratio`, `percentOf`, `safeDiv`, `safeMod`.
- `lagBy`/`leadBy` — a lag with an offset. Separate names because a name's definitions
  must take the same number of parameters, so `lag spec` and `lag spec 2` cannot be
  overloads.
- `monthName`/`monthAbbrev`/`dayName`/`dayAbbrev`, plus `%b`/`%B`/`%a`/`%A`/`%j` in the
  format vocabulary, translated per target.
- `weeksBetween`/`quartersBetween`/`monthsBetween`/`yearsBetween` and the timestamp
  `secondsBetween`/`minutesBetween`/`hoursBetween`.
- `weekOfYear`, `toBool` from a string, `tryBool`, `whereTrue`.
- `abs`/`negate` on `decimal`; `sign` returns `int` on a float.
- `crossJoin`, `markExists`, `listAt`, `range`, `chr`, `ascii`, the `log` family and
  `countOfMaybe`/`countDistinctMaybe` were defined all along and absent from the
  manual; §7 is now checked against `cagara doc --prelude` by a test.

### The language

- **The comments are the Haskell pair.** A line comment is `--` and a block
  comment is `{- … -}`, which nests and may span lines. The two forms are one
  family, so there is one thing to remember instead of two unrelated spellings.
  Documentation moves with them: `---` above a definition documents it and `--!`
  above the first item documents the file.

  `#` is no longer a comment, and a file that still uses one is told so — "`#` is
  not a comment: a comment starts with `--`" — rather than "unexpected tokens".
  `{` opens a record, and what may follow one is a field name, `.name`, `}` or a
  type, never `-`, so `{-` is unambiguous; the formatter's fuzzer found the one
  case that is not (`{->`, an unterminated comment) and the formatter now refuses
  a file it cannot read rather than guessing.
- **Unicode identifiers.** A column may be named `总金额`; each dialect's own quoting
  is used (`"…"`, `` `…` ``, `[…]`).
- **Type ascription** `(e : ty)` — the only way to annotate below a definition or a
  lambda parameter. It is a check, not a cast, and it erases.
- **`rename "to" "from"`** moves one column and keeps the others. `select` renames
  but drops everything else, and `update` renames but *keeps* the old name too; the
  two-stage spelling (`update { to = .from } & omit "from"`) also appends a column
  when the source is misspelled, where `rename` reports it.
- **`limit` and `offset` take a constant expression**: `limit (2 + 3)` is `LIMIT 5`.
  An expression that reads a column is still refused, because it cannot be a count.
- **`--types` no longer passes a file the erasure pass rejects**, and `--only` accepts
  a definition that is not a query (answering with its type).
- `where (.id = 1)` said `expected ')'`; it now says that a comparison is `==`.
- **`limit n & offset m` warns.** It takes `n` rows and then skips `m` of them, so
  it is `LIMIT 0` whenever `m >= n` — a query that runs and answers with nothing.
  The two orders are both legal and mean different things, so this is advice, not
  an error; `offset m & limit n` is the spelling a page wants. The 0.3.2 review
  asked for this diagnostic and it never landed.

### Dialect-independent compilation

- **An unsupported construct is refused wherever it appears, not only at the top.**
  The capability checks inspected a `Select`'s or an `Agg`'s own expressions and
  treated the node as a leaf, so an unsupported construct behind a later stage was
  never seen: `f & agg { k = rollup .k, n = count } & agg { total = count }` compiled
  with `--dialect sqlite` and then failed at the server with `no such function:
  ROLLUP`. The same bypass let a `groups` frame through behind `& select { s = .s }`
  for MySQL. One exhaustive relation walk now backs every check
  (`crates/cagara-sql/src/visit.rs`), so a node that carries an expression cannot be
  skipped without a compile error.

- **A per-dialect capability table replaces the family tests.** `Cap` × `Dialect` →
  `Native` / `Emulated` / `Unverified` / `Unsupported`, matched exhaustively so a new
  `sqlglot-rust` dialect is a compile error rather than a target that inherits
  whichever family claimed it. This is what fixes the second reported bug: `GROUPS`
  was accepted for T-SQL because the check was `fam(d) != Fam::Mysql`, and SQL Server's
  frame syntax is `{ ROWS | RANGE }`. `Unverified` is a distinct answer from `Native`
  — it means the spelling is intended and no run has shown the target accepts it.

- **No function depends on `--dialect`.** Six of them used to be a compile error on some
  targets — so a program's meaning depended on a flag, which is the one thing the prelude
  exists to prevent. Each has a spelling, and each is checked by running the same program
  on SQLite, DuckDB and PostgreSQL and diffing the rows:
  - `lpad`/`rpad` on SQLite, which has neither `LPAD` nor `REPEAT`. `HEX(ZEROBLOB(n))` is
    the character `0` repeated `2n` times, so replacing each `0` with the fill gives the
    padding and `SUBSTR` takes the missing part. DuckDB *raises* on an empty fill where
    the others return the string unpadded, so that is guarded too.
  - `reverse` on SQLite, as a scalar subquery carrying its own `WITH RECURSIVE`: the
    characters are walked from the end into an accumulator. The loop condition is
    `i >= 1` — with `i > 1` the first character is dropped, which the first version did.
  - `random` on SQLite, whose `random()` is a signed 64-bit integer rather than a double
    in `[0, 1)`. `RANDOM() & 2147483647` is non-negative, and dividing by that mask's
    range is exactly `[0, 1)`.
  - `monthName`/`dayName`/`monthAbbrev`/`dayAbbrev`, and any `formatDate` with a name, on
    SQLite — whose `strftime` has no name specifiers and answers NULL rather than
    failing, which was a column of NULLs under a non-null `string` type. The format is a
    compile-time literal, so it is decomposed: one single-specifier call per numeric
    field, a `CASE` per name.
  - `parseDate` on SQLite and T-SQL, which have no format parser. The same technique in
    reverse — the ISO string is rebuilt from fixed-width slices, `%Y%m%d` becoming three
    `SUBSTR`s joined with `-`.
  - `tryInt`/`tryFloat`/`tryDate` on SQLite and PostgreSQL. SQLite's `CAST('abc' AS INT)`
    is `0`, a silent wrong answer, and PostgreSQL raises. The guard is a validation
    before the cast, so the cast never sees a value that would fail. Two details
    measurement forced: the cast applies to a *substituted* value,
    `CAST(if(ok, x, '0'))`, because PostgreSQL constant-folds
    `CASE WHEN 'abc' ~ … THEN 'abc'::BIGINT END` and raises during planning; and DuckDB
    is guarded as well despite having `TRY_CAST`, because `TRY_CAST('1.5' AS BIGINT)` is
    `2` there and `' 42 '` parses.
  - `listAt` on PostgreSQL, which has the subscript and a real array type — the only
    obstacle was that `ARRAY_AGG(id)[2]` is a syntax error and the aggregate needs
    parentheses around it.

  Two refusals remain, both type-level rather than spelling-level, and both documented:
  `decimal` on SQLite (no exact numeric type — a binary float wearing the name is the
  failure the type exists to prevent) and `list` on targets with no array type (JSON text
  wearing the name would change the type without saying so).

- **`fullJoin` and `rollup`/`cube` are emulated instead of refused.** The language no
  longer changes with `--dialect`:
  - `fullJoin` on the MySQL family becomes `(l LEFT JOIN r ON p) UNION ALL` the right
    rows with no match. The second branch is an anti-join on the same predicate with
    the sides exchanged — not `RIGHT JOIN … WHERE <some left column> IS NULL`, which
    double-counts a matched row whenever that column is NULL (measured on SQLite).
  - `rollup`/`cube` on SQLite and the MySQL family become one `agg` per grouping set,
    `UNION ALL`ed, with the excluded keys NULL. `ROLLUP(a, b)` is
    `{(a, b), (a), ()}`, and two shapes in one clause are their cross product.
  Both are `Rel -> Rel` rewrites in `crates/cagara-sql/src/emulate.rs`, so the lowerer
  and the dialect passes see ordinary nodes.

- **CI runs SQLite and DuckDB on every push**, from pinned versions of both shells.
  `CAGARA_ENGINES` is an allow-list, so the job requires the two engines it installs
  without failing on the three it does not; `CAGARA_REQUIRE_ENGINES` still fails the
  run when an allowed engine is missing. The full five-engine matrix stays local.

- **Tests run under `cargo nextest`**, here and in CI. `cargo test` runs the
  workspace's 19 test binaries one after another, so a single 30-second binary held
  the run while the other fifteen cores idled: 103 s, against 47 s for the same 815
  tests. One runner also means a green local run and a green CI run mean the same
  thing. nextest does not compile doctests — this workspace has none — so CI runs
  `cargo test --workspace --doc` as a guard. The slowest tests were split by their
  natural index (seed range, source file, chain length), which is where most of the
  speed came from; a single test is a single thread under any runner.

- **Diagnostics carry a kind, and the language server knows the document's dialect.**
  LSP diagnostic codes were inferred from message substrings, so rewording a message
  changed machine-readable behaviour; they now come from a `DiagKind` on the
  diagnostic. Editor diagnostics also lower against the configured dialect instead of
  always ANSI, so the squiggles and `cagara --dialect` agree.

## 0.4.2 — 2026-11-16

### Since the 2026-11-14 cut

- CI runs the workspace without any database engine. `CAGARA_NO_ENGINES` makes the
  differential suite skip explicitly instead of depending on the runner lacking
  `sqlite3` — the runner has one, older than the 3.46 that `floor` needs, which failed
  the run rather than skipping it.

- `decimal p s` is a type: `total = decimal 10 2` declares exact fixed point, `1 ≤ s ≤ p ≤ 38`, and the
  parameters are checked where they are written. `toDecimal 10 2 x` and `tryDecimal 10 2 x` return
  `decimal 10 2` / `maybe (decimal 10 2)` (the parameters come from the literals), `toString`,
  `toInt`, `round` and `roundTo` keep or leave the type as they should, and `toFloat` is the one lossy
  door out.
- One type everywhere for decimals. `+`/`-` take two operands of the same `(p,s)` and return it —
  no implicit conversion, and a mismatch names both parameters and `toDecimal` as the way to bring
  them together. Comparisons and multiplication follow the same rule — a product is exact, at a
  scale that is the sum of the operands', so `toDecimal p s` brings it back. Division is refused
  because the engines disagree: PostgreSQL keeps a decimal quotient exact, DuckDB promotes it to
  `DOUBLE`.
  `sum`/`avg` of a `decimal p s` are `maybe (decimal 38 s)` and `min`/`max` keep the operand's type.
  A decimal cast on SQLite is a compile error (its `NUMERIC` affinity stores REAL or INTEGER, so the
  precision would be lost silently). `money_is_exact_on_the_engines` runs the sum of three 19.99s and
  `0.1 + 0.2` on DuckDB and PostgreSQL.

- A `leftJoin` / `rightJoin` / `fullJoin` side no longer needs a derived table to compute a
  column that would be NULL anyway: `amount * 2` inlines, because the unmatched row sees NULL
  either way. A literal, or a function call (which might be `coalesce`), still computes before
  the join.

- A projection no longer forces a derived table when a `limit` or an `offset` sits below it: a
  `LIMIT` picks rows by an `ORDER BY` over the input columns, which SQL allows a projection to
  drop. A `distinct` still needs the barrier, because dropping a column there changes how many
  rows are deduped. A projection that reuses a sort key's name for another column keeps it too.

- A name borrowed from another language says what this one calls the idea: `null` points at `nothing`,
  `and` at `&&`, `COUNT` at `count`. `true and false` used to report `cannot apply a value of type bool`
  — about the `true` the reader got right — and never mention the name that is not a name.

- A swapped pair counts as one edit, so `cuont` suggests `count`. It suggested nothing before: plain
  edit distance counts a transposition as two, and the bound for a five-letter name is one.

- An overload failure names the field it is in: `select { x = .name + 1 }` says `field `x`` like
  `select { x = upper .id }` does. It named only the operator before.

- Dependencies updated: `sqlglot-rust` 0.10.30 → **0.11.2**, `logos` 0.15.1 → **0.16.1**,
  `serde_json` 1.0.151 → **1.0.154**. `rowan` stays at 0.17.0 (0.18 is still an alpha), and
  `salsa`, `lsp-server`, `lsp-types`, `url`, `crossbeam-channel`, `line-index` and `tempfile` were
  already current.

- `listAt i xs` — the element at 1-based position `i`, NULL when the list is shorter. DuckDB only:
  PostgreSQL has the subscript it would be written as, but `sqlglot-rust` 0.10.30's AST has no
  subscript node, so it cannot be emitted.

- `position`, `ascii`, `chr`, `repeat` and `reverse` in the prelude. Each needed a per-target
  spelling found by measurement: `repeat` is `replace(hex(zeroblob(n)), '00', s)` on SQLite and
  `array_join(repeat(s, n), '')` on Trino, and `ascii` is `unicode`/`codepoint` with a `varchar(1)`
  cast on Trino. `reverse` is **refused** on SQLite with a message naming what it lacks, rather than
  emitted as a call the engine rejects.

- The language server answers `textDocument/signatureHelp`: which argument of the call the cursor is
  in, for the innermost call. `hover` says what a name is; this says what the next argument should be.

- The language server answers `workspace/symbol`: a definition in any open file, not only the one
  the request came from. `documentSymbol` still answers for one document, which is what an outline
  needs. The prelude is excluded — its definitions live in a file the user does not have.

- `random` — a float in `[0, 1)`. Refused on SQLite, whose `random()` is a signed 64-bit integer:
  dividing by 2^63 gave a negative value in 490 of 1000 measured draws, so there is no portable
  spelling.

- `exp`, `ln`, `log10`, `log2`, `logBase`, `cbrt`, `degrees` and `radians`. There is deliberately no
  `log`: DuckDB and SQLite read `log(x)` as base 10, MariaDB as the natural logarithm, and Trino
  refuses the one-argument form — a name that means three things is not a name.

- `monthsBetween`, `yearsBetween`, `hoursBetween`, `minutesBetween` and `secondsBetween`, plus the
  `second` field they need. The calendar ones are the **elapsed** count, not the number of boundaries
  crossed: `2024-01-31` to `2024-02-01` is `0` months, where every engine's `DATEDIFF('MONTH', …)`
  says `1`.

- `cagara fmt` accepts a directory and formats the sources under it, as `cagara check` reads one.
  It used to fail with `Is a directory (os error 21)` on the same path `check` walked.

- `agg { x = sum -1 }` explains itself too: `-` binds tighter than the argument list, so it reads
  as `sum - 1`. The fix is `sum (-1)`.

- `docs/PERFORMANCE.md` no longer wraps the benchmark command in `nix develop -c`. Plain
  `cargo test` runs it — measured at 2,000, 10,000, 100,000 and 1,000,000 definitions.

- `over { … } (rowNumber)` says the function is already a window. It reported
  `expected agg (…), found winspec a -> win (expr a int)` — true, but silent about `rowNumber`
  taking the spec itself. The message now names the right spelling for all five window functions
  of that shape, and leaves `over { … } (sum .n)` alone.

- `join` and `crossJoin`. The join family had `innerJoin`/`leftJoin`/`rightJoin`/`fullJoin`/
  `semiJoin`/`antiJoin` but no name for SQL's `JOIN`, and no cartesian product at all. `join` is
  `innerJoin` under the name SQL uses; `crossJoin` is `innerJoin s true`, which every engine reads
  as the same product (measured on five, and SQLite gives both forms the same query plan).

- A stage given no argument says so. `q = u & where` reported
  `type mismatch: expected query {…}, found expr a b` — a shape the reader never wrote. It now names
  what the stage needs (`& where (.id > 1)`, `& limit 5`, `& order [asc .x]`, …), for all six of
  `where`, `select`, `agg`, `order`, `limit` and `offset`.

- `& limit -1` explains itself: `-` binds tighter than `&`, so it reads as `limit - 1`, and the
  diagnostic used to be `type mismatch: expected expr a b, found expr a int -> query a -> query a`.
  It now says what it parsed and that the fix is `limit (-1)`.

- The language server publishes the refusals `cagara-sql` produces, so the editor shows what the
  compiler will reject. A `distinct` after an `order` on an expression the projection dropped used to
  look clean in the editor and fail in the build. The check runs on ANSI, which refuses nothing about
  a target, so a target-specific refusal (`fullJoin` on MySQL) stays out of the editor.

- The language server answers `textDocument/rename` and `textDocument/prepareRename`: a definition's
  name is rewritten with every use of it, in every file that imports it, and a lambda parameter's
  name within its scope. It refuses the prelude's names, a name already in use, a parameter whose new
  name would capture a use, and anything that is not a name — each with a sentence saying which.

- The language server answers `textDocument/foldingRange` (multi-line definitions, `##` doc blocks,
  `catalog` blocks) and `textDocument/semanticTokens/full` (whether a name is a function, a variable,
  a parameter or an import alias — the part a grammar cannot know).

- A lowering refusal names the stage it is about instead of `0:0`. `cagara check` and `cagara --only`
  print the line and column, and a dialect refusal underlines the construct that is refused
  (`fullJoin`, a `rollup` key, a `groups` frame).

- `union`, `unionAll`, `intersect` and `except` align their two sides **by name**, so `{ id, name }`
  and `{ name, id }` are the same row written differently. The answer keeps the order of the operand
  written first (`a & union b` answers in `a`'s order). Before, the same order was required and the
  *type* reported the other operand's order while the SQL used this one.

- `cagara check` reports what the SQL lowering refuses, not only what the checker does. A `distinct`
  after an `order` on an expression the projection dropped type-checked and could not be lowered, so
  `check` passed a file that `cagara --only` rejected.

- `catalog "schema" { name = { … } }` declares a schema's tables once. It lowers to one ordinary
  table definition per entry, so nothing downstream needed a case for it.

- `range` and `groups` window frames, beside `rows`. The three differ in what an offset counts —
  rows, distances in the order key, or peer groups — and `Frame` now carries the unit, so a lowerer
  cannot quietly write `ROWS` for all three. MySQL refuses `groups` (it is a syntax error there) and
  every dialect whose `NULLS LAST` is emulated refuses `range` (it needs one sort key; the emulation
  adds a second).

- `--param name=value` overrides a parameter the file declares, keeping the file's type. Before, a
  file could either declare its parameters with defaults or be overridden by a flag, never both:
  the flag's definition collided with the file's.

- `cagara check` reports the compiler's diagnostics, not only the checker's. A set operation whose
  sides had the same columns in different orders type-checked and could not be lowered, so `check`
  passed a file that `cagara --only` refused to compile.

- `cagara doc --json` groups an overload set into one object with a `signatures` array, as the
  markdown always has. It emitted one object per definition, so `sum` arrived as six entries — five
  with `"doc": null` — and a consumer could not tell they were one name.

- `cagara check` walks each file once when a symlink reaches it by several paths. `ln -s . self`
  inside a directory made one six-byte file be checked 41 times (1.6 s instead of 0.04 s).

- A non-ASCII name says which rule it broke. `名字 = .id` was `expected an expression` (the character
  is there) or, inside a record, `expected `}``; both now say identifiers are ASCII.

- `cagara check .` reports an error in an imported file once, not once per workspace that reaches it.

- A second `markExists` in one pipeline now replaces the first's `exists` column, as the row type
  always said it did. It was appended instead, so `& markExists u p & markExists u q & select
  { a = .exists }` answered `p`'s question and dropped `q`'s — silently, with correct types and
  wrong rows.

- `markExists q on` appends an `exists` boolean column: `EXISTS` as a value, so an existence test
  can be a projection field or sit inside `||`. `semiJoin`/`antiJoin` remain the form to use when
  the answer is which rows survive.

- `rollup` and `cube` add subtotal rows (`GROUP BY ROLLUP(…)` / `CUBE(…)`). The rolled-up key is
  `maybe`, because the subtotal rows leave it out. SQLite and the MySQL family refuse them: MySQL's
  `WITH ROLLUP` rolls up the whole key list and cannot be combined with `ORDER BY`, which is not the
  same operation.

- Two existence checks in a row no longer produce a dangling alias. `q & semiJoin a p & semiJoin b q`
  emitted `SELECT t1.id FROM users AS t3`, which every engine rejects.

- BigQuery set operations carry an explicit `DISTINCT` (`UNION DISTINCT`, `INTERSECT DISTINCT`,
  `EXCEPT DISTINCT`). A bare `UNION` is a syntax error there, not a default.

- A string literal holding a quote is escaped with a backslash on BigQuery (`'it\'s'`). It has no
  `''` escape: it parses the doubled quote as two adjacent literals and errors.

- The differential suite runs on Trino and MariaDB too, so five of the ten dialects are checked by
  executing the SQL rather than reading it. Both found problems that no text check could see (see
  the two entries below and the `OFFSET`/`LIMIT` one).

- A `date` literal passed to `daysBetween`, `addDays`, `truncMonth` and their siblings is cast
  where the target needs it (`DATE '2024-03-01'`). Trino, BigQuery and Spark reject the bare
  string — `Unexpected parameters (varchar(3), date, varchar(10)) for function date_diff` —
  where PostgreSQL, DuckDB, SQLite and MySQL coerce it.

- Trino paging is `OFFSET n FETCH FIRST m ROWS ONLY`. Its grammar puts `OFFSET` before
  `LIMIT`, so the `LIMIT … OFFSET …` every other target reads is a parse error there.

- A filter over a window is `QUALIFY` on DuckDB, Snowflake, BigQuery and Teradata, instead of
  wrapping the window in a derived table. Two cases keep the wrap and both are correct: a
  `limit`/`offset` below the filter (SQL runs `QUALIFY` before `LIMIT`, which would filter the
  whole relation) and a `distinct`.

- `countOf` and `countDistinct` take a nullable column. They were the two NULL-skipping
  aggregates without a `maybe` overload, which is backwards: `COUNT(x)` skips NULLs by
  definition, and counting the non-null values of a nullable column is what it is for.

- A sort key keeps pointing at a column that exists. `order [asc .age] & limit 2 & select { age = .id }`
  emitted `ORDER BY age`, which SQL binds to the *output* `age` — so it reordered the rows the limit
  had just chosen — and `prefix "x_" & order [asc .x_id] & select { a = .x_id }` emitted
  `ORDER BY x_id` against a `FROM` with no such column, which DuckDB refuses.

- A `semiJoin` / `antiJoin` no longer wraps a plain table in a derived table on either side.
  It is an existence test and neither side is null-extended, so the subquery only appears where
  a stage needs one (paging, dedupe, grouping).

- A sort key is written as the output column it names. `select { user_id = .id } & order [asc .user_id]`
  emitted `ORDER BY id` — the resolved expression — which is only right by luck; with a
  projection that renames a column to another column's name (`select { id = .a, a = .id }`) it
  ordered by the wrong one.

- An identity projection (`select { id = .id, a = .a }`) is dropped instead of forcing a derived
  table when a `limit` or a `distinct` sits between it and its input.

- A `limit` followed by an `offset` now means what it says. `limit 5 & offset 2` keeps rows
  3..=5, and it used to fold into `LIMIT 5 OFFSET 2`, which keeps five rows starting at the
  third; a new `Rel -> Rel` pass (`crates/cagara-sql/src/rewrite.rs`) folds the pair into
  `LIMIT 3 OFFSET 2` instead, and it also drops a derived table for two limits, two offsets
  and a doubled `distinct`.

- The formatter lays out `decimal 10 2` and `primitive "…"` bodies. Both used to make it
  print the whole definition exactly as written — the fallback it has for a half-typed
  buffer — so `x = decimal 10 2 , y = int` kept its space before the comma and every
  primitive definition was never reformatted at all.

- An overload that fails because an argument is a `maybe` now says how to take it out
  (``x ?? default`` / `just x`), the same advice the type-mismatch path gives — `.n + .n` on a
  `maybe int` used to stop at "no overload of `+` matches".

- A `maybe` used where a present value is wanted now comes with its fix on the diagnostic itself, so
  any client can offer it: `(.s ?? "")` with a per-type default when the value is missing, `just (…)`
  when the position takes a `maybe`. It wraps the column, not the field around it, so `upper .s`
  becomes `upper (.s ?? "")`, and the hint on the mismatch names `??` rather than `coalesce`. The
  checker keeps the span of every field value and every column access for this, the way it keeps a
  join's parts, and `cagara check` prints the fix (`fix: Use `?? ""` — .s → (.s ?? "")`) and carries
  it in `--json` as `"fixes": [{"title":…, "edit":…}]`, so a hook or a script can act on it too.

- `Compilation::is_ok` is gone. It asked for an empty diagnostics list, but that list carries
  warnings on purpose — the editor and `cagara check` read it — so a valid overlapping-column join,
  which compiles and warns that the right side's `id` cannot be read afterwards, answered `false`
  while its query was there. Nothing outside the crate's own tests called it, and the rule it tried
  to state is already `cagara check`'s (`Found::fails`), so the predicate is removed rather than
  corrected: a caller that wants a verdict asks whether any diagnostic is `Severity::Error`.

- The editor reads `cagara.dialect`, `cagara.extraArgs`, `cagara.copyOnSave` and
  `cagara.showSqlOnSave` for the document being compiled. They are `resource`-scoped so
  a multi-root workspace can compile each folder for its own database, but two call
  sites — the copy-on-save handler and the compile itself — asked for them with no
  document and got the window's value, so a folder's settings were silently ignored.
  `cagara.path` stays window-scoped: the server is launched once, before any document
  exists.

- The language server asks for save notifications. It advertised
  `textDocumentSync` as the bare `TextDocumentSyncKind::INCREMENTAL`, which serialises as
  the number `2`; a number has no room to mention saving, and the protocol reads a missing
  `textDocumentSyncOptions.save` as "this server does not want save notifications". No
  conforming client ever sent one — VS Code registers its save handler only when that field
  is set — so the server's `didSave` handler could not run. It now advertises the options
  form with `save: { includeText: true }`, and a save carrying different text
  resynchronises the workspace rather than only the server's copy of the document, which is
  what the handler used to do: the analysis reads the workspace, so the two copies
  disagreeing was invisible only because nothing could reach the code.

- The language server applies every edit in a burst. It advertises incremental sync, so
  each `didChange` carries a range written against the text the change before it
  produced — but the batch collector kept only the *last* change of a document and
  dropped the rest. A burst that renamed a definition and then edited another line lost
  the rename, because its text existed only in a change that was discarded. Every change
  is now applied in order, and what is coalesced is the analysis: a burst still costs one
  check, of the text the user is actually looking at. Measured over stdio: two edits that
  should leave `bravo` and `zeta` left `alpha` and `zeta`.

- The language server answers without blocking its message loop. The routing thread
  waited for each analysis result before reading the next message, so one slow request
  held up every keystroke queued behind it — and `$/cancelRequest`, which is worth
  reading only immediately, could not be honoured at all. Replies are now sent by the
  analysis thread, requests are tracked by id, and a cancelled request is answered
  `RequestCancelled` instead of with a result the client no longer wants.

### The 2026-11-14 cut

Three threads. **Dates get one interface**: `parseDate`/`parseTimestamp` and
their `format*` inverses take a format written once (`%Y %m %d %H %M %S`) and
the backend spells both the function and the format for the target — PostgreSQL
`TO_DATE`/`TO_CHAR` with `YYYYMMDD`, DuckDB `STRPTIME`/`STRFTIME`, Trino and
MySQL `DATE_PARSE`/`DATE_FORMAT` with `%i` for minutes, Spark `yyyyMMdd`,
BigQuery `PARSE_DATE`/`FORMAT_DATE` — and refuses a target that cannot mean it
instead of emitting SQL a server rejects (SQLite and T-SQL have no format
parser; PostgreSQL has no `TRY_CAST`; BigQuery's `PARSE_DATE` reads date
elements only). **`maybe` gets one way in**: `lift f x` applies a function to
the value inside a `maybe`, so no function needs a nullable overload.
**Diagnostics get specific**: an unknown name or a misspelled column says which
name it probably meant, `unnest` refuses a row that already has a `value`, and a
format conversion in a `sql` template is spelled by the target.

## 0.4.1 — 2026-11-13

This release changes the language in four places and adds one type. A join whose
inputs share a column name warns instead of failing; a sort key must say `asc` or
`desc`; `<>` is the combining operator with `maybe` and `list` instances rather
than a second spelling of `++`; and an expression that reads no row is a value,
so `year currentDate` is an `int` and the eighteen hand-written value twins are
gone. `list` becomes a column type, with `arrayAgg`, list literals and `<>` on
lists, spelled by whichever dialect can hold one.

- A join whose inputs share a column name is a **warning**, not an error. The
  merged row keeps the left value — which is what its `merge r s` type says — so
  the query compiles and runs; the warning says the right column cannot be read
  afterwards, and how to rename it on the operand if it is wanted. Erroring
  forced a `select` on every join between two tables that both have an `id`,
  which is most of them, to avoid a name collision whose behaviour was already
  well defined.

  This is the first diagnostic that does not fail the build, so severity is now
  part of the diagnostic itself: `cagara` and `cagara check` print `warning:`,
  `check --json` reports `"severity":"warning"` and exits 0, and the language
  server publishes it as `DiagnosticSeverity::WARNING`. `cagara check` exits 1
  only for errors, so a hook that gates on it is unchanged — except that it no
  longer stops on advice.

- `<>` is the combining operator rather than a second spelling of `++`. Haskell's
  `<>` is associative combination on *one* type, and its instances here are the
  two SQL can express: `string` (concatenation, `a || b`) and `maybe string`
  (`COALESCE(a || b, a, b)`), where `nothing` is the identity and a missing side
  no longer swallows the other. `++` stays string concatenation, NULL-propagating,
  and keeps `concat` as its name.

- A sort key is checked where it is built, not where it is consumed. `asc` and
  `desc` are the only producers of a `sortkey`, and their argument is the
  expression being sorted by — so an aggregate or a window is refused there, by
  the checker, with the same sentence the compiler used to produce later. Before
  this, `order [asc (sum .id)]` passed the checker and failed at compile, while
  `order [sum .id]` was refused by both: one program, two verdicts.

- A sort key must say its direction. `order [.a]` used to mean ascending, which
  made a missing `asc` indistinguishable from a forgotten one and gave one
  meaning two spellings; it is now an error, and `asc`/`desc` are the only way
  to write a key. A window `partition` is unaffected — it has no direction to
  give, and its keys are written bare (a direction marker there is still
  accepted and ignored). `asc (desc .x)` remains an error.

  This needed the list rule to stop deciding: a list of column expressions used
  to become a list of *sort keys*, so a bare key meant ascending in every
  position, including a partition. A list now keeps the form of its first
  element, and the position that wants keys is the one that reports the missing
  direction.

- A filtered aggregate is the standard `FILTER (WHERE …)` clause — `SUM(amount) FILTER (WHERE
  status = 'paid')`, `COUNT(*) FILTER (WHERE …)` — instead of the `CASE` rewrite, on every target
  that has the clause (the ANSI family, SQLite, DuckDB, PostgreSQL, Trino, Snowflake). A target
  without it (the MySQL family, T-SQL, BigQuery, Spark) still gets `SUM(CASE WHEN p THEN x END)`,
  chosen in the dialect pass from the aggregate's own expression, so the two spellings come from one
  IR node and cannot drift. `filtered` and `distinctAgg` compose again: `distinctAgg (filtered p
  (sum .x))` is `SUM(DISTINCT x) FILTER (WHERE p)`. A `filtered` aggregate used as a window keeps
  the `CASE` spelling, because the window template has no place for the clause.

- The Rust toolchain is pinned (`rust-toolchain.toml`) and the workflows install that exact
  version. CI failed on 1.100.0 while a local `cargo clippy` on 1.99.1 passed: the new stable extended
  `needless_range_loop` to a test's index loop. A `stable` channel means a new lint can arrive between
  a commit and its push, so the pin is a commit here instead — with a test that the workflows install
  the version the file names.

- A filter after `agg` is the aggregate's `HAVING`, not an outer `WHERE` over a derived table:
  `agg { u = group .user_id, n = count } & where (.n > 5)` is one statement with
  `GROUP BY user_id HAVING COUNT(*) > 5`. The predicate's columns are written as the expressions
  they stand for, which is what `HAVING` may read, and consecutive filters conjoin there. It stays
  an outer `WHERE` when something that runs after grouping sits in between — a window, `distinct`,
  or `limit`/`offset`.

- The language server answers `textDocument/codeAction` and `textDocument/inlayHint`. A diagnostic
  can now carry **suggestions** — a span plus a rewrite the checker decided (`Suggestion` /
  `SuggestionEdit` on `Diag`), which the server turns into the edits the client applies. The join's
  shared-column warning is the first user: it offers the rename it describes, wrapping the right
  operand in a `select` and rewriting the predicate's `.>id` references to match. The rules that are
  read off the message still work (a bare sort key becomes `asc (…)` / `desc (…)`; a name a "did you
  mean" resolved is renamed), and `inlayHint` shows the inferred type of a definition that writes no
  annotation. A `maybe` used where a value is needed still gets no `coalesce` fix: that refusal comes
  out of constraint resolution, where the failing argument's span is no longer in hand.

- Every differential case runs twice per engine: once with the default lowering and once with
  `--optimize`. The optimizer rewrites the statement *after* lowering, so a case where it changes an
  answer is exactly what the suite exists to catch.

- `unnest xs` turns a list back into rows: every input row once per element, the element under
  `value`, the other columns repeating — a `CROSS JOIN LATERAL` in SQL. It is a lateral
  *subquery* (`(SELECT unnest AS value FROM UNNEST(x))`) rather than a lateral table function: the
  two engines disagree about what a bare `UNNEST(x) AS t` names its column (PostgreSQL calls it
  `t`, DuckDB `unnest`), and a projection names it once. Verified on both.

- `listLength xs` and `listContains xs x` read a list: how many elements it has, and whether it
  holds one. `listContains` takes a list *value* (a column, an `arrayAgg` result), where `in` takes a
  literal. PostgreSQL spells them `cardinality` and `x = ANY(xs)`, DuckDB `len` and
  `list_contains`; a dialect with no array type refuses both.

- The differential suite runs on PostgreSQL as well as SQLite and DuckDB:
  `crates/cagara-sql/tests/pglite.mjs` drives
  [PGlite](https://pglite.dev/) — Postgres compiled to WebAssembly — through
  `node`, so the shared cases, `examples/report.cagara` and the `list` cases are
  executed by a real planner. PostgreSQL is the only engine here that can hold a
  `list`, so it is where `ARRAY[…]`, `ARRAY_AGG` and `||` are verified rather
  than compared against the text we expected.

- `list` is a column type. `arrayAgg` collects a group's values into one
  (`agg { k = group .id, xs = arrayAgg .n }` is `xs : list int`), `[1, 2, 3]`
  is a list literal in any expression position, and `<>` gained a third
  instance that concatenates two lists — the same combining operation the
  strings use. The SQL is the target's: `ARRAY[…]` / `ARRAY_AGG` / `||` on
  PostgreSQL, `list_value(…)` / `list(…)` / `list_concat(…)` on DuckDB. A
  dialect with no array type (SQLite, MySQL, T-SQL, the warehouses) refuses the
  query at compile time and says why, rather than writing the list as JSON text
  and changing the type without saying so.

- An expression that reads no row is a value. `year currentDate` is an `int`
  and `truncYear currentDate` is a `date`, while `year .d` still reads the
  column and takes its type from the row. One signature per function is enough —
  a row expression whose row is still unknown is read as its value wherever a
  scalar is expected — so the eighteen `string -> string`-style value twins are
  gone from the prelude, along with the ambiguity they caused: beside
  `expr r date -> expr r date`, a `date -> date` twin tied whenever a column's
  type was not yet known, and only the row can say whether `.d` is a `date` or a
  `timestamp`. A column reference is not affected (`x : int = .a` is still an
  error: it puts a row into the expression), and neither is an aggregate (its
  phase says it is a row computation).

## 0.4.0 — 2026-11-12

The first release with a recorded section: entries that had accumulated under
`Unreleased` from earlier 0.3.x work are included, so a few of them describe
changes that shipped in a 0.3.x tag without a note here.

### The language

- The prelude is two files, `prelude/core.cagara` and `prelude/std.cagara`:
  208 definitions over 143 names. Core is what a query cannot be written without — the
  pipeline, the stages, the joins, aggregates, windows, the operators and null
  handling; std is everything merely useful — strings, dates, casts, extra
  combinators. `cagara doc --prelude` prints them in that order, and every
  definition still carries its `##` block.

- **Stage shorthands are back, as wrappers rather than as second
  implementations.** `q &? p` is `q & where p`, `&=` `select`, `&+` `update`,
  `&*` `agg`, `&.` `order`, `&-` `limit`, `&|`/`&!`/`&^`/`&~` the set
  operations; the joins have their own level — `orders ? on` is
  `innerJoin orders on`, `<?`/`?>`/`<?>` the outer ones — so `q & orders ? on`
  keeps the join on the right. `$`, `<<<` and `<>` are back too. Each shorthand
  is a one-line definition that calls the named stage, so it inherits that
  stage's signatures (including `where`'s nullable one), its phases and its SQL.
  That is what the earlier per-operator `primitive` definitions got wrong: one
  accepted a predicate the stage refused, and another silently meant the wrong
  join. `every_stage_shorthand_writes_the_same_sql` compiles both spellings and
  compares the statements, and `examples/report.cagara` runs its shorthand
  pipelines on real SQLite and DuckDB.

- A function with a single row form also has a **value form**, so it works on a
  constant or a parameter as well as on a column: `upper : string -> string`
  beside `upper : expr r string -> expr r string`. Eighteen functions have one.
  A name overloaded by *source type* (`truncYear` over `date` and `timestamp`)
  deliberately does not: ranking a source type and a phase at once is not
  something the checker does, and `ambiguous use` would be worse than the row
  form, which a value argument reaches by lifting.

- Aggregates are values, and three combinators modify one: `filtered p a` (the
  aggregate over the rows `p` keeps, `SUM(CASE WHEN p THEN x END)`),
  `distinctAgg a` (`SUM(DISTINCT x)`) and `over spec a` (the same aggregate as a
  window). They compose, so `distinctAgg (filtered p (sum .x))` is
  `SUM(DISTINCT CASE WHEN p THEN x END)` — a shape that had no name before.
  Sixteen per-modifier names (`sumFilter`, `countOver`, …) are gone.

- Joins no longer have a `take` record. Reshaping a side is what `select` and
  `update` already do, and doing it on the operand works for every join kind:
  `users & leftJoin (orders & select { user_id, order_id = .id }) (.<id == .>user_id)`.
  A name both sides have stays a type error, and the message says how to reshape
  the operand instead of pointing at a removed form. `Rel::Join` is three
  arguments again; `Prim::JoinSpec`, `CombineFn::Join{spec}`,
  `Cons::JoinOut{take}`, `Payload::On(on, take)` and `join_take_row` are gone.

- `where` accepts a `maybe bool` directly (NULL is not a match), so `whereTrue`
  is gone; `sum`/`avg`/`min`/`max` accept a nullable column, so the `*Maybe`
  duplicates are gone. `countOfMaybe`, `countDistinctMaybe`, `eqMaybe`, `isNull`,
  `isNotNull` and `isTrue` stay: they are different functions, not aliases.

### The checker

- A type name must be one the language has: `decimal` is reported with a "did
  you mean" instead of quietly becoming a type variable that two definitions can
  read at two unrelated types.

- Every overload of a name takes the **same number of parameters**, and no two
  overloads share a **signature** — both are reported at the definition, because
  the second can never be chosen and every use that fits it fits the first. The
  axes that stay legal are the ones the prelude uses: width (`int`/`float`),
  nullability (`a`/`maybe a`), source type and phase.

- `no overload of … matches …` gives each candidate its own line naming the
  first disagreement (`argument 1 expects `int`, the use has `string``), instead
  of printing three signatures for the reader to compare by hand.

- A window spec's `partition` keys are row expressions, not sort keys. They were
  unified with `list (sortkey r)`, so an element that was still a hole became a
  sort key and `partition = [year .at]` asked `year` for a `sortkey`. A
  direction marker is accepted there and ignored, which is granted only in that
  position so `asc (desc .x)` stays an error.

### The tool chain

- `cagara check [--json] <path>…` checks each file as a library and reports a
  whole tree, one object per line with `severity`/`path`/`line`/`column`/
  `message`; exit codes are 0 (clean), 1 (diagnostics), 2 (usage).

- `--param name=value` (or `name:type=value`) supplies a definition the file
  leaves to its caller. The parameter is written into the file as an ordinary
  definition, so its value is checked against every use; a value that does not
  fit is reported against the flag rather than against a line the user did not
  write. `--arg`, `--only alias.DEF` and `--list` are unchanged.

- The language server advertises **incremental** sync: a ranged edit is applied
  to the text (UTF-16 columns, so a character outside the basic plane counts as
  two) instead of replacing the document, and a stale range leaves the text
  alone rather than ending the session. Diagnostics carry a `version` and a
  stable `code` (`unknown-column`, `type-mismatch`, `overload`, …) so a client
  can filter on identity rather than on wording.
  `the_editor_and_the_command_line_agree` checks that the server and
  `check --json` report the same diagnostics at the same positions.

- Six ways the backend computed the wrong *numbers* — `except`/`intersect`
  operands, a window's default frame, an `order` appended to the wrong level, a
  projection dropping a key that a later stage read, `limit` and `offset`
  nesting into "no rows", and a template placeholder that was not an expression
  — are pinned by one audit test, `the_six_wrong_number_bugs_stay_fixed`.

- `cagara fmt` moves a `let` binding down as a block instead of hugging it to
  the `=` / `=>`. Hugged,
  `account_no_with_check_digit = value => let weighted =` stayed on the arrow's
  line while the binding's value and its `in` clause broke one level in from the
  definition, so the three parts of the binding sat in three places and the
  `let` read as a word on the definition's line rather than as the head of a
  block. The arrow's line now ends at the arrow, `let weighted =` opens the
  block under it, the sum indents under that, and `in` rejoins the value's
  column. A binding that fits is untouched (`x = let y = 1 in y`), and a short
  value no longer breaks onto a line of its own just because the rest of the
  binding is long: `let y = 1` stays together, `let weighted =` opens the block.

- The SQL preview is left alone by a save that produced the same SQL. Every
  save re-opened its provider-backed document, reset its language and showed it
  again — and `setTextDocumentLanguage` does not relabel a document, it closes
  it and opens another with the same URI and a different language, so each save
  built and threw away a document per file and asked the editor to re-render a
  pane that already held that text. The preview now compares the SQL it is
  holding against the new text: if they are equal and the tab is visible, the
  save does nothing at all, and the language is set once per preview rather
  than once per save.

- A save republishes the documents whose modules changed, and no others. The
  server published every open document after every save, three times over: once
  from `didSave`, once from the `**/*.cagara` watcher that the same write
  raises, and once from the refresh behind a burst — so a save cost `1 + 3N`
  publications for N open documents, each a full type check of the workspace
  plus a compilation of that root. The workspace now records which roots an
  edit invalidated (`Workspace::needs_publish`) and the refresh publishes those.
  Measured over real stdio LSP on a project whose library files run to
  megabytes: with 46 documents open (81.6 MB of source), one save republished
  13 documents in 0.39 s of CPU and now republishes none in none, because no
  module moved; a keystroke went from 1.6 s of recompilation to 15 ms and one
  publication.

- Opening a document no longer rebuilds the module graph. `didOpen` called
  `Workspace::open_with_buffers`, which builds a new salsa database and reloads
  every open buffer and everything they import — so opening the Nth tab cost the
  parses and checks of all N, and the session was quadratic in tabs. A buffer is
  now added to the live database (`Workspace::add_buffer`), reusing the modules
  already loaded, and closing one goes back to its file the same way
  (`Workspace::drop_buffer`), dropping the two compilations it owned
  (`Workspace::forget_root`). With six documents open, opening all of them costs
  1.5 s of CPU instead of 3.9 s; the first save afterwards answers a format
  request in 0.02 s instead of 4.6 s, and the server holds 388 MiB instead of
  643.

- A save or a watched-file event costs one `stat` per loaded module instead of
  reading every one of them. `reload_from_disk` read the whole graph back —
  168 MB in this project's catalogue — to discover that one file had changed,
  and it also called a file changed when nothing but a BOM differed, because a
  BOM is stripped on the way in and was compared against the raw bytes. Each
  module now records the `(mtime, length)` it was read at, and only a file that
  moved is opened.

- A graph rebuild republishes the documents it changed, not every document.
  Rebuilding is the one thing left that drops every compilation — an edit that
  changes an `import` line, a file that can no longer be read — and it answered
  by publishing each of N open documents, so one such edit cost N compilations.
  The rebuild now compares the graph it built against the one it replaced, by
  path and text, and marks only the roots that reach a module whose text moved:
  rebuilding from the same buffers changes no diagnostics at all. With twelve
  documents open (43.5 MB), an import-changing edit went from 12 publications
  and 4.1 s of CPU to none and 2.0 s, and the 2.0 s that is left is the parse
  and check of everything loaded, which is what a rebuild is.

- Checking is scoped to the modules the root can see. `check` checked every
  loaded module, and an editor with forty documents open has forty module graphs
  loaded, of which one root needs one: publishing one document's diagnostics was
  work proportional to the session. `check_reachable` fills in an empty result
  for a module outside the root's closure, so indices still name the same
  module and a reader that asks about one it cannot see gets "nothing checked".
  Together with the two changes above this is what makes a save proportional to
  what it changed: with twelve documents open, 28.5 MB between them, a save
  plus the watcher event behind it blocked the format request the editor was
  waiting on for 13.5 s of CPU before this change and for 0.01 s after it.

- `cagara fmt` moves a definition's pipeline down: `=` ends the first line and
  the pipeline's first stage opens the block, so the name, the head and every
  `& stage` line up — the head is a stage like the others and is now laid out
  like one. Hugging the head to the `=` put it on the definition's own line
  while the stages it belongs with sat two spaces in, and a head such as
  `nae.dcm_nae_nase_ch_nthchsub_rf_f` spent 74 of the 100 columns on a line that
  read as part of the definition rather than as the pipeline's source. The
  stages themselves are unchanged: a one-stage pipeline that fits is still
  `n = users & agg { t = sum .age }` on one line, and a body of two or more
  stages still shows one stage per line. `examples/report.cagara`, the worked
  examples in `CAGARA.md`, `LEARN.md` and the README are re-laid out to match,
  and `LEARN.md`'s style guide now says which shape to write.

- Typing near the top of a file no longer re-checks and re-elaborates the rest
  of it. A character inserted anywhere but the end shifts every byte below it,
  and the incremental cache read that shift as an *edit*: a definition below the
  cursor parsed to a tree with different spans, its spans were part of both the
  facts that authorize reuse and the parse the checker is handed, and so one
  keystroke rebuilt the file. Over stdio LSP, a single character inserted per
  keystroke into a generated 1000-definition file (84 KB) took **154 ms** to
  report its own diagnostics and now takes **19 ms**; at 200 definitions, 29.5 ms
  to 2.5 ms. Nothing was added outside the pipeline: the same `check` runs the
  same per-definition checks, and the same `compile_reusing` runs the same
  elaborations. What changed is what counts as the same definition.

  Per definition, the workspace now decides whether an input is current by
  comparing its *text* (`Workspace::unchanged_defs`) rather than its parsed
  tree. A definition whose own text is byte-identical keeps its input — and with
  it its memoized check — even when everything above it moved. The spans that
  check recorded are then stale by exactly the distance it moved, one offset for
  the whole definition, and `module_check` applies that offset where a span
  becomes a position: rendered diagnostics, the module's typed-span index that
  hover searches, and the two places in normalization that build an origin from
  a typed span.

  In the compilation, a definition's offset is no longer one of its
  `DefinitionFacts`. A definition that only moved is not dirty, so its cached
  relation is reused; the locations it carries are offsets into the text it was
  compiled against, and `incremental::Moves` translates each one through the
  definition that wrote it, refusing reuse rather than guessing when a module's
  definition list changed and an index no longer names the same definition. The
  proof is still exact — a definition's text and the closed data its check
  produced, with no hash standing in for equality — it just no longer says that
  moving is changing.

  Two tests that asserted the old behaviour now assert the new one: `cached
  relations keep current source locations` still requires a reused relation to
  equal a fresh compile, and `an edit rebuilds its module` became `an edit
  rebuilds the definition it touched and keeps its siblings`. A comment-only
  insertion above every definition now re-checks nothing, re-elaborates nothing,
  and still produces a relation identical to a fresh compile.

- Publishing diagnostics dedupes them through a set instead of scanning the list
  it is building. A file being typed has as many diagnostics as it has errors,
  and comparing each new one against every one already collected made publishing
  quadratic in the error count — the quadratic the compiler's own collector had
  already been fixed for, reintroduced in the layer that renders the same
  diagnostics for an editor. The message is also cloned once now, on the way
  into the set, rather than once per comparison.

- The extension host is bundled into one file, so the VSIX is eight files
  instead of 235. 223 of those were `node_modules`: `vscode-languageclient` and
  the tree it arrives with — `vscode-jsonrpc`, `vscode-languageserver-protocol`,
  `vscode-languageserver-types`, `vscode-languageserver-textdocument`, `semver`,
  `minimatch`, `brace-expansion`, `balanced-match` — every one of them needed
  at runtime, so no ignore pattern could take them out, and `vsce` said so on
  every package run. `npm run bundle` folds them into `dist/extension.js` with
  esbuild, `main` points there, `dependencies` is empty, and `.vscodeignore`
  drops `node_modules/` and `out/`. `vscode` stays external: the editor supplies
  it, and it only exists inside the extension host. The bundle is not minified
  and keeps its names, so a stack trace from a VSIX — which carries no source
  map, `.vscodeignore` drops `**/*.map` — is still readable; the map is written
  anyway, because F5 debugs the bundle and a breakpoint in `src/` needs it.
  `tsc` still runs and `out/` still exists —
  `npm test` compiles into `out-test/`, and `stage-server.mjs` reads
  `out/serverpath.js` — but `npm run compile` now finishes by bundling, so F5
  and a packaged VSIX run the same file.

- The SQL the extension shows beside a `.cagara` file is a preview instead of a
  second editor. Saving with `cagara.showSqlOnSave` on used to open a new
  untitled buffer, focus it, and give it half the window: the save moved the
  cursor out of the file being written, the file lost half its width, and a
  statement on one line ran off the right edge of the other half. The preview
  now opens without moving the keyboard (`cagara.sqlPreviewFocus`, off by
  default, turns that back on), sizes the two columns 2:1 the first time the
  split is made — once, so a divider you drag stays dragged — and wraps, since
  a pane a third wide and a `CASE` a hundred characters long are not
  compatible. The column is a remembered split rather than a new one per save:
  a second file's SQL opens where the first one's did. And it is one tab per
  source file, `q.cagara.sql`, served by a content provider and refreshed in
  place — read-only, so closing it never asks to save — instead of an
  `Untitled-1` per save that no longer says which file it came from. Wrapping
  needs a language of its own, because `[sql]` is the user's and this is a
  read-only preview: generated SQL is `cagara-sql`, which takes its tokenizing
  from the built-in SQL grammar by scope name and its `editor.wordWrap: "on"`
  from `configurationDefaults`.

- A call that breaks now puts one argument per indented line, always. Packing
  kept the early arguments on the head's line and pushed the rest below, so an
  argument's position depended on its length, and an argument that opened a
  bracket left the ones after it past the `)` — `) (same_day process_date)`,
  which is where a reader stops counting arguments. Every argument now opens
  its own line in the same column:

      corporate_current_account_open_count_day = process_date =>
        corporate_current_account_open_count
          (toString (truncYear (toDate process_date)))
          (same_day process_date)

  The trade is that a call whose head takes one long argument and several short
  ones — `ifThenElse (cond) .presub .subcode` — now gives each its own line
  where it used to keep the last two together.

- Staging the server builds it before copying it, and copies the newer of the
  two builds that can exist. A stage is a copy and a copy is a snapshot:
  nothing else in the loop rebuilt, so the development host launched whatever
  binary was staged last — an Oct 14 build against Oct 22 sources, with the
  staged file looking current because a copy carries the copy's timestamp.
  `stage-server.mjs` now runs `cargo build -p cagara-cli --release` itself, and
  refuses to stage anything if that build fails; the build is skipped when
  packaging for another platform (that binary was built on that platform),
  when `CAGARA_STAGE_RUST_TARGET` names a toolchain, or with
  `CAGARA_STAGE_NO_BUILD=1`. It also picks the *newer* of
  `target/release/cagara` and `target/<triple>/release/cagara`: preferring the
  triple whenever it existed staged that one however old it was, so a fresh
  `cargo build --release` could be ignored for a months-old musl build.

- The language server names the build it is, as the first thing it says after
  initialization: `cagara 0.3.1 (24b8547, release, x86_64-unknown-linux-gnu,
  built 2026-10-26 03:12 UTC)`. A binary is staged into `editors/vscode/bin/`,
  packed into a VSIX, copied into an install directory — and once copied,
  nothing on the outside says where it came from, because a copy carries the
  copy's timestamp, so an old build looks new exactly when it matters. A
  session that spent a minute in a debugger was measuring an Oct 14 compiler
  against Oct 22 sources with no way to see it. `crates/cagara-cli/build.rs`
  stamps the commit (`+dirty` when the tree had uncommitted changes to tracked
  files), the profile, the target and the time, honouring `SOURCE_DATE_EPOCH`
  and falling back to `unknown` wherever git is absent rather than failing the
  build. `--version` is unchanged: it is the one line scripts parse and the
  reference documents, and a stamp in it would be a format change for every
  consumer.

- `cagara.formatOnSave` formats a file as it is saved, before the text is
  written, so the file on disk is the formatted text and the buffer is not left
  dirty the way formatting after the save would leave it. The edits are the
  language server's, asked for through the command Format Document runs, so a
  save and `Shift+Alt+F` produce the same text — including the property that
  only the lines that change are replaced. A server that is not up cannot
  fail a save.

- The extension names the server it runs, in its output channel: the path,
  where it came from, and the file's date. A bundled server outranks every
  other candidate, and a development host stages one from the checkout it was
  launched from, so two checkouts — or a stage older than the sources — run an
  older compiler with nothing on screen saying so. The development host also
  says that `Ctrl+Shift+I` is Developer Tools there rather than Format
  Document: both claim the key on Linux, and the DevTools binding exists only
  in a development host, where its weight (250) beats the format binding's
  (100), so formatting from the keyboard there opens a debugger instead. The
  line points at `Shift+Alt+F`.

- Formatting sends the lines that changed, not the whole file. The language
  server answered `textDocument/formatting` with a single edit spanning line 0
  to the end, and an editor pays for that edit in full: every token and fold
  invalidated, an undo entry the size of the file, the cursor and selection
  moved, and — with a vim or neovim client mirroring the buffer elsewhere —
  every line pushed back again. Formatting one definition therefore cost the
  editor what retyping the file costs, however fast the formatter itself is
  (8 ms on `prelude.cagara`, 49 KB, and nothing at all on a file that is
  already formatted). The edits are a line-level patience diff now: a line
  occurring exactly once in each text anchors the two, and the gaps between
  anchors are compared again, so a re-laid-out definition is one small edit
  and its neighbours are in no range at all. A 56-line file whose third
  definition needs laying out goes from one 56-line replacement to one
  one-line replacement.

- Type checking is memoized per definition, so a keystroke re-checks the
  definition it touched rather than the file it is in. A module used to be one
  salsa query: any edit re-ran inference over every definition, 140 ms at a
  thousand definitions, whether one digit of one literal had changed or not
  (measured: the same 1000 definitions split across ten modules re-checked in
  17 ms instead of 180 ms). Each definition is now an input of its own — its
  name kept apart from its body, so editing a body leaves the module's name map
  alone — and `def_check` checks one definition, reading the memoized check of
  any definition above it. A reader therefore depends on the definition it
  read, not on the whole file. The language server's keystroke went from 206 ms
  to 42 ms at a thousand definitions, and from 19 ms to 3 ms at a hundred.

  A name defined *below* its use is still checked inline, as before: that is
  what lets a forward reference close a cycle and report `q = q` as the
  recursion it is, where routing it through salsa would make it a salsa cycle
  instead. The depth guard stays where it was too, and now attributes its
  diagnostic to the definition whose chain is too deep, with the module keeping
  only the first such diagnostic so one broken chain is reported once.

  Parsing is still per file, and so is collecting a module's results, so a
  keystroke still costs a parse (about 8 ms per thousand definitions). An edit
  that changes a *type* also re-checks more than its direct readers, because
  every check reads the module's name map; `docs/PERFORMANCE.md` records both.

- The language server no longer queues keystrokes behind its own analysis. It
  ran on one thread: a change was checked and its diagnostics published before
  the next message was even read, so ten keystrokes typed in a burst cost ten
  full checks of the file — 2.3 s of backlog on a thousand definitions — and a
  hover asked meanwhile waited for all of it. The message loop now only reads
  and routes; an analysis thread owns the workspace, and the work it is handed
  is collapsed before it runs: superseded `didChange`s for a document are
  dropped unread, because their text no longer exists anywhere. A burst of ten
  keystrokes settles in 0.4 s instead of 2.3 s, and no document waits behind
  another's copy.

- Publishing every open document no longer recompiles them all. The compilation
  cache held one root — whichever was current — so switching roots (which
  publishing each open document does) discarded the previous result: an edit
  cost one compilation per open document, 350 ms per save at four documents.
  Caches are keyed by root now, and dropped only for roots that can reach the
  edited module through imports. Publishing a document that did not change is a
  cache hit, so the same save is 0.5 ms.

- A save or a watched-file event re-reads the files in place instead of
  rebuilding the graph. Rebuilding keeps only the texts held in memory and
  throws away every memoized parse and check, including each open document's
  compilation, which the publish that follows then redid from scratch. Files
  whose text is unchanged are now left alone, and a changed one is checked again
  like any edit; only a changed import list still needs the graph rebuilt.

- Column completion no longer rebuilds the workspace for every `.`. Probing for
  the columns at the cursor checked a copy of the whole graph — a new database
  with every module re-added and the prelude re-parsed — which cost 345 ms on a
  thousand definitions, and cost it again for a request asking the same question
  twice. The probe is one dedicated module inside the live database, sharing the
  memoized parses and checks of the modules it imports: 163 ms for a new text,
  0.3 ms for a repeat.

- A call whose last argument is a parenthesised condition no longer strands the
  arguments before it. Hugging the paren printed `ifThenElse (` on the call's
  line, the condition indented under it, and `) (toYuan .lstbal)
  (toYuan .balance)` on the line after the `)` — the arguments after the
  bracket were only visible by counting from a `)`. The hug is now taken only
  when the hugged parts fit, so such a call packs its arguments like any other,
  and two record fields that differ by a few characters no longer get
  different shapes.

- A lambda whose body is a pipeline moves the pipeline down after the arrow
  when it does not fit, with the `&` stages flush with the head:

      name = customer_number =>
        some_query
        & where (.customer_number == customer_number)

  Instead of hugging it, which left `=> some_query` on the definition's line
  however wide it grew — nothing measured that first line, so a long head ran
  past the width. A short pipeline body still stays on the arrow's line, and a
  definition's own pipeline is unchanged.

- `cagara fmt` no longer shreds a long application. Arguments used to be
  laid out all-or-nothing: one column past the width and every argument got a
  line of its own, so 18 arguments became 19 lines where two would do. They now
  fill the lines after the head, breaking only where the next argument would not
  fit — and a body that fits once it has moved down is not split at all.
- A `case` used as a definition's body now moves down whole when it does not
  fit, instead of hugging `x = case {` and spending the rest of the width on
  nothing: `x =` on one line, then `case {` and its arms indented under it. A
  short `case` stays on the `=` line, and a record field's `case` still hugs
  (`b = case { ...`), which is the shape the reference writes.

- A lambda's parameter can carry a type annotation: `(x : string) => body`.
  The annotation is checked, not noted — the body is typed with the parameter at
  that type, and a use has to supply it, so `(x : string) => x + 1` is the
  overload error it looks like and `users & named`, where `named` reads columns
  the argument does not have, is reported rather than passed along. The
  parentheses are required: `x : string => body` stays a syntax error, because
  a `:` cannot otherwise say how far it reaches (`f x : string => body` would
  annotate the application's argument, or its result, or the lambda), and the
  bare form would only be available where an expression starts. `let` still
  binds without one; write the lambda it stands for.

  A type variable in the annotation is *filled in* by the argument rather than
  promised for every type: `(least : expr r int) => q => where (.age >= least) q`
  infers `expr { age = int | r } int -> query { age = int | r } -> query { age = int | r }`,
  the row it was given. That is the same text a signature would use, read the
  one way a parameter can mean it, and it is what makes an annotation useful
  here at all: a signature's `r` is rigid, and a rigid row clashes with the row
  of the first column a body reads.

  The parameter is now a boxed `ast::LambdaParam` — its name, its own span, and
  its optional annotation — so the language server finds the name inside the
  parentheses for hover, go-to-definition, references, and highlights, and an
  expression node still costs what a name does. Writing `x : int => body`
  reports the form it wants instead of "unexpected tokens after definition".
- Document a table's columns, one level below the definition that names them. A
  column is a field of a record type, so it cannot be an item with a `##` block
  of its own; the block now goes above the field, inside the signature:

      users : query {
        ## The primary key.
        id = int,
        ## Display name; two people may share one.
        name = string
      } = table "public" "users"

  `cagara doc` prints those notes as a `Fields:` list under the table, and
  `--json` carries them as a `fields` array with the undocumented ones present
  and `null`, so a tool asking what columns a table has does not have to infer
  the gap. The two levels are independent: the block above `users` is the
  table's, the block above `id` is that column's.
- `cagara doc --check` reports a record type that documents some of its fields
  and not the rest, naming each remaining field and its line. A record with no
  field documentation at all says nothing — a table whose columns are
  self-evident is not a gap, and warning about every field of every signature
  would bury the definitions that do need writing. Still warnings, still exit 0.
- A record type's fields now carry their own spans in the AST
  (`ast::RecordField`), which is what attaches a doc block to a field. Nothing
  else about the AST changes, and the two places that convert a record
  annotation to a type read the field through the struct.
- Hover a column's documentation. A column is a field of a record type, so the
  type checker has nothing to point at — unification matches shapes, not
  declarations, and the table a use came from is gone by the time the use is
  typed. What survives is the program's shape: the row a column is read from is
  the *input row* of the stage it sits in, and that input is the query the stage
  is piped from. The language server follows that chain down through the steps
  that keep their columns (`where`, `order`, `limit`, `offset`, `distinct`),
  reads the column's block from the declared record type of the definition it
  reaches, and appends it to the type it already showed. `.>x` in a join
  predicate follows the join's own query, `.<x` the one piped into it, and a
  column inside a `select`/`update`/`agg` argument is read from that stage's
  input row — which is where those dots actually point. `t = aam.tbl` is a step
  rather than a declaration (it says nothing about the columns), so the walk
  follows its body instead of stopping there, and the `&…` shorthands (`&?`,
  `&.`, `&-`, `&|` …) carry their stage inline and read the piped query's row
  like every other stage.
- Hovering a field where it is *declared* — `age` in
  `users : query { age = int }` — shows its block as the whole tooltip. A field
  has no type of its own to report, and the line beside the cursor already says
  it, so the documentation is what the reader is asking for.
- Nothing is shown when the walk reaches no declaration: a column a `select`
  computed, one `prefix` or `agg` named, or one a join merged has no single
  place that named it, and attributing it to another table's identically named
  column would put the wrong words on the screen. The hover is then exactly what
  it was: the type.
- The examples document their columns (`schema.cagara`'s one table,
  `report.cagara`'s two), and `tests/snapshots/pipeline_golden.txt` is
  re-recorded for it: the emitted SQL and the pipeline output are unchanged, and
  only the byte spans moved, because the generated programs' signatures are now
  written over several lines. Checked the same way as before, by normalizing
  `start:`/`end:` away and diffing.

- `cagara fmt` lays a multi-line `case` out the way §4.5 of `CAGARA.md` writes
  one: `case {` ends its line, every arm and its `;` gets a line of its own,
  and `}` closes the last one. It used to hang the first arm off the `case {`
  line and leave `}` on the last arm's, so the reference's own example came back
  reformatted into a shape the reference does not show, and a `case` written one
  arm per line was not stable. A `case` that fits still stays on one line.
- A `case` inside a record is no longer folded into `{ a = 1, b = case { arm;`
  on one line: a record whose field value is a `case` written over several lines
  (or holding a comment) breaks one field per line, so the layout survives a
  format. The `case` itself is kept on its field's line and indents its arms
  from there.
- An application's last argument no longer gives up being hugged because of a
  comment *inside* it: only a comment between the argument's own braces breaks
  the call, which is what that comment is about. `select { ... }` with a comment
  in a field keeps `select {`.
- A `case` arm's value is indented from the arm, so a nested `case`'s or
  record's `}` can never land at the outer arm's level, where it would read as
  the outer `case`'s own brace.
- A lambda's layout is decided by width alone, and now has tests saying so:
  `f = a => body` is one line while it fits, whether or not it has a signature
  and whether the source put the body on the `=>` line or the next one. When it
  does not fit, the parameters stay on the `=` line and the body moves to an
  indented line; a body that brings its own lines (`case`, a record, a
  pipeline) is hugged and breaks itself, so `a =>` is never left alone.

- Documentation that lives with the definition it describes: `##` above a
  definition documents it, `#!` above the first item documents the file, and
  both are ordinary comments to the compiler — a file without them means exactly
  what it meant before. `cagara doc <file>` prints the reference (a section per
  name, with the inferred signature and the `##` text), `--json` prints it for a
  tool, and `cagara doc --prelude` prints the built-in prelude's own. Hover now
  appends the same text, so a definition is written once and read in the editor,
  in the reference, and in the generated JSON.
- `cagara doc --check` lists the top-level definitions that have no `##` block.
  It **warns and exits 0**: a missing doc comment is a writing task, not a
  compile error, and a project should be able to grow documentation without its
  build turning red over what is not written yet. Adjacent definitions of one
  name are reported and printed as one entry, because an overload set is one
  thing to document.
- The prelude is now documented definition by definition, which is what
  `cagara doc --prelude` prints: 156 entries covering every name in §7 of
  `CAGARA.md`, with the reasoning that used to live in section headers next to
  the definition it explains. The examples document their definitions too, and a
  test keeps both that way.
- `crates/cagara-hir/tests/snapshots/pipeline_golden.txt` is re-recorded. The
  pipeline output is unchanged; what moved is the positions. Prelude byte spans
  (module 0) follow the new comment lines, and the diagnostics for
  `examples/errors.cagara` and `examples/public.cagara` name the new line
  numbers, since documenting those files added lines above the code. The
  re-record was checked by normalizing `start:`/`end:` away and diffing: the
  only remaining differences are those line and column numbers.

- Hover a column as the expression type it has (`expr r string`, or
  `expr (join r s) int` for a side-qualified column) instead of the bare value
  type. A column is row-phase, which is what an `expr r a` parameter accepts, and
  `string` hid both the phase and the row: a reader copying it into a helper's
  signature wrote `string -> string`, which the checker refused. A literal keeps
  the type it was lifted to, because it may be a label (`limit 2`) rather than an
  expression.
- Remove the `merge` prelude definition. It had no relational lowering, so any
  well-typed use of it ended in an internal error; `merge r s` is a row *type*
  former, used by `update` and the joins, and two queries are combined with a
  join or a set operation. `primitive "__merge"` stays in the primitive table and
  is still refused as a compiler fault.
- Remove the unreachable `decimal` scalar type from the checked layer. A name in
  a type position that is not one of the built-in constructors is a type
  *parameter* (signatures bind theirs implicitly), so `decimal` never produced a
  scalar type of its own; `docs/LEARN.md`, `docs/CAGARA.md` and `docs/PLAN.md` now
  state that behaviour instead of claiming a decimal type exists.
- Delete code that no pass reached: the arena's introspection surface
  (`QueryNode`, `CompiledQuery::{root, row, node, nodes, chain, names}`,
  `QueryNodeKind::arity`, `Payload::is_prefix`, `Builder::{with_budget, row,
  charge}`), the per-node budget charge (the normalizer charges as it reduces),
  `Value::is_identity` and `normalize/thunk.rs`, `Verified`,
  `TemplateNodeKind`/`template_node_kind`, `ScalarType::{is_maybe, pow_name,
  strip_maybe, elem}`, `Error::is_unsupported`, `core::Diagnostic`,
  `TypeCheck::result_expr`, `Ops::MIN_LEVEL`, `Budget::{depth, spend_node}`,
  `Env::is_empty`, and `_frame_of`.
- Accept every `mapValue` wrapper the type-level table names. The arena decoded
  the label with its own `match`, which knew `nullable` and `list` but not `id`,
  so `q & mapValue "id"` type-checked and then failed at lowering; the stage now
  reads the checker's one table (`check::reduce::value_map_of`).
- Drop `DefinitionKey` and `CompiledQuery::key`. Reuse is decided by comparing
  exact per-definition facts, so the source hash the compiler computed for every
  root definition on every compile had no production reader.
- Correct documented claims that the compiler contradicted: `%` is `int` only,
  `as` is optional on `import`, `--dialect` refuses `fullJoin` for MySQL, the
  nullability and window diagnostics are quoted as emitted, outer-join filters
  stay in a derived table (only inner-join inputs inline), `omit`'s key may pass
  through a helper's parameter, name rewrites cannot collide, `mapValue` is a
  writable stage, `fmt` leaves a `;`-terminated item verbatim, `$` is the loosest
  operator and `<<<` shares `>>>`'s level, and the date/string intrinsic split.

- Add `nothing` as the typed SQL NULL value; `just` continues to lift a
  non-null value into `maybe`.
- Allow an optional top-level `;` between items, and treat a column-0
  identifier that is not a definition header as a continuation with a targeted
  layout diagnostic instead of a confusing parse error.
- Add local `let name = value in body` bindings. They are lexical,
  monomorphic, and inlined during normalization, so they add no SQL. The
  formatter and the language server (hover, go-to-definition, references,
  completion) understand the binding name.
- Add explicit nullable aggregate helpers (`sumMaybe`, `avgMaybe`, `minMaybe`,
  `maxMaybe`, `countOfMaybe`, `countDistinctMaybe`). They pass the nullable
  column to the SQL aggregate unchanged, preserving SQL's null-skipping
  semantics; coalescing first would change `avg`/`min`/`max`.
- A definition named `main` that is not a `query` is now a compile error
  instead of a silent no-output success. A file with no `main` is still a
  library, and `--only` can still inspect a scalar helper.
- `toInt`/`toFloat` and the `try*` casts now target the language's widths: a
  64-bit integer and a 64-bit double, spelled per dialect. `toInt` of a float
  truncates toward zero instead of inheriting PostgreSQL/MySQL cast rounding.
- Lower an empty `inList []` to a constant `FALSE`/`TRUE` rather than invalid
  `IN ()` SQL, and reject `fullJoin` for the MySQL family, which has no
  `FULL JOIN`.
- Add math helpers (`abs`, `round`, `roundTo`, `floor`, `ceil`, `sqrt`,
  `power`, `sign`, `greatest`, `least`), `toString` for `bool`, `tryDate` /
  `tryTimestamp`, and the window helpers `firstValue`, `lastValue`, `ntile`,
  `percentRank`, and `cumeDist`.
- Document field-tail open rows (`query { id = int | r }`) as the way to
  annotate column-reading helpers.
- Add filtered aggregate helpers to the prelude (`sumFilter`, `avgFilter`,
  `minFilter`, `maxFilter`, `countFilter`, `countOfFilter`,
  `countDistinctFilter`). They are the portable `CASE` equivalents of SQL
  `FILTER (WHERE ...)` and keep the unfiltered aggregate's result type.
- Reject self- and mutually recursive definitions during type checking, even
  without an annotation. Previously an unannotated cycle could check as a
  fresh type variable and produce no SQL.
- Accept a leading UTF-8 BOM on input; `cagara fmt` preserves it.
- Render diagnostics with character columns and clip very long source lines.
- Write formatted files through a sibling temporary and rename.
- Publish LSP diagnostics for the edited document immediately and refresh other
  open documents after a short debounce, instead of recompiling every document
  on every keystroke.
- Fix the README example (`sum` is nullable), compile the README example in CI,
  and check the version references in `flake.nix`, `CAGARA.md`, and the VS Code
  README.
- Replace the stale "declare operators in prelude.cagara" guidance in
  diagnostics, comments, and editor syntax files with the fixed-table rule.
- Fix rustdoc links, add a rustdoc CI gate, and add Windows/macOS compile
  checks plus a scheduled RustSec audit.
