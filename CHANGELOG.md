# Changelog

Each release is a summary of what a user can see. The commits are the detailed
record: the reasoning, the alternatives, and the regression that pins each one.

## 0.8.5 — 2026-12-18

A patch release that makes the VS Code extension a single universal package.

- **The VS Code extension ships one universal VSIX.** The language server is
  built for `wasm32-wasip1` and run with the editor's own Node through a
  bundled WASI runner, so the same package works on every platform. The
  per-platform native VSIX packages are gone; the six native CLI archives
  remain in the release. The wasm language server uses a single-threaded LSP
  loop, which WASI requires.
- **`cagara.useLocalBinary` selects a native build.** Setting it makes the
  extension skip the bundled wasm server and look for
  `target/release/cagara`, then `target/debug/cagara` in a trusted workspace,
  then `cagara` on `PATH`. `cagara.path` still overrides every candidate.

## 0.8.4 — 2026-12-18

A patch release with the correctness and tooling fixes from the code review.

- **Compiler:** a key-mapper type cycle is rejected with a diagnostic instead
  of overflowing the stack; `distinctAgg` on a zero-argument aggregate is a
  program error instead of generating `COUNT(DISTINCT *)`; `over ... (arrayAgg
  ...)` lowers as a windowed list aggregate; and the running-window default is
  attached to every `over` of an aggregate, including user `sql` aggregates,
  rather than guessed from SQL function names.
