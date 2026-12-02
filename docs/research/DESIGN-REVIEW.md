# Cagara design review and improvement proposals

> Subject of review: Cagara 0.3.2 (repository `af11149`, release binary `target/release/cagara`)
> Review date: 2026-11-06
> Method: 5 parallel review dimensions (surface syntax / type system / tooling / SQL backend / comparative research)
> + the author's real project `res/icmidle` (733 `.cagara` files, 6.52M lines, 93,910 tables)
> + the author's own `res/icmidle/CAGARA-BUGS.md`
> Raw evidence: `.cagara-review/01-surface.md`, `02-types.md`, `03-tooling.md`,
> `04-backend.md`, `05-comparison.md` (3,169 lines in total, with a reproducible command and the original error for every item)

---

## 0. Conclusion

### 0.1 The verdict first

Cagara's **core engineering is clearly above the words "crudely designed"**: typed queries, explicit
nullability, phase constraints, row types threaded through the pipeline, compile-time rejection of
ungrouped fields, Origin retained, diagnostics that give the available columns and the fix, `fmt`
idempotent and with a shape check, `doc` generated from inferred signatures, `cargo test --workspace`
fully green, and a performance document with benchmarks for 1M tables / incremental compilation.
These are rare among comparable "SQL generators".

The real problem is not "sloppy implementation" but **three misalignments**:

1. **The surface language is designed to Haskell taste, while the target users look more like SQL /
   analytics users.** subject-last, `&`, `$`, `>>>`, `<>` for concatenation, `.<x`/`.>x`, symbolic
   shorthands, fixed-length key lists… This is a self-consistent functional dialect, but it shifts the
   learning cost onto "the person who writes reports every day"; and the same thing has two spellings
   (named stages and symbols).
2. **There is a gap between what the type system proves and what SQL actually guarantees.**
   Division/modulo are treated as total functions (in SQL they are partial, and they also overflow),
   `toDecimal` only changes the SQL-side CAST while the language type stays `float`, "the dialect can
   generate it" is taken for "it can run", and sort keys are forced non-null, so the `NULLS LAST`
   mechanism spins idle.
3. **It is a compiler, not an everyday tool.**
   Table schemas come from an external Python script generated from `tables.jsonl`; there is no
   project manifest / directory-level `check` / machine-readable output / persistent cache / execution
   loop; the LSP publishes diagnostics for the root file only
   (`crates/cagara-lsp/src/analysis.rs:30`), so a real project gets "editor all green, CI red"; a
   9.4 MB single module makes one CLI compile ≈1.35 s / 236 MB.

### 0.2 The six most dangerous silent errors (not "ugly", but "wrong numbers")

| # | Problem | Current state |
|---|---|---|
| 1 | a same-named join column silently "keeps the left" | the right table's same-named column is **permanently unreachable**, with no warning, and `--types` does not show it either [Superseded: a colliding join column is now kept and renamed `right_<name>`, so both sides stay readable. See EFFECT-SYSTEM.md §7.1.] |
| 2 | `limit` followed by `offset` | always returns 0 rows; the official examples in `docs/LEARN.md:696` and `CAGARA.md` §5.5 are themselves wrong |
| 3 | nullable join key | the natural spelling reports `kind mismatch`; the only workable spelling, `coalesce 0`, **mismatches** real rows whose key is 0 |
| 4 | unknown type name | `amount = decimal` silently becomes a free type variable; the same column can be read as `int`/`string`/`float` by three definitions and all pass |
| 5 | `/`, `%`, integer `+` | the type says `int`; measured on SQLite, division by zero yields `NULL` and `INT64_MAX+1` overflows to `REAL` |
| 6 | unverified dialects | `--dialect oracle` generates `DATE_TRUNC(...)` (Oracle has no such function), `--dialect hive` generates a bare `OFFSET`, and the CLI warns about nothing |

### 0.3 The recommended overall direction

**Keep the core (HM + row types + nullability + phase + arena), converge the surface (leave only one
named-stage spelling), fill in the workflow (schema source, project commands, execution loop), turn
every silent error into a compile error, and then upgrade the `sql` backend from "generating strings"
to "a target with structured errors and dialect gradings".** Below, the ordering is "wrong numbers →
daily friction → expressiveness → tooling → architecture", and every item gives the evidence, the fix
and the cost (S ≈ hours, M ≈ days, L ≈ weeks).

---

## 1. First, draw the line: these designs are worth keeping; do not touch them for the sake of "concision"

| Design | Why it is worth keeping |
|---|---|
| `&` pipeline + query as a value | nameable, composable, unit-testable; closer to a human reading order than nested SQL clauses; an incident can be located at the definition boundary |
| a stage is a function (subject-last) | this is why `where (.x > 1)` can become a reusable function and why `&` works; do not change it into "keyword + special syntax", or the prelude could not be written in Cagara |
| `maybe` non-null by default + field-level nullability | a direct answer to SQL's three-valued logic; after a left join, "which columns may be NULL" is in the type rather than in memory |
| the phase system (aggregates/windows do not nest; predicates are non-null) | turns a whole class of runtime errors into compile-time errors; this is Cagara's most distinctive value |
| row types threaded through + compile-time rejection of ungrouped fields | the most common reporting errors (a missing `GROUP BY`, a misspelt column) do not exist here |
| `sql` templates must carry a signature | the escape hatch has a typed boundary, so the prelude can be written entirely in Cagara; far safer than "concatenating arbitrary strings" |
| diagnostics give `available:`/fixes, `fmt` is idempotent, `doc` comes from the signature | already mid-to-upper level among open-source languages; this is the basis of real usability |
| typed core → arena → erase → SQL layering, with `Origin` retained | semantics decoupled from the backend; incremental/editor/multi-dialect work all reuse it; **do not rewrite** |

In one sentence: **most of the complexity is spent where it matters; what should be cut is the
"second spelling" and the un-productised periphery, not the type system itself.**

---

