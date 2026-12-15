# Development plan

The production query path is the compile-time normalizer and the relational
arena. The compiler architecture and its invariants are documented in
[`ARCHITECTURE.md`](ARCHITECTURE.md); [`CORE.md`](CORE.md) covers the typed core
and the normalizer. This page is the current roadmap: [what is true
now](#current-boundaries), [what is open](#what-is-open), and what the tests are
for. Finished work is not recorded here; the changelog and the git history are its
record.

## Current boundaries

- The compile-time normalizer and relational arena are the only production query path.
- A join chained on the left lowers to one `FROM` chain. A join *nested on the right*
  (`a & innerJoin (b & innerJoin c …) …`) puts its right input behind a derived table:
  sqlglot's `TableSource` has no node for a parenthesized join, so the derived table is
  an AST workaround, not a portability requirement. Lifting it needs a sqlglot node.
- A filter after an aggregate is `HAVING`; a filter over a window is `QUALIFY` where
  the target has it (DuckDB, Snowflake, BigQuery) and a derived table elsewhere; a
  filter over a `limit` wraps. A filter over a bare `distinct` stays inside the
  `SELECT DISTINCT` because the two commute.
- Aggregates are values modified by `filtered`, `distinctAgg` and `over`. A filtered
  aggregate uses `FILTER (WHERE …)` where the target has it and a portable `CASE`
  spelling where it does not; the capability table in `cagara-sql/src/dialect.rs`
  decides which.
- A type variable is written with a `?` (`id : ?a -> ?a`); a bare name in a type
  position must be a constructor the language has. An explicit binder for type
  parameters is a language change, not a checker tweak.
- Parameters are typed at the use: `(param "name" : t)`. A literal-mode compile
  substitutes `--param name=value`; `--bind` emits the target's placeholders and
  reports the parameter list. A target whose only placeholder is positional `?`
  refuses `--bind`, and `--bind` cannot combine with `--optimize` because the
  optimizer may move or remove a placeholder. The `$1`…`$n` in a `sql "…"` template
  are the template's own arguments, not host parameters.
- SQL optimization is opt-in (`--optimize`) and runs after Cagara lowering, on the
  finished statement. The SQLite/DuckDB differential runs both settings.
- Execution evidence is layered, and the `VERIFIED` table in
  `crates/cagara-sql/tests/engines.rs` is the executable statement of which is which:
  SQLite, DuckDB, PostgreSQL (PGlite), Trino and MariaDB run the shared cases on real
  engines; T-SQL, BigQuery, Snowflake and ANSI are translated to DuckDB by Python's
  sqlglot; the rest are text-only spellings. The emulation is a second opinion, not a
  server, and [`ENGINE-TESTS.md`](ENGINE-TESTS.md) says how to run each engine.

## Language surface

The exact behavior of lists and JSON is in [`CAGARA.md`](../CAGARA.md) §4.7, literal
tables and data files in §5.1.1–5.1.2, and decimal arithmetic in §3.2; those sections
are the reference and are not copied here. Two boundaries worth repeating for
maintainers:

- `listMap` / `listFilter` / `listFlatMap` and `unnest` lower per target; a target
  without a list type refuses the construct rather than changing its type silently.
  The per-target spellings and their verification levels are in
  [`SQL-DIALECTS.md`](SQL-DIALECTS.md).
- Decimal arithmetic is same-type (`decimal p s` with `decimal p s`). Division is
  refused because the engines disagree on rounding; `sum`/`avg` return
  `decimal 38 s`. Widening was attempted and reverted.

## What is open

One item is work still to be done.

**A real SQL Server, and accounts for BigQuery and Snowflake.** Five engines run
the shared cases (SQLite, DuckDB, PostgreSQL through PGlite, Trino, MariaDB);
T-SQL, BigQuery, Snowflake and ANSI are executed only through a translation to
DuckDB, which is a second opinion rather than a server. A SQL Server is the
highest-value next engine, because boolean handling and paging differ from
everything else there and the emulation cannot judge a type; there is no
self-contained archive, and BigQuery and Snowflake need a cloud account. This is
infrastructure, not language work, and it is the highest-value item. The gap is
not hypothetical: `countOf` on a nullable column was wrong for a whole release and
no text check could see it, and the semi-join `NULLS LAST` bug was found by the
text checks only after it had reached MySQL and T-SQL.

Everything else that is open is a *boundary*, not a task, and is listed with what
it would take:

- a nested right-hand join without a derived table — an AST node for a nested join,
  which is sqlglot's to add ([Current boundaries](#current-boundaries));
- an explicit binder for type parameters, so a one-letter typo is reportable
  ([Current boundaries](#current-boundaries)).

Decimal widening is closed: it was attempted and reverted; see
[Language surface](#language-surface).

What is *not* planned, and why: replacing sqlglot (it is a parser/transpiler and
the crate does not parse; the two weaknesses found — a dialect-agnostic parser and
no parenthesized-join node — are local and covered), and adding an execution path
(sqlx is an orthogonal layer; a compiler that runs queries needs a database to
build against, which is the opposite of what this is).

## Maintenance

What the next reader needs to know before changing something, in the order the
questions come up.

**Where to put a change.** [`ARCHITECTURE.md`](ARCHITECTURE.md) has the crate table
and the two rules that keep it true: a dialect rule goes in `cagara-sql/src/dialect.rs`,
and a rule that needs to look at two stages at once goes in `rewrite.rs`. Everything
else in the backend is one node against the stage built so far.

**The three big files are big for a reason, and it is the same reason.**
`check/infer.rs` is one `impl Checker` with five marked sections — definitions and
schemes, inference, coercions at expectations, primitives, deferred constraints —
and they share the trail, the variable store and the pending-constraint list, so
splitting them would mean handing a dozen fields across a module boundary on every
call. The sections are the seams; a new one is a new marker, not a new file.
`check/tests.rs` and `cagara-sql/src/tests.rs` are test bodies, which have no reason
to be anywhere else.

**Adding a language construct** is four steps, and the architecture doc lists them:
a checker fact, a normalizer reduction, an arena constructor (or a payload rule), and
a regression that covers the erased `Rel` *and* its source origins. A construct that
skips one of those compiles and then misbehaves in a way no test is looking for.

**Adding a backend rule** is two steps: a `Rel -> Rel` rule in `rewrite.rs` (if it
needs a pair), or a `Fuse`/`needs_barrier` answer in `stage.rs` (if it is one node
against a stage) — and then a case in `engines.rs`, because a lowering bug is a wrong
row and only an engine can see it. The differential suite is the only thing standing
between a "harmless" reordering and silently different results.

**What the tests are for**, so a failure points somewhere:

| suite | catches |
|---|---|
| `cagara-hir` unit tests | a checker rule, a message, a suggestion |
| `cagara-sql/src/tests.rs` | the SQL a query lowers to, per dialect |
| `cagara-hir/tests/pipeline_golden.rs` | the erased `Rel`, fault class and diagnostics of every program in the repository, as a snapshot (`UPDATE_SNAPSHOTS=1` to update) |
| `cagara-sql/tests/corpus.rs` (cases in `cagara-hir/tests/corpus`) | the accepted/type/SQL snapshot of the shipped examples (`CAGARA_BLESS=1` to update) |
| `cagara-sql/tests/engines.rs` | wrong *rows* on real SQLite, DuckDB, PostgreSQL (PGlite), Trino and MariaDB; the SQLite/DuckDB differential runs both optimizer settings |
| `cagara-sql/tests/fuzz.rs` | a crash, a panic, or non-determinism over generated programs |
| `cagara-cli/tests/doc*.rs` | the prelude's documentation, and that the manual's code blocks compile |
| `cagara-cli/tests/build.rs` | the artifacts `cagara build` produces, their JSON document, and that a stem collision writes nothing |
| `cagara-cli/tests/config.rs` | `cagara.toml` discovery and precedence, and that a broken manifest fails the commands that read it |
| `cagara-sql/tests/perf.rs` | a lowering or checking regression in time |

**A recorded expectation is not a derivation.** The differential suite asserted a
wrong row order for a whole round because the expectation had been recorded from the
engine's output instead of reasoned from the query — and so it could not catch the bug
it was recorded from. When adding a case, work out the answer from the data and write
the reasoning in the comment beside it.