- **SQL output:** post-generation scanning follows the target's backslash
  rules, so a string ending in `\` no longer leaves internal markers
  (`CAGARA_VALUES`, `CAGARA_LAMBDA`, …) in PostgreSQL, DuckDB, Trino or ANSI
  SQL; an apostrophe inside a quoted identifier no longer hides later literal
  escaping.
- **Input and tooling:** oversized numeric type parameters are reported; a
  column-zero `import` ends an unterminated record type; CSV fields reject
  text after a closing quote; JSON/YAML/TOML list columns validate homogeneous
  element types; module docs work without a trailing newline; the formatter
  keeps inline multi-line block comments; LSP formatting no longer panics on
  a CR inside a comment; and manifest warnings are reported even when the
  dialect stays ANSI.

## 0.8.3 — 2026-12-17

- **The stage-folding depth default is now 32.** `MAX_LOWER_DEPTH` rose from 16
  to 32, so real report pipelines that combine many non-peelable stages no
  longer report "folds more than 16 stages"; peelable filter/update/projection
  runs still cost no depth, and the compiler's 32 MiB stack gives the bound
  headroom.

## 0.8.2 — 2026-12-17

A patch release in the 0.8 line that changes the surface grammar while the
language is still WIP.

- **Case arms use `->`.** Lambdas keep `=>`, and function types also use `->`.
  Case conditions and values are ordinary expressions again, so the parser no
  longer needs arm-depth brackets, lambda/case disambiguation, or the special
  colon diagnostic.
- **Local bindings are brace blocks without `let`/`in`.**
  `{ x = e1; y = e2; body }` binds sequential names and evaluates the final
  expression as the body. Records keep comma-separated fields; the parser
  decides a brace group after the first `name = expr` from `;` versus `,`/`}`.
  `let` and `in` are ordinary names again; `inList` remains the membership
  function.
- **Parser and lexer simplify and speed up.** Significant tokens are indexed
  once for O(1) peeks; record/binding blocks parse in one pass with checkpoint
  wrapping; lambda lookahead only scans the annotated parameter form; the
  lexer reuses one `logos` lexer across a token run. Formatter, AST lowering,
  prelude, tests and documentation follow the new grammar.

## 0.8.1 — 2026-12-17

A patch release with the review fixes: the command line and the data readers
changed behavior for some inputs, and the CLI gained shell completion and
standard `--help`.

- **Reused queries are shared through CTE chains.** A relation used more than
  once — including under a projection or a join, and including a shared relation
  inside another shared relation — is emitted as a named CTE in one flat
  `WITH` list instead of being duplicated. An ordered shared query stays inline
  so its ordering is not assumed to propagate. Erasure now charges its output
  against the work budget, so a graph shared in memory cannot expand into an
  unbounded `Rel` tree.
- **Sort keys survive `omit`, `prefix` and `suffix`.** Dropping or renaming an
  output column retargets a carried `ORDER BY` to the value it sorted, instead
  of leaving a dangling or silently rebound name.
- **The CLI is built on clap.** `cagara <file>` still works with an optional
  subcommand; help and usage errors are per command; `cagara --version` works
  anywhere; `cagara completions <SHELL>` writes a completion script; `--only`
  accepts only a definition name; `--arg` values are written as safe Cagara
  literals; `--param` rejects non-finite floats and canonicalizes finite ones.
- **SQL backend correctness fixes.** `QUALIFY` predicates are rewritten for the
  target; `UNNEST`/`LATERAL` sources are visited by the dialect pass; the
  emulated full join keeps a right-hand column named `exists`; literal
  `ROLLUP`/`CUBE` keys emulate grouping sets instead of becoming ordinals;
  window ordering honors `nullsFirst`; Oracle uses `TRUNC(a / b)` and
  `MOD(a, b)`; and bind parameters are resolved on AST nodes rather than by a
  text scan, so names or templates spelling a marker stay literal.
- **Data readers:** a blank line in a one-column CSV is a NULL row (blank lines
  in multi-column files remain ignored), and duplicate JSON object keys are an
  error instead of silently overwriting values.
- **`build --json` reports output failures** — name collisions, an unusable
  `--out`, and write errors — in the document's diagnostics.
- **Language server:** malformed JSON payloads are skipped instead of ending the
  session; a leading BOM is mapped across the protocol boundary; `cagara.toml`
  is re-read on manifest events/saves and data-file events republish dependent
  queries; server logging no longer panics on closed stderr; the VS Code
  extension watches the manifest and data formats.
- **HIR:** ascription nodes and symbol literals record their types; trial
  unification rolls back kind adoption; forward-referenced definitions no
  longer duplicate or misattribute warnings.

## 0.8.0 — 2026-12-17

A minor bump because the `catalog` declaration is removed. The release also
fixes the emulated full join on the MySQL family, stops publishing bare
binaries, drops the Nightly workflow, and brings the agent reference and its
checked catalog in line with the compiler.

- **The `catalog` declaration is removed.** `catalog "schema" { … }` was a second
  way to write what `table "schema" "name"` already says, so the compiler no
  longer parses it: declare each table with `table`. `catalog` remains an
  ordinary definition name like any other, and the formatter, language server and
  documentation no longer have a case for the removed form.
- **An emulated full join keeps shared right columns.** `fullJoin` on the MySQL
  family projected its anti-join branch under the output alias `right_<name>`
  instead of the right input's own column, so joining two inputs that shared a
  column name failed with `internal: stage has no column right_id` on MySQL and
  StarRocks. The branch now selects the input column and keeps it under
  `right_<name>`, matching the native `FULL JOIN` output.
- **The agent reference is reorganized and corrected.** `CAGARA.md` gains a
  Start here card, task index, complete prelude catalog (including list/JSON,
  `rename`, `join`, `unnest`, `rollup`/`cube`, `++`, and the cast overloads), and
  recipes for latest-row dedupe, running windows, existence joins, pivots and
  typed parameters; stale claims about comparisons, `just`, `== nothing`,
  semicolon layout, `join` symbols, decimal literals, casts, frames and dialect
  limits are fixed. The catalog is now checked against §5/§7 rather than the
  whole file, and §4.2 is checked against the compiler's operator table.
- **Releases publish only platform archives and VSIXs.** The bare `cagara` and
  `cagara.exe` files staged for the VS Code packaging job are no longer copied
  into the GitHub release; the assets are the six `cagara-<tag>-<platform>.tar.gz`
  archives, their checksums, and the VSIX packages.
- **The Nightly workflow is removed.** PGlite, the Python-sqlglot emulation and
  the long fuzz sweep are local runs (`docs/ENGINE-TESTS.md`); CI keeps the
  SQLite/DuckDB differential job. The long sweep remains available by hand as
  `CAGARA_FUZZ_SEEDS=20000 cargo nextest run -p cagara-sql --test fuzz
  --run-ignored=only --locked --no-capture`.

## 0.7.3 — 2026-12-15

- **Diagnostics count characters, not bytes.** `cagara check` copied the
  byte-offset column into its report, so on a line with a multi-byte character
  before the caret it printed a different column from `cagara file.cagara`
  (22 versus 21 for the same diagnostic). It now uses the character column
  both commands and the documentation promise.
- **A CR-only file has more than one line.** The lexer and parser have always
  treated a bare `\r` as a line break; the diagnostic line table counted only
  `\n`, so every position in such a file reported line 1. One line-index rule
  in `cagara-syntax` now serves the checker, the document model and the
  formatter, and a regression pins a CR-only diagnostic to line 2.
- **The editor integrations agree with the language.** nvim's comment setting
  said `#` (the language says `--`, with `{- -}` blocks), the VS Code dialect
  list was a hand copy no production code read, and the language server's
  unknown-dialect warning listed ten of the eighteen targets. All three now
  come from the compiler's own definitions.