## 2. P0: it goes wrong silently, and should be fixed as a bug (not treated as a "design trade-off")

### P0-1 a same-named join column silently drops the right-hand column

Current state (measured, three-table join, both `users` and `merchants` have `name`):

```cagara
main =
  orders
  & innerJoin users (.<user_id == .>id)
  & innerJoin merchants (.<merchant_id == .>id)
  & select { .id, name = .name, .amount }
```

Generates:

```sql
SELECT t1.id, t2.name, t1.amount
FROM public.orders AS t1
INNER JOIN public.users    AS t2 ON t1.user_id = t2.id
INNER JOIN public.merchants AS t3 ON t1.merchant_id = t3.id;
```

`t3` takes part in the join, but not one `t3.name` column reaches the SELECT; `--types` shows only one
`name = string`. Asking for the right side explicitly is refused (`.<x`/`.>x` may appear only in the
join predicate), so **the right-hand column is unreachable at the language level**. This is the class
of problem most likely to produce "the numbers are wrong and you do not know it". [Superseded: a
colliding join column is now kept and renamed `right_<name>` by `rules::join_columns`, so both sides
stay readable. See EFFECT-SYSTEM.md §7.1.]

**Fixes (two layers):**

1. **Short term (S)**: a same-named column in the join output → compile error, with two fixes in the
   message:
   ```text
   error: join outputs two columns named `name`: one from `users`, one from `merchants`.
     rename before joining:  & select { user_name = .name, ... } & innerJoin ...
     or keep both:           users.name / merchants.name
   ```
   At least make the silence explicit.
2. **Medium term (L)**: remodel the join as "alias × namespace × cardinality × explicit flattening":
   ```cagara
   from orders as o
   |> join users as u on o.user_id == u.id
   |> join merchants as m on o.merchant_id == m.id
   |> select { o.id, u.name, m.name, o.amount }
   ```
   `m.name`/`u.name` are different names, so the conflict disappears; when a single flat row is
   wanted, an explicit `select { ... }` flattens it. Compare Malloy's `join_one`/`join_many` +
   namespaces, and PRQL's `p = positions` + `this/that`. This is a breaking change, but it is
   "cheapest to do now".

### P0-2 the pipeline semantics of `limit`/`offset` ≠ SQL semantics, and the documentation examples are wrong

Current state:

```cagara
page2 = orders & order [asc .id] & limit 20 & offset 20   # docs/LEARN.md:696
```

The actual semantics is "take 20 rows first, then skip 20" = **0 rows**; the generated SQL is

```sql
SELECT ... FROM (SELECT ... ORDER BY id LIMIT 20) AS t1
ORDER BY id OFFSET 20;
```

An SQL user reads `LIMIT 20 OFFSET 20` as "skip 20, take 20" = 20 rows. `CAGARA.md` §5.5's example
(`limit 20 & offset 40`) is likewise always empty. This is a trap at **both the documentation level
and the language level**.

**Fixes:**

1. **Immediately (S)**: change the two documentation examples to `offset 20 & limit 20`; and add a
   conspicuous warning: "stages run in order; a `limit` in front truncates the source of the `offset`".
2. **Short term (S)**: diagnose "`limit` immediately followed by `offset`":
   `offset after limit is almost always a mistake; write offset then limit, or use page`.
3. **Medium term (S–M)**: add a single `page { size = 20, offset = 20 }` stage (or `take 20 skip 20`,
   with `skip` acting on rows first), fusing the two stages into one Rel node, so the SQL is directly
   `LIMIT 20 OFFSET 20`. While there, also fix the current redundant shape with "an inner and an
   outer ORDER BY".

### P0-3 nullable join key: the natural spelling errors, and the only workable spelling is wrong

Three levels of left join, where the second level's key is a nullable column of the first level's
outer join:

```cagara
t1 = a & leftJoin b (.<id == .>aid)       # aid becomes maybe int
main = t1 & leftJoin c (.<aid == .>bid)
```

Reports:

```text
error: left join input: field `aid`: expected a non-null value, found a `maybe`;
       use `x ?? default` ...
```

Written as the hint suggests, `.<aid ?? 0 == .>bid`, the SQL is:

```sql
LEFT JOIN s.c AS t3 ON COALESCE(t2.aid, 0) = t3.bid
```

This matches real rows with `bid = 0` to the NULL-extended row, **silently producing a wrong result**.
The correct semantics is SQL's own: `NULL = anything` does not match, i.e. `ON t2.aid = t3.bid` is
already right. The type system should not treat the `=` of a join predicate as an ordinary
expression `==`.

**Fixes (S–M, high payoff):**

1. the join predicate's `==` should allow `maybe` operands, generate a plain `=` and say in the
   documentation that "NULL never matches (SQL semantics)"; when NULL=NULL semantics is wanted, use
   `eqMaybe` explicitly.
2. keep the non-null requirement for the ordinary expression `==` (that is right).
3. in the error message give the two hints — `eqMaybe` and "join keys compare with SQL semantics" —
   instead of always suggesting `coalesce` (suggesting `coalesce` on a join key is itself wrong).

### P0-4 an unknown type name silently becomes a free type variable

```cagara
orders : query { amount = decimal } = table "public" "orders"   # 0 is an error
```

`decimal` is not in `CONS`, so `crates/cagara-hir/src/check/infer.rs` `rigid()`s it, and it becomes
"a free variable re-instantiated at every use". Consequences: `--types` prints `amount = decimal`
verbatim; the same column can be read as `int`/`string`/`float` by three definitions and all pass
(`upper .amount` emits `UPPER(amount)`). Because the table signature is the only schema source and
there is no introspection check, this kind of typo **always reaches runtime**. `docs/PLAN.md` already
lists it as a boundary that "needs a language change", but its harm is worth handling early.

**Fixes:**

1. **Short term (S)**: an undefined type name in a signature → compile error, with `did you mean int /
   float / string / bool / date / timestamp / decimal?` and the list of known types. Single-letter or
   `a`–`z` legal type variables pass on their own (following the existing convention); everything else
   must error.
