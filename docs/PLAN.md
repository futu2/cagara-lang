# Development plan

The production query path is the compile-time normalizer and the relational
arena. The compiler architecture and its invariants are documented in
[`ARCHITECTURE.md`](ARCHITECTURE.md); [`CORE.md`](CORE.md) covers the typed core
and the normalizer. This page is the current roadmap: [what is true
now](#current-boundaries), [what is open](#what-is-open), and what the tests are
for. Finished work is not recorded here; the changelog and the git history are its
record.

## Current boundaries

- The compile-time normalizer and relational arena are the only production query
  path. The former typed lowering adapter and its route differential have been
  removed after the corpus reached agreement.
- A join chained on the left (`a & innerJoin b … & innerJoin c …`, which is what
  a pipeline writes) lowers to one `FROM` chain, with no derived table. A join
  *nested on the right* (`a & innerJoin (b & innerJoin c …) …`) puts its right
  input behind a derived table. That is a limit of the AST, not of SQL: sqlglot's
  `TableSource` has `Table`, `Subquery`, `TableFunction`, `Lateral`, `Unnest` and
  nothing for a parenthesized join, so `a JOIN (b JOIN c ON …) ON …` cannot be
  built. DuckDB and PostgreSQL *do* accept that form (measured), so the derived
  table is a workaround for the AST rather than a portability requirement — and it
  is correct SQL either way. Lifting it means an AST node for a nested join, which
  is sqlglot's to add.
- A filter after an aggregate is `HAVING` — it replaced the earlier rule, which
  wrapped the aggregate's filter in a derived table and put the predicate in an
  outer `WHERE`. A filter over a window is `QUALIFY`
  where the target has the clause (DuckDB, Snowflake, BigQuery) and a
  derived table elsewhere; a filter over a `limit` always wraps, because paging
  decides *which rows* the stage returns and the filter has to see the result. A
  filter over a bare `distinct` does not wrap: deduping whole rows and filtering on them commute, since two identical rows
  agree on every predicate, so it goes inside the `SELECT DISTINCT`. (A stage that
  has *both* an aggregate and a `distinct` still wraps — the aggregate is what
  blocks it, not the dedupe.)
- Aggregates are values, modified by three combinators (`filtered`,
  `distinctAgg`, `over`). `filtered p a` is written as a first-class
  `FILTER (WHERE …)` clause where the target has one (PostgreSQL, DuckDB, SQLite,
  Trino, Snowflake) and as `SUM(CASE WHEN p THEN x END)` where it does not (MySQL,
  T-SQL, BigQuery, Spark) — the IR carries the predicate and `dialect.rs` picks the
  spelling. `distinctAgg` is `SUM(DISTINCT x)` everywhere.
- A type variable is written with a `?` (`id : ?a -> ?a`); a bare name in a type
  position must be a constructor the language has, and a near miss is reported
  with a "did you mean". An explicit binder for type variables would let a
  one-letter typo be reported too, and is a language change rather than a check.
- Parameters are typed at the use: `(param "name" : t)` is a value the run
  supplies. A literal-mode compile substitutes the value from `--param
  name=value`, so the statement is finished; `--bind` emits the target's
  placeholder instead and reports the parameter list (name, type, placeholder).
  A placeholder carries its number or name — `$1`, `?1`, `:1`, `@p1` — so a
  target whose only spelling is positional `?` refuses `--bind` rather than
  renumbering silently, and `--bind` refuses `--optimize` because the optimizer
  may remove or move a placeholder. A literal can spell `int`, `float`, `bool`,
  `string`, `date` and `timestamp`; `list`, `json`, `maybe` and `decimal` are
  available under `--bind` only. The `$1`…`$n` in a `sql "…"` template are still
  the template's own arguments, substituted during lowering, not host
  parameters.
- SQL optimization remains opt-in (`--optimize`) and runs after Cagara lowering, on
  the statement. The SQLite/DuckDB differential (`engines_agree`) runs every shared
  case through both settings, so an optimization that changes an answer is a wrong
  row rather than a surprise in production.
- Execution evidence is layered, and the `VERIFIED` table in
  `crates/cagara-sql/tests/engines.rs` is the executable statement of which is
  which: SQLite, DuckDB, PostgreSQL (PGlite), Trino and MariaDB run the shared
  cases on a real engine; T-SQL, BigQuery, Snowflake and ANSI are translated to
  DuckDB by Python's sqlglot; the rest are text-only spellings. The emulation is a
  second opinion, not a server — it cannot reject a spelling the target rejects and
  cannot judge a type — and [`ENGINE-TESTS.md`](ENGINE-TESTS.md) says how to run
  each one.

## Lists

`list a` is a value type: `arrayAgg` builds one, `[1, 2]` is one, and `<>` concatenates two. The
spelling is the target's — `ARRAY[…]`/`ARRAY_AGG`/`||` on PostgreSQL, `list_value`/`list`/
`list_concat` on DuckDB, `array`/`collect_list`/`size` on Spark, `array`/`groupArray`/`length` on
ClickHouse, `ARRAY[…]`/`array_agg`/`cardinality` on Trino, and `[…]`/`ARRAY_AGG`/`ARRAY_LENGTH`
on BigQuery — and a dialect with no array type refuses the query instead of writing JSON text,
which would change the type silently. A list can be built (`[1, 2]`, `arrayAgg`), combined (`<>`), measured and searched (`listLength`,
`listContains`), compared as a value (`==`, `!=`, `<` — the generic comparisons take `a` on both
sides and a `list a` is an `a`; measured on DuckDB and PostgreSQL, which compare arrays
element-wise) and unpacked (`unnest`). `json` is an opaque value type, and
`listToJson`/`jsonToList` are the JSON-facing pair: the first builds a JSON array,
the second reads an array back as `maybe (list json)` (`nothing` when the value is
not an array). PostgreSQL, DuckDB, Trino, BigQuery, Materialize and RisingWave
lower both in the backend (Materialize and RisingWave are Community dialects in
`sqlglot-rust`, so `--dialect` does not expose them; SQL-DIALECTS.md lists the
eighteen selectable targets); Spark/Databricks and ClickHouse can build a JSON value but cannot read
it back as a nullable array of JSON values, so `jsonToList` refuses there; ANSI
has no JSON value and refuses both.

**`listMap` and `listFilter` are built.** A Cagara lambda is a compile-time value,
so the normalizer applies it to a **symbolic element** — a name with the element's
type, not a column — and the backend binds that name in a real scope. The body may
read the enclosing row, which is what makes `x => x * .factor` a closure rather
than a string substitution, and the binder's name is chosen against the body's own
column list so an outer column cannot be shadowed.

| target | `listMap f xs` (the body `f` with the element called `x`) |
|---|---|
| DuckDB | `list_transform(xs, lambda x: f[x])` |
| Trino, Spark | `transform(xs, x -> f[x])` |
| ClickHouse | `arrayMap(x -> f[x], xs)` |
| PostgreSQL | `COALESCE((SELECT array_agg(f[x] ORDER BY i) FROM generate_subscripts(xs, 1) AS i), '{}')` |
| BigQuery | `ARRAY(SELECT f[x] FROM UNNEST(xs) AS x)` |
| ANSI | `COALESCE((SELECT ARRAY_AGG(f[x] ORDER BY i) FROM UNNEST(xs) WITH ORDINALITY AS u(x, i)), ARRAY[])` |
| Materialize, RisingWave | `COALESCE((SELECT ARRAY_AGG(f[x] ORDER BY i) FROM UNNEST(xs) WITH ORDINALITY AS u(x, i)), '{}')` |
| every other target | refused: no `list` type, as before |

`f[x]` means "the checked body with the symbolic element `x`". PostgreSQL has no
lambda, so it reads the element through the list's index; `generate_subscripts`
keeps the result in order, which a bare `unnest` does not promise, and `array_agg`
returns NULL on an empty list, so `'{}'` is the other branch. ANSI has no lambda
either, but it has standard `UNNEST ... WITH ORDINALITY`: the element is a column
of the nested table, the ordinality is the order, and `ARRAY[]` is the empty
branch. `listFilter` is the same lowering with a `bool` body. A list produced by an aggregate in the *same*
stage is refused: the aggregate is not a column yet, and the lambda cannot read it
there; an `agg` followed by a stage that maps the resulting column is the spelling.
`listFlatMap` followed: the function returns a `list ?b` and the target's native
flatten concatenates the packets, so no second quantified expression is needed.
PostgreSQL spells it with ordered `UNNEST ... WITH ORDINALITY` and `array_agg`;
ANSI uses the same two ordinalities in standard spelling (outer list order, then
each returned list's order); BigQuery, which has no lambda either, expands the
body with a second correlated `UNNEST` inside `ARRAY(SELECT …)`.

`unnest` is lowered on every list target. The Trino spelling is
`CROSS JOIN UNNEST(xs) AS t(value)`, which sqlglot cannot build past the table
alias, so the lowerer emits a marker and `finalize` adds the column list;
ClickHouse's `ARRAY JOIN xs AS value` and Spark's `LATERAL VIEW explode(xs) t AS
value` are different clauses, so their markers are rewritten there instead.
Spark's clause is not a join, so a `generator` flag makes a later join wrap the
stage. ClickHouse sorts a collected tuple with `arraySort` when every key is
ascending and with `arrayReverseSort` when every key is descending (the key gains
an `isNotNull` flag so the reverse keeps NULLs last). A mixed `asc`/`desc` list
cannot be one sort, so each key's distinct values are sorted and every element is
given its position there — negated for `desc` — and one `arraySort` over the rank
tuples orders all keys at once, with NULLs last. Spark/Databricks collect structs
and sort them with `array_sort` and a comparator, so they take any mix directly.
BigQuery's `ARRAY_AGG` ordering has no `NULLS LAST` and defaults to NULLS FIRST
ascending, so an ascending key gains a leading `key IS NULL` key there.
The unordered `arrayAgg`, `distinctAgg` and `filtered` work everywhere the type
does (`collect_set`, `groupArray(DISTINCT)`, or a `CASE` that drops NULLs,
respectively).

## Literal tables

`values [{ id = 1 }, { id = 2 }]` is a query source whose rows are written out. The
row is the records' row — a list of records must agree on names and types, and the
annotation is optional — and every field is constant. `toDate`, `toDecimal`,
`nothing` and `just` still build a typed literal; a column reference, aggregate or
window is refused where the query is compiled, so a values row cannot accidentally
depend on the input.

There is no new syntax and no new checker rule: `values` is one kernel primitive
(`__values`) whose signature is `list (row (mapValue (expr ?g ?z) ?r)) -> query ?r`.
The arena turns the records into `Rel::Values`, and the backend lowers it to one
`SELECT` per row joined by `UNION ALL`, because ANSI has no table-valued `VALUES`
constructor every target reads. An empty list takes its columns from the
annotation and lowers to one all-NULL row with `WHERE 1 = 0`; a `nothing` column is
cast to its declared type so the SQL column is not untyped. Trino/Presto/Athena,
PostgreSQL and DuckDB get the target's table-valued `VALUES` constructor; the rest
get `UNION ALL` of one-row `SELECT`s. The result is an ordinary relation: it
fuses, joins, aggregates, and shares a CTE like any other.

## Decimal arithmetic

`decimal p s` is one type everywhere. `+`, `-` and `*` take two operands of the
same `(p,s)` and return it; a comparison needs the same type on both sides, and a
different `(p,s)` is a compile error whose message names both parameters and says
`toDecimal` is how a value moves. There is no widening coercion and no mixed
comparison. The declared width is the promise: `+`/`-`/`*` keep the operand type
rather than widening the way SQL does, because a *computed* result type cannot be
stated as a signature without type-level arithmetic. A product's scale is the
engine's, so `toDecimal p s` is how a value comes back to the declared one.
Division is refused, because PostgreSQL keeps a decimal quotient exact and DuckDB
promotes it to `DOUBLE`: no same-type rule holds on both targets. Numeric literals
lift to the `(p,s)` their context demands; columns and expressions never lift. A
scale of zero is a whole number of units and is allowed: `1 ≤ p ≤ 38` and
`0 ≤ s ≤ p`. `sum`/`avg` are signatures, not rules: `sum : expr r (decimal p s) ->
agg (expr r (maybe (decimal 38 s)))`, because the width is a constant in the
portable family.

For a decimal input, `avg` returns `maybe (decimal 38 s)` without rounding.
It skips NULLs; an empty/all-NULL input returns NULL. If the mean has a fraction
of a minor unit, the database reports an arithmetic error. To request more
fractional digits, widen the input scale explicitly before aggregating. The
PostgreSQL and DuckDB lowerings use exact sums, counts and integer division;
other dialects are refused rather than using a floating-point `AVG`. Intermediate
overflow is an arithmetic error too.

The same-type rule is a real limitation, not a formality: a sum can outgrow its
operand type, and `a_decimal_sum_outgrows_its_operand_type` pins the engine
behaviour that makes it one. Widening was attempted and reverted: the engines
disagree on a product's scale (DuckDB caps a literal product at 18 digits, Trino
does not), and a computed precision does not reduce in the checker's recorded row
type before a later stage reads it. Nothing is scheduled.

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

Decimal widening is closed: it was attempted and reverted, and
[Decimal arithmetic](#decimal-arithmetic) says what ships and why the same-type
rule stands.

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