- **ClickHouse string literals keep their backslashes.** A value with one `\`
  was compiled to four: the backend doubled it and sqlglot's ClickHouse
  generator doubled it again. A `values` cell is now compared by its decoded
  value on every target, so an escaping difference is a wrong row rather than a
  spelling nobody read.
- **A refusal after lowering names the stage it is about.** A `list`, `json`,
  `decimal` or `try*` construct a target cannot express was reported at `0:0`;
  the relation is asked again on the failure path, so the diagnostic points at
  the stage that wrote it.
- **A syntax error is reported as a syntax error.** A malformed `catalog` entry,
  a lambda's annotation and an unnameable field used to be tagged as a
  documented *limit*; they are ordinary syntax errors now. Each top-level item
  is its own error domain, so one item's recovery no longer silences the next
  item's diagnostics.
- **A data file's float is written as a float.** `1.0` used to become the SQL
  literal `1`, `-0.0` became `-0`, and `1e300` became a 300-digit integer.
  A `float` cell now carries a finite, fractional, shortest-round-trip literal;
  a TOML/YAML infinity or NaN is refused with the row and column that held it.
- **The editor and `cagara` agree on a project's dialect.** The language server
  reads `cagara.toml` when the editor's `cagara.dialect` setting is empty (the
  new default), and the VS Code extension starts the server in the workspace
  root so both searches start in the same place. `cagara-config` owns the
  discovery, parsing and validation for both.
- **The pipeline snapshot's import cases compile.** The golden test opened
  sources as in-memory text, so its two import cases recorded `cannot import`
  and the module/alias path was never exercised there; it now opens each file as
  a file and records the queries it actually produces.

## 0.7.2 — 2026-12-14

- **Dependencies are current.** serde is 1.0.230 (with `serde_core` and
  `serde_derive`), and `cargo update` moved `indexmap` 2.15, `encoding_rs`
  0.8.44, `granit-parser` 2.2, `annotate-snippets` 0.12.18 and the parser's
  support crates. `Cargo.lock` records what the pinned `Cargo.toml` ranges
  resolve to; no language or SQL output changed with them.
- **A partially applied `main` says which argument is missing.** `main = helper
  x` where the helper still takes another argument used to answer with the whole
  function type — for a table-backed helper, a wide row plus three unresolved
  overloads on one line. The entry point check now says it is a function that
  still takes *n* argument(s), and the type printed for any other non-query
  `main` is capped to one line.
- **Diagnostics stop pointing into the prelude.** Reducing a prelude helper used
  to blame the helper's own body for a mistake in the caller: `inc (coalesce 0
  (sum .age))` reported `<prelude>:996:87`, and `sortKey "sideways"` reported
  `prelude/aggregate.cagara`. A node built during an inlined definition now takes
  the innermost source location that belongs to the definition being compiled, so
  the caret is on the call — or on the label — the reader wrote. A relation
  node's own origin is unchanged, so a reused query is still shared as one CTE:
  the source location is re-pointed only when a failure is reported.
- **A parameter used at more than one `??r` call site is fresh at each of
  them.** A helper whose only use of its parameter is as another helper's
  row-polymorphic argument infers a `??r` type; a second such use in the same
  body (`q => (two q) & leftJoin (h q) …`) used to fail with "`??r` (written
  twice) cannot unify", although the marker was never written. The fresh
  variable for a mention is now taken from the type the parameter was bound to,
  not from the bare variable.
- **A definition's signature can describe a rank-2 parameter.** `two : expr col
  ??r string -> … = (p : expr col ??r string) => …` and an alias of one now
  typecheck: a function's parameters are a binder position, so the signature's
  marker and the body's are one promise written twice. A bare parameter still
  does not become rank-2 from the signature alone, and the diagnostic now says
  which annotation joins them. A marker in a result position is still refused.
- **`??` diagnostics follow the marker's kind.** `??g` no longer reports "a
  column expression cannot have phase ??g" or the `??r` row sentence: a marker
  accepts only an index-free value (a literal, an expression built from
  literals, or another marker's parameter), and the message says which value it
  cannot take and which sigil means one index. A column passed to `??r` is
  reported at the argument rather than at a column read or a row equation.
- **A `?g` a stage body specialises names the phase to write.** A definition
  whose signature promises any phase but whose body wraps a `where`/`select`/
  `agg` used to fail as "expected col, found ?g"; the message now names the
  phase the body pins and the two edits (write it in the signature, or let the
  parameter annotation choose it).
- **A bare parameter in a projection field keeps the stage in the type.** `n = p
  => q => q & select { v = p }` is now `expr win ?a ?b -> query ?a -> query { v
  = ?b }` instead of `?a -> query ?b -> query ?c`, so the row and value are
  visible to a signature and to a reader.
- **A parameter reused at a second row is named in a row mismatch too.** The
  annotation advice `step_field` already gave for a missing column now also
  follows a row equation between two tables' rows, so
  `users & where (.name == pd)` joined against `orders & where (.status == pd)`
  names `pd` instead of only a column of the other table.

## 0.7.1 — 2026-12-11

- **sqlglot-rust is 0.13.2, and nested query blocks get the target's dialect in
  one pass.** The recursive `transform` proposed as
  [#64](https://github.com/protegrity/sql-glot-rust/pull/64) landed: derived
  tables, CTE bodies, set-operation branches and subqueries inside expressions
  are rewritten along with the outermost block, and a `CASE` around an `ILIKE`
  no longer hides it from the pass. The backend now calls `transform` once per
  statement instead of once per block; `block()` still walks the tree because
  it lowers the `CAGARA_*` intrinsics. One spelling moves with the pin:
  `listLength` on DuckDB says `LENGTH(xs)`, because sqlglot now maps `LEN` to
  `LENGTH` for the targets that are not T-SQL.
- **A `values` table can come from a data file.** `values (csv "ids.csv")` —
  also `json`, `toml` and `yaml` — reads the file at compile time and embeds
  its rows in the SQL, inferring the columns and types. CSV cells are text;
  the typed formats keep their scalars, with `null` as `nothing` and a
  `maybe` column when any row is absent. The path is relative to the writing
  file, and saving the file changes the query.
- **Editing an expression no longer breaks the definitions below it.** Adding
  or removing an expression shifts every later `ExprId`, and the editor kept
  unchanged definitions checked against the old numbering. After an edit, a
  query below it could report an internal error such as `` `group` was applied
  before it was given a value `` until the file was reopened. A kept definition
  is now reused only while its body still starts at the same id.

## 0.7.0 — 2026-12-09

- **Compilation runs on a documented 32 MiB stack everywhere.** Deep
  predicates and the large port in `res/icmidle` no longer abort a command,
  in any thread a command uses.
- **Parameters are typed at the use**, `(param "name" : t)`, with `--param`
  literal values or `--bind` placeholders for the host. A supplied value is
  checked against the declared type, and `cagara.toml` can carry a project's
  defaults.
- **`cagara build` compiles a tree**, emitting every root query as SQL or
  JSON (`--json` carries a `"version"` and each diagnostic's `kind`);
  `cagara doc` walks a directory and `cagara check` defaults to the working
  directory.
- **`requirePresent .email`** filters NULL and narrows the column to non-null;
  `lookupJoin` names the lookup form of `leftJoin`. A lambda parameter reused
  at a second row names itself in the missing-column error, with the
  annotations that fix it (`??r`/`??g` are now documented).
- **Diagnostics are more actionable:** an unreadable import names the resolved
  path, a `---` that trails a line of code is a warning, and an unknown column
  in a wide row names the nearest columns.
- **Fixes:** a constant-only `agg` key no longer emits an engine-rejecting
  `HAVING`, and two `offset`s whose sum overflows are no longer folded.
- **Dependencies** are current and the `url` advisory is cleared; the
  normalizer's value is boxed, so a deep pipeline costs less stack.
- **CI** runs the package-only engines nightly and a long fuzz sweep; release
  builds remain one LTO unit.

## 0.6.0 — 2026-12-07

- **`values` makes a table of literal rows**, lowered to portable `UNION ALL`
  (and the target's own table-valued `VALUES` where one exists).
- **`json` is a value type**, with `listToJson` and `jsonToList`; `list` and
  the list functions (`listMap`, `listFilter`, `listFlatMap`, `arrayAggBy`)
  reach Trino, Spark/Databricks, ClickHouse, BigQuery, ANSI, Materialize and
  RisingWave.
- **Dialects:** sqlglot-rust 0.13.1 and its 18 official dialects; the three
  hand-maintained tables of target spellings are gone. Local sweeps covered
  MariaDB, Trino, ClickHouse, Spark and SQL Server, and their findings are
  fixed (including T-SQL's `FORMAT`).
- **The kernel shrinks:** joins and set operations are one primitive with a
  kind tag, frames and grouping sets are data, `nothing` is a literal, `just`
  is a constructor, grouping and sort keys are data, and the templates fall
  from 48 to 6. `omit` of a query's last column no longer panics, and the join
  family's output row is correct. The prelude is split by topic, and
  `std.cagara` is gone.
- **CLI and editor fixes:** `--param` reports usage instead of corrupting a
  query, an unreadable directory fails `check`, a closed stream keeps the exit
  status, `--types` prints each diagnostic once, an unknown `--dialect` lists
  the targets, a document with a parse error is reported, and a late cancel
  does not cancel the next request. References, rename and workspace symbols
  see every open document, and creating a library clears its import error.
- **Correctness:** a column read no longer reorders a query, `weekOfYear` is
  the ISO week, a formatting-only specifier is refused, and incremental edits
  and the formatter no longer corrupt astral characters.
- **Toolchain:** Rust 1.100.1; diagnostic carets align under wide characters,
  `check` follows ignore files, and JSON output goes through `serde_json`.

## 0.5.1 — 2026-11-30

- **Dialect fixes:** `roundTo`/`logBase` on a float are `numeric` on
  PostgreSQL and Redshift, a `TRY_CAST` template is refused on SQLite, and
  sqlglot-rust is 0.11.4 (the workaround it supersedes is gone). The rustdoc
  job fails a broken link again.
- **Type rules tighten:** `coalesce` and `??` accept a nullable fallback,
  physical columns need concrete SQL types (including inside `list` and
  `maybe`), `mapValue "list"` builds singleton lists, decimal `avg` is exact
  on PostgreSQL and DuckDB, an integer literal widens to `decimal`, and a
  documented limit is reported as a limit rather than a defect.

## 0.5.0 — 2026-11-18

A minor bump because it renames things. The release's theme is that a program
means one thing: seven wrong answers are fixed, most of them silently
target-dependent, and a per-dialect capability table replaced the family tests.

- **Renames and migration:** `month`/`day`/`year` are `monthOfYear`/
  `dayOfMonth`/`yearOfDate`; comments are `--` and `{- … -}`; a type variable
  is `?a`, not a bare lowercase letter; a shared join column is
  `right_<name>`; `x == nothing` is `x IS NULL`. For comments, a line-anchored
  `sed` rewriting `#`, `##` and `#!` at line start; run it on a copy first.