2. **Medium term (M)**: explicit `forall a.` binding, or allow only an agreed set of variable namings;
   at the same time give `symbol k`/`valueLabel w` a visible explanation so they do not leak into user
   signatures.

### P0-5 division/modulo/overflow: the type system lies about SQL semantics

```cagara
main = t & select { d = .a / .b, m = .a % .b }   # d : int
```

Measured on SQLite: `7/0` → `NULL`, `7%0` → `NULL`, `INT64_MAX+1` → `9.22e18` (REAL). The T-SQL
version also generates `a / NULLIF(b, 0)`, actively turning division by zero into NULL; Postgres
errors instead. The type system says `int`, so a later `where (.d > 0)` silently drops rows, and it
cannot be `coalesce`d (it is not `maybe`).

**Fixes (S–M):**

1. make the result of `/`, `%` be `maybe int` (or distinguish `div`/`mod` in the type explicitly), and
   have the backend generate `NULLIF(b, 0)` uniformly, so "division by zero" becomes an explicitly
   handleable value; `float` division likewise needs a dialect-consistent policy (PG errors vs MySQL
   NULL/Inf).
2. provide `divUnsafe` / `modUnsafe` for the hot path where "non-zero is certain", and write the risk
   down in the documentation.
3. add cases for division by zero, negative zero, `INT64_MAX+1`, `abs(INT_MIN)` and so on to
   `engines.rs`; at present the live-engine tests cover only SQLite/DuckDB, and the optimize path has
   0 coverage.
4. integer overflow cannot be fully expressed in the type; at least do not promise in the
   documentation that "`int` is exact", and mark each engine's behaviour in the dialect matrix. If
   Postgres/MySQL are among the targets, overflow is an error there, and the silent-error risk comes
   mainly from SQLite, which engine tests can lock down.

### P0-6 the LSP and the CLI disagree about diagnostics

`crates/cagara-lsp/src/analysis.rs:30` keeps only the root file's diagnostics:

```rust
for d in compilation_diagnostics.iter().filter(|d| d.path == root) {
```

Measured: `schema_bad.cagara`, imported by `proj/sub/q2.cagara`, has an error; the CLI `exit 1`s and
prints `schema_bad.cagara:2:5: error: unknown name 'nope'`; when the same project opens `q2.cagara`
in the LSP, `publishDiagnostics` is `[]`. In a real project of 733 mutually importing files, that is
"editor all green, CI red".

**Fix (S):** publish every diagnostic in the root's reachable closure (the LSP protocol itself
supports cross-file URIs) and group them by file; also separate "current file vs workspace" into two
switches, so one pass does not flood the screen.

### P0-7 dialect coverage treats "can generate" as "can run"

`--dialect` accepts any dialect name `sqlglot-rust` knows. Measured:

| dialect | generates | problem |
|---|---|---|
| `oracle` | `DATE_TRUNC('MONTH', occurred_at)` | Oracle has no `DATE_TRUNC` |
| `hive` | `... LIMIT 20 OFFSET 20` | Hive (older versions) has no `OFFSET` |
| `clickhouse` | the ANSI/Postgres fallback | 0 tests assert anything |

`docs/SQL-DIALECTS.md` already layers honestly (executed / rewritten / sqlglot-only), but the CLI does
not tell the user about "sqlglot-only". `validate_dialect_support` only proves that sqlglot recognises
the syntax; it does not prove that the target engine can execute it.

**Fixes (S–M):**

1. introduce dialect grading in the CLI: `verified` (has engine tests) / `rewritten` (has an intrinsic
   rewrite) / `generated-only`. When the third class is selected, print a conspicuous warning line to
   stderr, or require `--allow-unverified`; do not stay silent.
2. downgrade `oracle`/`hive`/`clickhouse`, or add intrinsics and engine tests; CI should at least run a
   container/temporary instance for every dialect that claims to be verified.
3. the name `ansi` is a misnomer: the default output contains `DATE_TRUNC`, `LIMIT`, `NULLS LAST`, and
   is not ANSI. Suggest renaming it to `generic`/`postgres`, and making genuinely ANSI output a
   separate target.

### P0-8 `lpad`/`rpad`: the documentation and the template contradict each other (and `sql` templates do not check argument semantics)

The documentation (`docs/LEARN.md:1451`, `CAGARA.md:1110`, `prelude.cagara:614`) says
`lpad n fill s` → `LPAD(s, n, fill)`; the template is:

```cagara
lpad : expr ?g r int -> expr ?g r string -> expr ?g r string -> expr ?g r string = sql "LPAD($2, $1, $3)"
```

I.e. the actual argument order is `width, subject, fill`, the reverse of the documentation's
`width, fill, subject`. Measured, `lpad 10 (toString .n) "0"` is what yields `LPAD(n, 10, '0')`,
whereas writing `lpad 10 "0" (toString .n)` as the documentation says yields `LPAD('0', 10, n)`. The
port in `res/icmidle` already changed 5 call sites to the implementation's order, which shows this is
not a theoretical problem. [Superseded: the prelude is now `prelude/core.cagara` plus
`prelude/std.cagara`, and `std.cagara`'s `lpad` template is `CAGARA_LPAD($1, $2, $3)` — width, fill,
subject — agreeing with the documentation. See `docs/LEARN.md`, "The prelude at a glance".]

**Fixes (S):**

1. align the two: by the subject-last principle the template should become `LPAD($3, $1, $2)`; if the
   existing calls are to be kept, provide `lpadTo width subject fill` as a transition and deprecate
   the old order.
2. add a class of lightweight tests to `sql` templates: the example calls in the documentation must be
   checked against the generated SQL (today the `sql` body is not checked; the signature can constrain
   types but not argument order).
3. this also shows that the `sql` escape hatch is a "semi-permeable membrane": it needs
   `raw`/`dialect-specific` modes, otherwise dialect-specific functions can still be rewritten or lose
   their semantics in sqlglot's rewrites.

> **Review note**: item 6 of `CAGARA-BUGS.md`, the `dayOfWeek` dialect inconsistency, does not hold
> under the mappings that can be checked today — `ansi`/`postgres` generate `EXTRACT(DOW)` (Postgres
> semantics, 0=Sunday), `sqlite` uses `STRFTIME('%w')` (0=Sunday), Trino/Spark/MySQL all have the
> correct `%7`/`-1` corrections, and TSQL even handles `@@DATEFIRST`. This item should be removed from
> the bug list or retested; it is a reminder that the bug list itself needs triage, so that later
> readers do not chase a wrong problem.

---

## 3. P1: encountered every day; there are workarounds, but painful ones

### 3.1 Surface syntax: two spellings + a set of Haskell memories

**The symbolic shorthand family** (`&? &= &+ &* &. &- &| &! &^ &~` and `? <? ?> <?>`) is a net
burden:

- the documentation itself admits that "symbols cannot be inferred from names; this table is the only
  place they are listed" (`docs/LEARN.md:197`), and `&^` was written as `offset` in the documentation
  for several versions in a row.
- `&=` (replace the whole row) and `&+` (merge/append) differ by one character and mean opposites;
  renaming with `update` also silently produces two columns, `age` and `age AS years` (there is no
  `rename`).
- measured, `&^ 10` reports only `expected query { id = int }, found int`, with no hint that "`&^` is
  intersect; `offset` has no shorthand".
- the same report is written twice in `examples/report.cagara` (a long-name version + a shorthand
  version), which is itself the cost evidence for "two spellings".

**Proposal (S, breaking but worth it):** the named stage is the only official spelling; the symbolic
shorthands are marked deprecated first (`fmt --canonical` migrates automatically) and removed one
minor later. Keep `&` as the pipeline (or add a `|>` alias), and delete the join symbol family along
with them. Compare PRQL: one named transform per line is just as compact, without a lookup table.

**Naming of `select` / `update`**: `select` is "replace the whole row" (projection), and `update` is
"merge columns" (extend/derive). For SQL users `update` is DML, an entirely different intuition.
Suggest renaming them `project`/`extend` (or `select`/`derive`), and making "rename" an independent
stage:

```cagara
# now: age is kept and years is appended (silently two columns)
q & update { years = .age }
# proposed:
q & rename { years = .age }
q & extend { years = .age }     # explicit: age is still there
```

**`<>` is string concatenation, while SQL users read it as "not equal"**: measured,
`where (.plan <> "free")` reports `expected bool, found string`, with no hint to use `!=`. Suggest
changing concatenation to one of `++`/`||` and unifying `<>` and `!=` as not-equal (or dropping
`<>`); this is the place most likely to trip an SQL veteran.

**`case`**: the separator is `;` rather than `,`, and a literal `true =>` fallback is mandatory; when
a condition ends with a name it greedily swallows it as a lambda — measured,
`case { x > start && x < finish => true; ... }` reports `expected => between a case's condition and
its value`. Suggest changing it to `case { cond -> value; ...; else -> default }` (or forcing
parentheses around each condition, added automatically by `fmt`); at the very least the error message
should teach.

**`[..]` is a "fixed key list", not a general list**: `[1, 2.0]` is a type error, it cannot be
`map`ped/concatenated, and it is valid only in the order/spec/inList positions. This "half a list" is
a design rough edge. Either make it a real list (costly) or change the syntax:
`order asc .x, desc .y`, `partition by .x`, turning `inList [..]` into the `in (..)` keyword; do not
let it look like a Haskell list.

**Chinese column names / column names with spaces cannot be written** (P0 for Chinese-speaking
teams): measured, a query type that declares a column whose name is Chinese (a `query { ... }` field
with a Chinese identifier) and a backtick-quoted reference such as `` .`total amount` `` are both
syntax errors; table names may be (they are strings), column names may not. A real project puts
Chinese into comments with `##` followed by the Chinese column name — but "a column name in a
comment" cannot take part in completion/go-to-definition/error messages. Suggest: allow Unicode in
identifiers and backtick quoting, with the backend quoting per dialect; this is a precondition for
many Chinese data teams to adopt it.

**Other small but real rough edges:**

| problem | current state/evidence | suggestion |
|---|---|---|
| no block comments | only per-line `#`; turning off a stretch of pipeline is painful | add `{- ... -}` |
| date literals | the widening of `"2024-01-01"` depends on whether the context has a unique expected type; `addDays 7 "..."` reports an overload error | `date"..."`/`timestamp"..."` literals; `addDays` accepts a literal |
| date bucketing | only `truncMonth` and friends; `group (month .ts)` compiles but groups by `EXTRACT(MONTH)`, **silently merging the same month across years** | `dateTrunc("month", x)`/`datePart`; warn on `group (month ...)` |
| no NULLS FIRST | `order [asc .v]` errors outright on `maybe`, and `asc/desc` cannot control null order | allow nullable sort keys + `nullsFirst`/`nullsLast` modifiers |
| top-level constants cannot compute | `x : int = 40 + 2` reports `expected int, found expr a b`; only literals can be constants | allow pure constant expressions (give `expr r a` a row-free placeholder) or state it in the documentation |
| `--only` and scalars | `--only x` on `x : int = 42` reports "no query definition named x", contradicting CAGARA's documentation of "any type" | unify behaviour or change the documentation |
| doc comments must be adjacent | one ordinary comment line between `##` and the definition silently drops it; only `doc --check` reports it | allow blank lines/ordinary comments; or put `doc --check` in CI |

### 3.2 Types and nullability: the direction is right, the sugar is badly lacking

**The "coalesce tax"**: on the same report, the inner-join version has 0 null pipes and the left-join
version has a dozen (`02-types.md` counts the same report item by item). In the 4,207 lines of
`res/icmidle/src` there are 104 `coalesce`s and 54 `leftJoin`s, roughly one per 40 lines. The root
cause is that `sum`/`avg`/`min`/`max` return `maybe` on every input, and that a column-level `maybe`
after an outer join is not narrowed.