- **The language grows:** `arrayAggBy`, `nullsFirst`, `lagBy`/`leadBy`,
  `between`/`ratio`/`percentOf`/`safeDiv`/`safeMod`, month and day names with
  their format specifiers, the date-difference family, `weekOfYear`, `toBool`,
  `tryBool`, `whereTrue`, decimal `abs`/`negate`, `crossJoin`, `markExists`,
  `listAt`, `range`, `chr`, `ascii`, the log family, Unicode identifiers, type
  ascription, `rename`, constant `limit`/`offset`, `catalog` declarations and
  the `range`/`groups` window frames.
- **Seven wrong answers are fixed:** a shared join column was unreachable,
  `x == nothing` was never true, `filtered`/`distinctAgg` vanished on
  `arrayAgg`, a zero divisor raised on one engine, `month`/`day`/`year` mixed
  bucket and field, a join predicate could not see a nullable key, and bare
  lowercase letters were type variables.
- **One answer per program:** SQLite's `formatTimestamp`, month/day names,
  PostgreSQL's padded names, `cbrt 0.0`, case-sensitive `like` and negative
  `left`/`right` are fixed, `lpad`/`rpad` are refused on SQLite, and a zero
  divisor is NULL everywhere. `fullJoin`, `rollup` and `cube` are emulated
  rather than refused, and set operations align by name.