Layered proposal:

1. **aggregate precision (S–M)**: every group of an `agg` has at least one row; if the aggregate's
   input is a non-null column, `sum`/`avg`/`min`/`max` **cannot be NULL** within that group. Today
   `sum .amount` (with `amount` non-null) still returns `maybe`, forcing
   `coalesce 0.0 (sum .amount)`. Give non-null input a non-null overload, or eliminate the `maybe`
   inside `agg`; that alone removes the largest block of noise from reports.
2. **flow-sensitive narrowing (M)**: after `where (isNotNull .x)`, `.x` within the same pipeline
   should be treated as non-null (likewise `whereTrue`, and the branches of `ifThenElse`). Today the
   narrowing buys nothing.
3. **branch merging (S)**: `ifThenElse p 0 .b` (one branch non-null, one `maybe`) errors, and both
   sides must be `just`ed. It should allow "a non-null lifts to a maybe" (`a` and `maybe a` unify to
   `maybe a` in each branch); this is the needless friction caused by HM having no subtyping.
4. **naming cleanup (S)**: `countOf` requires non-null and `countOfMaybe` is the explicit nullable
   version — a split naming; `nothing` leaves a definition's type open (`x = nothing` infers a free
   `maybe a`). Suggest unifying on `countOf : expr r (maybe a) -> int` (SQL skips NULLs anyway), or
   providing `countNonNull`; `nothing` must have an expected type, otherwise error.
5. **nullable join keys**: see P0-3; fix first.

**Two composition bugs of parameterised queries (P0/P1 level, which directly shape how the real
project is written)**:

- **When the same lambda parameter appears on both sides of a join, one side's columns are lost**:

  ```cagara
  x = pd => a & where (.pt_dt == pd)
  y = pd => b & where (.pt_dt == pd)
  j = pd => x pd & leftJoin (y pd) (.<k == .>k2)
  # error: no column `k`; available: pt_dt, k2, name   <- the whole left row is gone
  ```

  This item in the report "shapes every ported module": `innerJoin`/`leftJoin`/`fullJoin`/
  `semiJoin`/`antiJoin` and the set operations all fall into it. The workaround is "pass the query in
  as a parameter", so real code is written
  `average_balances_of deposit.edw_..._balances (branch_organs d) (active_customers d)` instead of
  `average_balances_of d`. This is a hard wound in reusability.
- **When a definition uses its own parameter and then passes a projection, the parameter is no longer
  visible**:

  ```cagara
  f = pd => a & where (.k == pd) & select { k2 = .k } & where (.k2 >= pd)
  # error: no column `k2`; available: k, status
  ```

  The workaround is to filter ahead with the parameter, or to fetch from the source table again. This
  likewise constrains how "parameterised definitions" can be written.

These two are implementation defects in the type/resolution layer (the parameter's type is bound at
the declaration line and does not change with the stage lines), not a design question of "whether they
should exist". Fix first: a parameter should be introduced row-polymorphically / instantiated at its
current position, rather than fixed to the row at the declaration; otherwise the selling point of
"reusable stages" will keep leaking.

**Type syntax/diagnostics**:

- the printed types cannot be written back (`removeKey(k, r)` / `mapValue(a, ...)` are not in the
  signature language), and the line order of `--types` does not match the SQL column order.
- diagnostics leak internal machinery: `kind mismatch: cannot unify Type with Row`,
  `type is too deeply nested to unify; a keyMap term may reduce in a cycle` (which a legal program can
  also trigger; see the report's example), `symbol`/`valueLabel` appearing in user signatures.
  Suggest: error messages use only the user's language ("the join predicate is missing a `.` on one
  side"), and internal type names appear only under `--debug-types`.
- no user types/aliases/enums: `status` is a bare `string`, join keys are `int`, and a
  misspelt/mispassed column does not error. Suggest adding, in cost-benefit order: row type aliases
  (`type Orders = {...}`) → enum/domain types (`plan : enum`) → decimal/interval. Do not add
  generics/type classes.

### 3.3 Expressiveness gaps: ordered by "what everyday reports genuinely cannot write"

First correct a common assumption: **"correlated subqueries/EXISTS cannot be written" does not
hold** — `semiJoin`/`antiJoin` already generate correlated `NOT EXISTS`, `rowNumber + where` writes
top-N per group, and `sumOver` writes shares/running totals. What is genuinely missing is the
following:

| gap | current state | suggestion (cost) |
|---|---|---|
| `HAVING` | an `where` after an aggregate **100% becomes a derived table** (`crates/cagara-sql/src/lower.rs:346`, deliberately); aggregate columns used only for filtering are materialised too | add a `having` stage (explicit, readable) and fold it in a Rel→Rel pass; write down how it differs from `where` (S–M) |
| pagination | see P0-2 | a single `page`/`take&skip` (S) |
| `GROUPING SETS`/`ROLLUP`/`CUBE` | entirely absent; the "subtotal/total" that reports commonly use cannot be written | add the grouping-set form of `agg` (L) |
| `DISTINCT ON` / top-1 per group | needs two layers of stages | add `distinctOn` or `take 1` per group sugar (M) |
| exact decimal | `toDecimal 18 2` only changes the SQL CAST, the language type is still `float`, and it can still be mixed with doubles | add a `decimal(precision, scale)` scalar type; at minimum, stop decimal values silently taking part in float arithmetic (M) |
| bound parameters | entirely absent; the real project uses the text placeholder `${user_input_date}$` and relies on the host to substitute | add `?`/`:name` parameters and `--param name=value`, emitting `$1`/`?`; this solves both injection and reuse (M) |
| common aggregates/functions | no `median`, `stddev`, `string_agg`, `array_agg`, `bool_and/or`, `split`, `regexp_*`, `json` access, `interval` | add them to the prelude by frequency of use; `sql` templates can currently only be "a whole definition body", and an inline expression needs an extra signature, so suggest supporting inline `sql` (M) |
| `FILTER (WHERE ...)` | the prelude simulates it with `CASE`; the result is right but the SQL is verbose | emit a real `FILTER` where the dialect supports it (M, optional) |
| set operations align by name | requires names + order + types to be fully identical; a different order only reports "must have the same columns" | align by name automatically when the names match but the order differs; an explicit `unionByName` version (S) |
| recursive CTE / LATERAL | unsupported (recursion can be worked around with 200 levels of unfolding, and 200 levels already hits the budget) | already listed in `PLAN.md`; re-evaluate as needed (L) |
| `NULLS FIRST` | unsupported, and sort keys are forced non-null, so the `NULLS LAST` path is effectively idle (the promise in `docs/CORE.md` is unusable) | allow nullable sort keys + a modifier (S) |

Two more points:

- **`--optimize` is nearly idle**: of 12 probes only `WHERE TRUE` was deleted; yet
  `docs/LEARN.md:1939` promises constant folding / boolean simplification / pushdown; `engines.rs`
  mentions optimize 0 times and the LSP does not expose the flag. Suggest: either really wire in
  differential execution tests before advertising it, or downgrade it first to
  `--experimental-optimize` and remove it from the promises in README/LEARN. **Do not keep "two
  observable SQL outputs" without verification.**
- **Redundant shapes in the generated SQL**: set operations wrap an extra
  `SELECT ... FROM (...) t3`, branches keep an unobservable `ORDER BY`, `limit + where` repeats
  `ORDER BY`, semi/anti joins derive the left side unconditionally. Suggest extracting "shape
  decisions" out of `lower.rs` into an independent `Rel -> Rel` pass (`docs/PLAN.md` already mentions
  it), leaving `lower.rs` to do mechanical output only; that is also the single entry point for
  HAVING, CTEs and derived-table merging.

---

## 4. Toolchain and project: completing "compiler" into "everyday tool"

### 4.1 The five things the real project exposes

1. **table schemas can only be hand-written/generated externally**: the 713 modules, 93,910 tables
   and 3,069,063 columns of `res/icmidle` were generated by `tools/convert_tables.py` from
   `tables.jsonl`; Cagara has no catalog/connection/introspection/`schema` command. The generator only
   guarantees "it generated this time", not "it agrees with the real database"; the LSP likewise
   cannot complete tables/columns from a catalog.
2. **no project-level entry point**: `cagara proj` → `Is a directory (os error 21)`; no
   `check`/`build`/directory recursion/manifest; a library file silently exits 0, so "check passed"
   and "did nothing" are indistinguishable; 733 files can only be looped over with `xargs`.
3. **no machine-readable output**: no `--json` on the compile side; SQL is the only product;
   diagnostics have no `code`/`related`/`fixes`; CI can only scrape stdout text.
4. **a failure still writes SQL to stdout**: when main is fine and a helper is broken, the exit is 1
   but stdout already holds `-- main\nSELECT...`, so `cagara x.cagara | sqlite3` executes half a
   product.
5. **cold start/cache**: `cagara src/account_information.cagara` = 1.35 s / 236 MB; LSP `didOpen` →
   first diagnostic = 1.37 s / 381 MB (depending on the 9.4 MB module), and every save-preview pays
   that cost again; the CLI has no persistent cache.

### 4.2 Proposals (ordered by benefit/cost)

| proposal | concrete action | cost |
|---|---|---|
| `cagara.toml` + project commands | `paths = ["src/**/*.cagara"]`, `library = ["lib"]`, `dialect`, `fmt.width`; `cagara check [dir]` recurses, summarises per file, `--json`, `--fail-on-warn`; exit codes distinguish 1 program error / 2 usage / 3 compiler internal | M |
| schema pipeline | `cagara schema --ddl schema.sql` / `--dsn postgres://…` → generate or update a schema module; `cagara check --schema schema.sql` validates declaration drift; generated files carry a `#! generated` marker; the LSP completes tables/columns from the schema module | M–L |
| `cagara run` | wire up DuckDB/SQLite first (already test dependencies), `--limit`, `--json`, `--param`, `--explain`; close the "edit — see SQL — see result" loop | M |
| multiple outputs | `--all`, `--out-dir`, or the manifest's `outputs`; today one file can print only one `main` | S |
| no half-products on failure | write stdout only after compilation succeeds; or atomic writes through `--output` | S |
| `--json` compile output | `{ sql, types, diagnostics: [{code, range, message, fixes}], dialect, deps }`; `doc --json` already exists, keep them consistent | S–M |
| LSP | publish reachable-closure diagnostics; code actions (`coalesce`/`whereTrue`/`isNotNull`/`*Maybe`/`rename`/`prefix`); go-to-def on import lines; `didChangeConfiguration` reads dialect/width; cache/background indexing; SQL preview uses the project dialect throughout | M |
| fmt engineering | the repository's own `.cagara` files have 5 that fail `cagara fmt --check` (`corpus/{joins,stages,windows,rows,aggregates}.cagara`), and CI runs only `cargo fmt`; add `fmt --diff`, put `--check` into CI, and `cagara.toml` width/indent | S |
| cache | persist a `(mtime,len)` parse/check cache on the CLI side, or a resident daemon; the LSP already has incrementality, but cold start is still full; at least get one compile into the 100 ms range | M–L |
| doc | `--check` always exits 0, so it cannot be a gate; add `--fail-on-warn`/coverage; follow imports; unify the title of `doc -` with `<stdin>` | S |

### 4.3 Editor capability level

Present: hover (including cross-module field comments), go-to-definition, find-references,
document symbols, formatting, completion (including `.`/`.<`/`.>`), `##` documentation.
Missing (with a large daily impact): **quick fix / code action** (diagnostics already know the fix,
but there is no one-click application), rename (columns/definitions), signature help, inlay hints,
workspace symbol, range formatting, configuration options. The editor is this language's most natural
entry point; suggest making "diagnostic → code action" the next LSP milestone; it can directly kill
the coalesce tax, missing `.<`/`.>`, `<>` misuse and other high-frequency errors.