- **Tooling:** `--types` no longer passes a file the erasure pass rejects, a
  `limit` followed by an `offset` warns, unsupported constructs are refused
  wherever they appear, diagnostics carry a kind, the editor knows the
  document's dialect, `fmt` formats `catalog`, and CI runs SQLite and DuckDB
  on every push under `cargo nextest`.

## 0.4.2 — 2026-11-16

- **`decimal p s` is a type:** exact fixed point with `toDecimal`/`tryDecimal`,
  one type for `+`/`-`/`*` and comparisons, `sum`/`avg` as
  `maybe (decimal 38 s)`, division refused, and a decimal cast refused on
  SQLite because its affinity would lose the precision.
- **The SQL gets smaller:** a join side no longer needs a derived table to
  compute a column that would be NULL anyway, and a `limit`/`offset` below a
  projection no longer forces a barrier.
- **Diagnostics get better:** names borrowed from another language point at
  this one's spelling, a swapped pair counts as one edit, an overload failure
  names its field, a stage given no argument says so, `& limit -1` explains
  its precedence, and a lowering refusal names its stage.
- **Prelude additions:** `listAt`; `position`, `ascii`, `chr`, `repeat`,
  `reverse`; `random` (not on SQLite); `exp`, `ln`, `log10`, `log2`,
  `logBase`, `cbrt`, `degrees`, `radians`; `monthsBetween` and the other
  date/time differences.