---

## 5. Architecture, documentation and tests (not a rewrite, a closing of the ranks)

- **the layering is right; do not split crates**: 6 crates / 38k LOC is a reasonable size for a 0.3.2
  compiler. Three places genuinely need work:
  1. `crates/cagara-sql`'s API is only `compile() -> Result<String, String>`; dialect grade,
     optimisation switches and error classes (program error vs compiler capability gap) have nowhere
     to be expressed. Suggest returning a structured `BackendError { kind, origin }`, carrying HIR's
     `Fault::{Program, Compiler}` through to the SQL layer; "capability gaps" such as
     `MySQL fullJoin` and 16 levels of depth deserve their own wording and source location instead of
     being mixed into `error in 'x'`.
  2. `lower.rs` mixes "shape decisions + SQL output"; extract a `Rel -> Rel` shape pass (already in
     the plan). Fix along the way: `normalize/budget.rs:59`'s `if self.depth >= MAX_DEPTH` is off by
     one against the message "more than 200" (measured 199 passes, 200 fails); a 200-level acyclic
     alias chain also reports "internal error … recursion" and produces 31 cascading diagnostics. Fix
     root-cause aggregation + the off-by-one together.
  3. `check/infer.rs` is 2,918 lines and `check/tests.rs` 3,195 lines; suggest splitting by
     "signature/instantiation/overload/row constraint"; `count_rel` does a linear scan + deep
     comparison + clone per Rel, worst-case O(N²); large queries could switch to
     interning/fingerprint buckets.
- **the documentation duplication is already producing drift**: README + `CAGARA.md`(1,768) +
  `LEARN.md`(2,135) + `CORE.md` + `NULLABILITY.md` + `ROW-TYPES.md` + `ARCHITECTURE.md` ≈ 6,700 lines,
  telling the same set of facts. Three inconsistencies have already appeared: the `lpad` argument
  order, the `limit/offset` example, the historical `&^` mis-write. Suggest:
  1. the `##` in `prelude.cagara` is the only function-documentation source; use the existing
     `cagara doc --prelude` to generate the "function reference" section instead of hand-copying it.
     [Superseded: the prelude is now split into `prelude/core.cagara` and `prelude/std.cagara`, with
     the SQL vocabulary in `std.cagara`. See `docs/LEARN.md`, "The prelude at a glance".]
  2. `LEARN.md` keeps only "the human tutorial" and `CAGARA.md` only "the contract and examples for
     agents"; both reference the same generated reference; every clause in the contract corresponds
     to an executable test.
  3. give diagnostics a stable `code` (e.g. `CG0101 no-column`) shared by documentation/tests/LSP.
- **tests**: `cargo test --workspace` being fully green is good, but the corpus is only 8 corpus files
  + 4 examples, small relative to the language surface; live-engine covers only SQLite/DuckDB, and
  `--optimize` has 0 coverage. Suggest: bring `res/icmidle/src`'s reports (anonymised) into the
  corpus; claim at least one engine test per dialect; put `fmt --check` and `doc --check` into CI; add
  "documentation example → generated SQL" comparison tests for the prelude's `sql` templates.
- **version/stability**: 0.3.2 pre-1.0 is the best window to change the language. Suggest stating a
  "breaking policy + deprecation period" (e.g. mark deprecated in a minor, remove in the next minor),
  with `fmt --canonical` providing automatic migration; otherwise design debt such as symbolic
  shorthands will be frozen forever.

---

## 6. Roadmap (ordered by risk/benefit)

### Phase A: 0.3.x, "plug the wrong numbers first" (1–2 weeks, low risk)

- same-named join columns → compile error (P0-1 short term)
- fix the `limit/offset` documentation + add a diagnostic; fix the documentation examples too (P0-2)
- allow SQL semantics for nullable join keys (P0-3)
- unknown type names → error + did-you-mean (P0-4)
- `/`/`%` → `maybe` + engine tests (P0-5)
- the LSP publishes reachable-closure diagnostics (P0-6)
- dialect grading warnings (P0-7)
- align `lpad`/`rpad` documentation and implementation (P0-8)
- CLI: no stdout on failure, `--json`, a minimal `check <dir>`
- the repository's own `.cagara` files pass `fmt --check`, and CI gains `fmt/doc` gates
- documentation: fix the P0 examples, add conspicuous warnings for `<>`/`case`/`.<`

### Phase B: 0.4, "tighten the language + expressiveness" (1–2 months, breaking)

- named stages as the only spelling; symbolic shorthands deprecated + `fmt --canonical`
- `select`/`update` → `project`/`extend` (or keep `select` + `derive`), add `rename`; change `<>` to
  a concatenation operator; tighten `case` syntax
- `having` stage + a Rel→Rel shape pass (bringing HAVING, derived-table merging, CTEs)
- a single pagination stage; `NULLS FIRST/LAST` + nullable sort keys
- `ifThenElse` branch maybe merging; flow-sensitive narrowing; non-null `sum` overload; the two
  parameterised-query composition bugs
- `decimal` scalar + bound parameters + `dateTrunc`/date literals
- set operations align by name; `GROUPING SETS` as needed

### Phase C: 0.5, "productisation" (2–3 months)

- `cagara.toml` + `cagara schema` (DDL/DSN) + `check --schema`
- `cagara run` (DuckDB/SQLite first) + `--param` + `--explain`
- LSP code actions / import navigation / configuration / caching
- deduplicate the CAGARA/LEARN documentation, with the reference generated from the prelude
- a dialect verification matrix + CI containers; delete or implement `--optimize`

> Realistically: A is mandatory; in B, do "symbolic shorthands + join model" one at a time (changing
> both would shatter all old code); the first item of C (schema + project commands) is the biggest
> daily win.

---

## 7. If only five things can be done

1. **Turn silent errors into compile errors**: same-named join columns, `offset` after `limit`,
   unknown type names, nullable join keys, division/overflow, LSP closure diagnostics. None of these
   six needs a big refactor, yet each directly reduces the probability of "the numbers are wrong".
2. **Cut the second spelling**: keep only the named stages, mark the symbolic shorthands deprecated,
   and let `fmt` migrate them. Fix the SQL-intuition conflicts of `select`/`update`/`<>` at the same
   time.
3. **Fill in SQL shapes**: `having`, a single pagination stage, nullable sort keys + `NULLS FIRST`,
   set operations aligned by name. Make "an everyday report" come out directly in the target SQL
   shape.
4. **Generate and validate the schema from the database/DDL** (`cagara schema` + `check --schema`):
   this is the biggest friction in the real project, worth more than any syntactic sugar; keep the
   explicit row type as the "frozen model", do not remove it.
5. **Complete the tool loop**: `cagara check <dir> --json`, `cagara run` (DuckDB/SQLite), LSP quick
   fix + caching. Get "edit — compile — see SQL — see result" from 1.35 s down to interactive.

Item 0: **first decide who Cagara's primary user is** — the analyst writing reports, the agent
generating code, or a typed IR for some semantic layer? Many of the current rough edges (symbolic
shorthands, the tone of `CAGARA.md`, two audiences for error messages, `main`/`--only`) all come from
this decision not having landed. That decision will directly determine which of the "proposals" above
should be done and which should be deleted.

---

## 8. Questions the author needs to settle

1. **Audience**: are daily users data people, or LLMs/code generators, or "both humans and agents"?
   If analysts, the symbolic shorthands/Haskell surface should be sharply reduced; if an IR/agent,
   `CAGARA.md` should become a machine-readable grammar + compact reference rather than 1,768 lines of
   prose.
2. **Compatibility**: can 0.4 break old code? If yes, the symbolic shorthands/`select`/`update`/`<>`
   should change now; if no, never build a "second spelling" again — only add.
3. **Dialect ambition**: guarantee only SQLite/DuckDB/Postgres (verified), or "supported if sqlglot
   can generate it"? The former requires deleting dialects/adding warnings; the latter requires
   stating the promise clearly.
4. **The source of schema truth**: keep "generation script + hand-written signatures", or make the
   schema a Cagara product of its own (`schema.cagara` generated by a tool, validated in CI)?
5. **Execution**: do you want `cagara run`? Without execution, the type system's promise about SQL
   semantics (division by zero, overflow, decimal, dialects) can only ever be held up by
   documentation and engine tests.

---

## Appendix A: where the key evidence is

| topic | location |
|---|---|
| architecture and invariants | `docs/ARCHITECTURE.md`, `docs/CORE.md` |
| current boundaries/deferred items | `docs/PLAN.md`, `CAGARA.md` §9.1 |
| nullability rules | `docs/NULLABILITY.md`, `docs/CORE.md` §4 |
| row types | `docs/ROW-TYPES.md` |
| dialect layering | `docs/SQL-DIALECTS.md` |
| performance/incremental design | `docs/PERFORMANCE.md` |
| operator and shorthand table | `crates/cagara-syntax/src/ops.rs:84-127` |
| join output "keeps the left" | `docs/LEARN.md` §9, `docs/CORE.md` §4 |
| HAVING deliberately not done | `crates/cagara-sql/src/lower.rs:346`, `docs/PLAN.md` |
| unknown type name → free variable | `crates/cagara-hir/src/check/infer.rs:638,886` |
| depth off-by-one | `crates/cagara-hir/src/normalize/budget.rs:59` |
| LSP publishes the root only | `crates/cagara-lsp/src/analysis.rs:30` |
| `lpad` documentation/template | `prelude.cagara:629`, `docs/LEARN.md:1451`, `CAGARA.md:1110` (now `prelude/std.cagara`) |
| wrong pagination example | `docs/LEARN.md:696`, `CAGARA.md` §5.5 |
| optimize promise | `docs/LEARN.md:1939` |
| `NULLS LAST` idle | `docs/CORE.md` §4, the "NULLs sort last" paragraph |
| the real project | `res/icmidle` (733 files, 713 modules, 93,910 tables, 3,069,063 columns) |
| the author's own bugs | `res/icmidle/CAGARA-BUGS.md` (of which the dayOfWeek item does not hold after review) |
| the raw parallel review | `.cagara-review/01..05*.md` (3,169 lines) |

## Appendix B: reproduce with one command

```sh
C=/home/sosoy/Documents/code/icmidle/res/cagara-lang/target/release/cagara
S=/home/sosoy/Documents/code/icmidle/.cagara-review

# a same-named join column is silently dropped
$C $S/scratch-surface/t02_shadow_wrong.cagara --types

# pagination is always empty (the documentation example)
$C $S/scratch-lead/page.cagara

# nullable join key: the error and the wrong workaround
$C $S/scratch-lead/bugK.cagara
$C $S/scratch-lead/bugK2.cagara

# unknown type name
$C $S/scratch-types/01-typo.cagara --types

# division/overflow (SQLite)
$C $S/scratch-lead/intdiv.cagara | sed 's/analytics.invoices/main.t/' > /tmp/d.sql
sqlite3 :memory: 'SELECT 7/0, 7%0, 9223372036854775807 + 1;'

# fake dialect coverage
$C $S/scratch-lead/dial.cagara --dialect oracle
$C $S/scratch-lead/page2.cagara --dialect hive

# lpad documentation vs implementation
$C $S/scratch-lead/bugG2.cagara

# a `case` condition is greedy
$C $S/scratch-lead/bugE.cagara

# a parameterised query loses a column
$C $S/scratch-lead/bugC.cagara
$C $S/scratch-lead/bugD.cagara

# the SQL shape of filtering after an aggregate
$C $S/scratch-lead/try4.cagara

# the whole-workspace test suite
cd res/cagara-lang && cargo test --workspace
```