- **Editor:** signature help, workspace symbols, rename, folding ranges, the
  SQL lowering's refusals published as diagnostics, and the dialect/extra-args
  settings; the server asks for saves, applies a burst of edits, and no longer
  blocks its message loop.
- **Language:** `catalog` declarations, `range`/`groups` frames, set
  operations aligned by name, `markExists`, `rollup`/`cube`, two fixes to sort
  keys and projection, and `limit` followed by `offset` meaning what it says.
- **CI and dependencies:** `CAGARA_NO_ENGINES` makes the rust job skip
  explicitly, sqlglot-rust is 0.11.2, and `logos` is 0.16.1.

## 0.4.1 — 2026-11-13

- **A join whose inputs share a column name is a warning**, not an error. The
  merged row keeps the left value and the right one is reachable as
  `right_id`; this is the first diagnostic that does not fail the build, so
  severity is now part of the diagnostic (`check --json` reports it and exits
  0).
- **`<>` is the combining operator** for `string` and `maybe string`, rather
  than a second spelling of `++`.
- **Sort keys must say their direction** (`asc`/`desc`) and are checked where
  they are built.
- **Filtered aggregates are SQL's `FILTER (WHERE …)`**, and a filter after
  `agg` is `HAVING` rather than an outer `WHERE`.
- **`list` is a column type:** `arrayAgg`, list literals and `<>` combine
  lists, and `listLength`, `listContains` and `unnest` read them back.
- **An expression that reads no row is a value**, so `year currentDate` is an
  `int`; the eighteen hand-written value twins are gone.
- **Tooling:** code actions and inlay hints; the differential suite runs every
  case twice per engine and on PostgreSQL; the toolchain is pinned in
  `rust-toolchain.toml`.

## 0.4.0 — 2026-11-12

The first release with a recorded section, so it also carries 0.3.x work that
was never noted.

- **The prelude is `core.cagara` and `std.cagara`** (208 definitions over 143
  names), documented definition by definition, and `cagara doc --prelude`
  prints it in that order.
- **Stage shorthands return as one-line wrappers** (`&?`, `&=`, `&+`, `&*`,
  `&.`, `&-`, the set operations and the joins), so each inherits its stage's
  signatures, phases and SQL instead of being a second implementation.
- **Functions gain value forms**, aggregates become values with `filtered`,
  `distinctAgg` and `over`, `where` accepts a `maybe bool`, and joins drop the
  `take` record.
- **The language gains** `nothing`/`just`, lexical `let`, nullable aggregate
  helpers, filtered aggregate helpers, the math helpers, language-width
  `toInt`/`toFloat` casts, an empty `inList` as a constant, a leading BOM and
  an optional top-level `;`; recursion is rejected and `main` must be a query.
- **The checker explains itself:** unknown type names, overloads with the same
  arity, `no overload matches` with one line per candidate, and `partition`
  keys that are row expressions.
- **The tool chain:** `cagara check --json`, `--param`, the formatter's layout
  for `let`, `case` and long applications, and the README example compiled in
  CI.
- **The editor and language server:** incremental sync, per-definition
  checking, scoped recompilation, in-place reloads, column completion without
  rebuilding, hover for a column's documentation, format-on-save, one bundled
  extension file, the SQL preview, and the server's build identity.
- **Fixes:** six dialect-dependent wrong numeric answers, stale documented
  claims, and a long list of incremental-edit and diagnostics defects.
