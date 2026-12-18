# Cagara: one-file reference for code-generating agents

**Version 0.8.5.** This document is self-contained: it assumes no repository access and no SQL
habits. Every block tagged `cagara` is a complete file that compiles with `cagara file.cagara` and
exits 0 — a block that contains `(param "name" : t)` needs `cagara --bind --dialect postgres
file.cagara` (or a `--param` value) instead; `crates/cagara-cli/tests/doc_blocks.rs` compiles all of
them in CI. Fragments and grammar use `text`.

Give this file to an agent as context, then ask for **one** `.cagara` file.

---

## Start here

A Cagara file is imports and definitions only: **tables** (with their row type), **named pipelines**
of stages, and **`main`** — the query `cagara file.cagara` prints. Every stage takes the query last and
sees the row the previous stage produced.

```cagara
orders : query { id = int, user_id = int, amount = float, status = string, ts = timestamp } =
  table "public" "orders"

paid_monthly =
  orders
  & where (.status == "paid")                    -- non-null bool; columns are `.name`
  & agg {                                        -- group + aggregate (aggregates only here)
      month = group (truncMonth .ts),
      revenue = coalesce 0.0 (sum .amount),
      n = count
    }
  & where (.n >= 5)                              -- a filter after agg is HAVING
  & order [desc .revenue]                        -- every key says asc/desc; NULLs sort last

main = paid_monthly
```

### Run it and fix it

If `cagara` is on `PATH`, compile → read the first error → fix → compile again.

- `cagara file.cagara` prints a label line to stdout (`-- main` by default; `-- <selected>` with
  `--only`), then one SQL statement; under `--bind`, a `-- params:` line sits between them.
  Diagnostics go to stderr as `path:line:col: error: message` followed by the source line and a
  caret; exit `1`. Exit `0` means it compiled (a library with no `main` prints nothing and exits 0);
  exit `2` is a usage error (bad flag, unknown dialect). `--json` is **not** a direct-compile flag.
- `cagara check --json file.cagara` is the machine-readable check: one JSON object per line on stdout
  — `severity`, `kind`, `path`, `line`, `column`, `message`, `fixes` — exit `0` (no errors; warnings
  do not fail), `1` (an error), or `2` (usage). Branch on `kind` (`unknown-column`, `unknown-name`,
  `type-mismatch`, `overload`, `aggregate-placement`, `join-side`, `syntax`, `lowering`, `limit`);
  `message` may be reworded. `check` also works on a library with no `main`.
- `cagara file.cagara --types` prints each definition's inferred type **instead of** SQL — the
  fastest way to see the row after a stage (do not depend on field order). `--only NAME` compiles
  another definition (also a query unless `--types` is given; a missing name exits 1);
  `--list` prints every query-typed definition; `--pretty` formats the SQL; `--dialect NAME` targets
  another engine (an unknown name lists all 18 and exits 2).
- `(param "name" : t)` needs `--param name=VALUE` (literal, inlined) or `--bind` (target
  placeholder); neither is needed if the file has no `param`. `--bind` and `--optimize` do not
  combine. `--arg` supplies a definition's arguments, not a `param`.
- `cagara fmt file.cagara` normalizes formatting; it is not a validity fixer (an unparseable file is
  left unchanged). `cagara fmt --check` exits 1 if it would change a file.
- **Stop** when `cagara file.cagara` exits 0 and stdout has the label line + one statement. If the
  same error survives two fixes, run `--types` on the previous stage and re-read §11/§6.2; do not keep
  rewording the same expression. If the compiler is unavailable, run §12 and say the file was not
  compiled. If a function is absent from the catalog, write a `sql` template (§8.4) or report it
  unavailable — do not invent a Cagara name.

### Where to look

| If you need to… | Read | Copy |
|---|---|---|
| read a table, write rows inline, read a CSV/JSON file | §5.1, §5.1.1, §5.1.2 | §10.1 |
| filter, sort, page | §5.2, §5.5 | §10.1 |
| compute, rename, or drop columns | §5.3, §5.6 | §10.1 |
| group, aggregate, HAVING, conditional sums, pivot | §5.4, §6.2, §7.6 | §10.2, §10.5, §10.15 |
| subtotals (rollup/cube) | §5.4, §7.6 | §10.10 |
| join, outer join, self-join, lookup summary | §5.7, §6.3 | §10.3, §10.8 |
| anti-join / semi-join / `exists` column | §5.7, §6.3 | §10.14 |
| rank, top-N per group, dedupe latest per key, running total | §7.7 | §10.4, §10.12, §10.13 |
| null handling | §6.3, §7.5 | §10.3 |
| lists, JSON, `unnest` | §7.8, §5 | §10.11 |
| union, intersect, except, distinct | §5.8 | §10.6 |
| dates, timestamps, buckets | §7.4 | §10.5 |
| typed run-time parameters | §5.1.3, §8.6 | §10.16 |
| custom SQL function or aggregate | §8.4 | §10.7 |
| reusable stage, helper, composition | §4.1, §4.8, §7.1 | §10.7 |
| modules | §1.3, §8.3 | §8.3 |
| translate SQL | §9, §9.1 | — |
| a function name, signature, overload | §7, §7.8, §7.0 | — |
| fix a compiler error | §11, §12 | — |
| choose between similar stages | §5 table, §9 | — |

**Reading paths.** First file: this card → §0 → §10.2 → §12. Grouped report: §5.4, §6.2, §6.3, §7.6
→ §10.2, §10.5, §10.10, §10.15. Porting SQL: §9 → §5 → §4.2 → §11. Helpers/modules: §1.2, §4.1,
§8.3, §8.4.

**Core subset for context-limited orchestrators:** Start here + §0 + §4.2 + §5 + §7 + §10 + §11 + §12.
It is self-sufficient for filter/aggregate/join/null/param tasks; add §1–§3 and §8 when layout,
literals, types, modules, or custom SQL matter.

---

## 0. Contract: thirteen rules that prevent most errors

1. **A file is imports and definitions only.** Each item is `name = expression`, optionally
   `name : type = expression`. There are no statements and no `return`; local values use
   `{ name = value; body }` (§4.1.1). A top-level `;` ends an item; `;` also separates `case`
   arms (§4.5).
2. **Indentation is structural.** A definition header (`name =` or `name : type =`) in **column 0**
   starts a new definition. A column-0 identifier that is not a header is treated as a
   continuation and reported as a layout error. Indent every continuation line: record fields,
   list items, `case` arms, and row-type fields.
3. **Every table has a closed row annotation.**
   `users : query { id = int, name = string } = table "public" "users"`.
4. **`.col` reads the current row. A bare `name` is a definition, never a column.**
   Write `.amount`, not `amount`.
5. **`select` replaces the row, `update` merges into it, `agg` declares a grouped row.**
   `omit "c"` drops one column; `prefix "p_"` / `suffix "_s"` rename every column;
   `rename "to" "from"` moves one (§5.3, §5.6).
6. **Aggregates live only in `agg`.** Every field there is a grouping key (`group`, `rollup`, `cube`,
   `grouping`), an aggregate expression, or a constant. Aggregates never nest; a filter after `agg`
   is HAVING.
7. **Windows live only in `select` or `update` fields.** Compute one in a stage, then filter or sort
   on the resulting column in a later stage.
8. **Predicates are row-phase and non-null; sort keys are row-phase and may be nullable.** Handle
   `maybe` in predicates and operators with `coalesce`, `??`, `isNull`/`isNotNull`, `isTrue`,
   `eqMaybe`. A `where` takes a non-null `bool`; a nullable condition is `whereTrue`. Sort keys and
   group keys may be `maybe`: NULLs sort last in both directions (`nullsFirst` moves them first).
9. **Joins require side-qualified columns in the predicate:** `.<x` (left) and `.>x` (right).
   A shared output name keeps the left column and renames the right one to `right_<name>`, which
   stays readable; outer joins make the nullable side `maybe`.
10. **Set operations require the same columns:** same names and same types, matched by
    name — the operand order may differ, and the answer keeps the left operand's **column** order
    (rows are not ordered unless you add `order`).
11. **`[..]` is both a key list and a `list a` value.** As a key list it is what `order`, a window
    spec's `partition`/`order`, and `arrayAggBy`'s order take. As a value it is a `list a`, so it can
    be selected, compared, combined with `<>`, passed to the list functions (§4.7), or given as the
    literal member list of `inList` — and `list` is a type the language has.
12. **`main` is the entry point and must be a `query`.** A scalar `main = 1` is rejected; omit
    `main` if the file is a library. `--only name` can still compile another definition.
13. **A lambda parameter is monomorphic, and its first use settles it.** If a parameter reads a row
    and is reused at another row (usually after a `select`), annotate it: `(p : t)` makes it a
    value; `(p : expr ?g ??r t)` gives it a row per use. `??g`/`??r` are per-use markers, not types;
    they accept only literal-built values or another marker's parameter. See §4.1 for the full rule
    and the inferred-marker case.

If code can be executed, run `cagara file.cagara` before answering. Diagnostics are specific; §11
maps each common one to its fix.

---

## 1. Program shape

A file is a sequence of imports and definitions. Order does not matter; a definition may refer to
one written later. Comments start with `--` and run to end of line; a block comment is `{- … -}` and nests. Two prefixed forms of comment are
*documentation* and attach to something: `---` above a definition documents it, `--!` above the first
item documents the file (§1.2). They are ordinary comments to the compiler and change nothing about
a program.

```cagara
-- Optional module imports (see §8.3).
users : query { id = int, name = string, age = int, active = bool } =
  table "public" "users"

adults =
  users
  & where (.age >= 18 && .active)
  & select { id = .id, label = upper .name }
  & order [asc .label]
  & limit 10

-- The definition printed by `cagara file.cagara`.
main = adults
```

### 1.1 Layout rule

The parser ends a definition at the next **definition header** in **column 0**: `name =` or
`name : type =`. An identifier in column 0 that is not a header is treated as a continuation and
reported as a layout error, so a missing indent is recoverable but still an error. Therefore:

```text
main = users
  & where (.age > 18)        -- OK: indented continuation
```

```text
main = users
& where (.age > 18)          -- OK: the line starts with `&`, not an identifier
```

```text
main = users
where (.age > 18)            -- WRONG: layout error; `where` is not a definition header
```

```text
main =
users                        -- WRONG: layout error; indent the body
```

A top-level `;` ends an item, so two definitions can share a line:

```text
users : query { id = int } = table "public" "users"; main = users & where (.id > 1)
```

It does **not** rescue a column-0 continuation. `main = users` followed by `where (.age > 18)` at
column 0 is still a layout error even if the first item ends with `;`: the continuation must be
indented or start with an operator such as `&`. The formatter never rewrites an item that ends with
`;` — it re-emits that item verbatim, so the terminator stays exactly as written and the item is not
re-laid-out. Leave the `;` off a line whose formatting you want normalized. Indent record fields,
list elements, `case` arms, and type fields:

```cagara
users : query { id = int, name = string, age = int } =
  table "public" "users"

main = users & select {
    id = .id,
    label = upper .name
  }
```

Trailing commas are allowed in records, lists, and row types. Inside `case`, `;` separates arms;
at top level it is only the optional item terminator.

### 1.2 Definitions, annotations, overloading

- `name = expr` is a definition. `name : type = expr` annotates it.
- The `=` belongs to the same item as the annotation. Keep `=` on the annotation line or indent the
  continuation:

```cagara
users : query { id = int, age = int } = table "public" "users"

addOne : expr ?g ?r int -> expr ?g ?r int =
  x => x + 1

main = users & select { .id, next = addOne .age }
```

- A name defined more than once must have a type signature on **every** definition; that is
  overloading (§4.7). Duplicate unannotated definitions are an error.
- Definitions without signatures are inferred and may be polymorphic. A helper that reads a named
  column needs that column in its row annotation. A bare `query ?r` says nothing about the row's
  fields, so it cannot be used; name the fields it needs and let `| ?r` stand for the rest. The
  phase matters too: a body that uses a stage such as `where` is `col`-phase, not `?g`:

```text
byId : expr col ?r int -> query ?r -> query ?r = i => q => where (.id == i) q
-- error: `byId` does not match its signature: no column `id` ...
```

Use a field tail instead:

```cagara
users : query { id = int, name = string } = table "public" "users"

byId : expr col { id = int | ?r } int -> query { id = int | ?r } -> query { id = int | ?r } =
  i => q => where (.id == i) q

main = users & byId 3
```

The row `{ id = int | ?r }` means “a row with an `int` column `id`, and possibly more”; call sites
instantiate `?r` with the rest of the caller's row. (Writing `?g` where the body pins `col` gives
the other diagnostic: “`?g` is a universal phase … write `col`”. See §4.1.)

### 1.3 Imports

- `import "schema.cagara" as s` makes names reachable as `s.users` and `s.shout`. Operators are
  reachable the same way — `s._+_` — but only when that module *defines* the operator: an alias
  does not re-export the prelude's `_+_`, so `s._+_` fails unless `schema.cagara` declares it.
- `import "schema.cagara"` (no `as`) brings the names into scope **unqualified** in the current
  compiler. Use `as` in generated code: it is unambiguous and stable.
- Paths resolve relative to the importing file. The prelude is imported automatically.

```text
import "schema.cagara" as s
public_users = s.users & select { .id, display_name = .name }
```

Recommended style: always use `as`, and keep table declarations in one `schema.cagara`.

### 1.4 Modules and entry points

`cagara file.cagara` compiles the definition named `main`, which must be a `query`. `--only name`
compiles another definition; without `--types` it must also be a `query`, because only queries
produce SQL. `--types` prints the inferred type of any definition (`--only n --types` on a scalar is
fine). A file with no `main` is a library: it is still checked, but prints nothing and exits 0.

---

### 1.5 Documentation

A `---` block documents the definition directly below it; a `--!` block above the first item
documents the file. Both are ordinary comments to the compiler, so nothing is required. Attachment is
by adjacency: the block must end on the line immediately above the definition, and a blank line or an
ordinary `--` comment ends it. A `---` at the end of a code line is a trailing comment and attaches
to nothing.

```cagara
--! Active-user report.

--- The user table; the row type is the schema, not the database.
users : query {
    --- Primary key.
    id = int,
    --- Display name.
    name = string,
    age = int
  } = table "public" "users"

--- Adults, with `name` relabelled. `select` drops unlisted columns; `update` keeps them.
main = users & where (.age >= 18) & select { id = .id, label = upper .name }
```

A **column** is a field of a record type, so it is documented the same way one level down: a `---`
block above the field inside a multi-line signature. A one-line record has no field lines, so break
the type over several lines to document columns (`cagara fmt` lays it out that way); a record with
some fields documented and others not is reported by `cagara doc --check`.

`cagara doc file.cagara` prints that text with each inferred signature and field notes;
`cagara doc --prelude` does the same for §7. `--check` lists undocumented top-level definitions on
stderr and **exits 0** (a missing comment is a writing task, not a compile error); `--json` prints
the same content for a tool. Hovering a column in the editor shows its note while the row still comes
from the declaration; a computed or joined column has only a type there.

---

## 2. Lexical syntax

### 2.1 Identifiers and names

```text
name        := [A-Za-z_][A-Za-z0-9_]*
operator    := '_' punctuation+ '_'        e.g. _+_, _&&_, _??_
field       := '.' name                    e.g. .id, .created_at
left field  := '.<' name                   e.g. .<user_id   (join predicate only)
right field := '.>' name                   e.g. .>id        (join predicate only)
qualified   := name '.' name               e.g. schema.users  (no space around the dot)
```

Names are case-sensitive. A column name must match `[A-Za-z_][A-Za-z0-9_]*`; quoted column names are
not representable. `import`, `as`, `sql`, `primitive`, and `case` are keywords only where a keyword
is expected; they are legal field names (`.case`, `{ case = int }`). `let` and `in` are
ordinary names again. `true` and `false` are boolean literals, and `nothing` is the `NULL`
literal; none of them is a name.

### 2.2 Literals

| Literal | Type | Notes |
|---|---|---|
| `42` | `int` | 64-bit; limit `9223372036854775807` |
| `1.5` | `float` | digits on both sides of `.` |
| `1.0e3`, `1.5e-2` | `float` | exponent allowed only with a decimal point |
| `"text"` | `string` | must close on the same line |
| `true`, `false` | `bool` | lowercase |
| `nothing` | `maybe a` | SQL `NULL`; `x == nothing` is emitted as `x IS NULL`, typed `maybe bool` (§7.5) — a literal, not a name |

Strings understand `\n`, `\t`, `\\`, `\"`. Any other `\x` is kept literally. The SQL `NULL`
literal is `nothing`, whose type is `maybe a` at any phase. There are no multiline strings and no
interpolation.

Negative numbers use unary `-`, which is part of the expression grammar. When a negative number is a
function argument, parenthesize it:

```cagara
orders : query { id = int, d = date } = table "public" "orders"

main = orders & select { .id, week_ago = addDays (-7) .d }
```

`addDays -7 .d` parses as subtraction and fails.

### 2.3 Grammar

```text
file        := item*
item        := (import | definition) ';'?
import      := 'import' STRING ('as' IDENT)?
definition  := IDENT (':' type)? '=' expr

type        := ty_app ('->' type)?
ty_app      := IDENT ty_atom* | ty_atom
ty_atom     := IDENT | TYVAR | INT | STRING | '(' type ')' | '{' (ty_field (',' ty_field)* ','?)? ('|' TYVAR)? '}'
ty_field    := field_name '=' type

TYVAR       := '?' IDENT | '??' IDENT       -- `??` markers may also appear in definition signatures and lambda parameter types (§4.1)

expr        := lambda | binary
lambda      := IDENT '=>' expr
             | '(' IDENT ':' type ')' '=>' expr
binary      := unary (OP binary)?          -- precedence per §4.2
unary       := '-' unary | application
application := atom+
atom        := IDENT ('.' name)*
             | INT | FLOAT | STRING
             | '.name' | '.<name' | '.>name'
             | '(' expr ')' | '(' expr ':' type ')'     -- ascription; `param` uses it
             | '{' fields? '}'                          -- record
             | '{' binding (';' binding)* ';' expr '}'  -- local binding block
             | '[' (expr (',' expr)* ','?)? ']'
             | 'sql' STRING
             | 'primitive' STRING
             | 'case' '{' arm (';' arm)* ';'? '}'
fields      := (IDENT '=' expr | '.' name) (',' ...)* ','?
binding     := IDENT '=' expr
arm         := expr '->' expr
```

Application binds tighter than every operator. `f a b` applies left to right. There are no call
parentheses: write `coalesce 0 .x`, never `coalesce(0, .x)`. Parentheses carry two other forms:
`(e : ty)` is a type ascription (§4.7), and `(param "name" : t)` is the ascription of the prelude's
`param` (§5.1.3). `(x : ty) => body` is an annotated lambda parameter, not an ascription. A lambda
arrow is `=>`; a `case` arm and a function type use `->`. A brace group is a record when its
fields are comma-separated (or a single `name = value` / `.name` field), and a binding block when it
starts with `name = value;` and ends with a final expression; the `;` or `,` after the first value
decides, and nested braces make the choice local.

---

## 3. Types

### 3.1 Scalar types

| Type | SQL | Notes |
|---|---|---|
| `int` | integer | 64-bit; `/` truncates toward zero; `%` keeps the dividend's sign |
| `float` | floating point | no implicit conversion to/from `int` |
| `string` | text | double-quoted literals |
| `bool` | boolean | only `true`/`false` and comparisons |
| `date` | date | string literals widen to it where a `date` is expected |
| `timestamp` | timestamp | string literals widen to it where a `timestamp` is expected |
| `decimal p s` | `DECIMAL(p,s)` / `NUMERIC` / `NUMBER` | exact fixed point: `p` digits, `s` after the point |
| `maybe a` | nullable `a` | explicit nullability; see §6.3 |
| `json` | `JSON` / `JSONB` | an opaque JSON value; `listToJson`, `jsonToList` |
| `list a` | a SQL array value | literals, `arrayAgg`, `arrayAggBy`, `<>`, list functions, `unnest` (§4.4, §4.7, §7.8) |

`decimal p s` is the type of money: both parameters are integers, `0 ≤ s ≤ p ≤ 38` (38 is what every
engine in the portable family supports), and they are checked where the type is written:
`amount = decimal 2 10` says the scale has more digits than the precision, and `decimal 39 2` says the
precision is past the family's cap. `decimal` on its own is an error — the parameters are what make
it a type. An integer literal takes the shape its context demands (`total * 2` is decimal
arithmetic); a literal with a decimal point is a `float`, so write `toDecimal 10 2 1.2` for a
decimal literal. Columns never convert implicitly: see §4.6.

### 3.2 Decimal arithmetic

Money is exact, so the rules are stricter than the numeric ones: two decimals
combine only when they are the **same** type, and nothing converts.

| expression | result |
|---|---|
| `decimal 10 2 + decimal 10 2` | `decimal 10 2` |
| `decimal 10 2 - decimal 10 2` | `decimal 10 2` |
| `decimal 10 2 + decimal 12 2` | **compile error**: bring both to one type with `toDecimal` |
| `decimal 10 2 * decimal 10 2` | `decimal 10 2` — same-type and exact; the engine keeps the sum of the operands' scales (`toDecimal 10 2` brings it back) |
| `decimal 10 2 / decimal 10 2` | **refused**: DuckDB promotes a decimal quotient to `DOUBLE`, so no same-type rule stays exact on every target; use `toFloat` explicitly |
| `decimal 10 2 == decimal 10 2` | `bool` |
| `avg` of `decimal 10 2` | `maybe (decimal 38 2)`; no rounding. An inexact mean raises an error; supported on DuckDB and PostgreSQL. |
| `decimal 10 2 == decimal 12 2` | **compile error**: one type everywhere, so convert both |

The width a declaration states is the promise about how large the value can be, so
money arithmetic keeps the type rather than widening it. A product is exact, but the
engine's scale is the sum of the operands', so the value can carry more digits than the
type states: `toString` shows what the engine kept, and `toDecimal p s` returns it to
the declared scale. Division is the one operation left out, because the engines disagree
about it: PostgreSQL keeps a quotient exact, while DuckDB promotes it to `DOUBLE`
(measured), and no same-type rule holds on both.

A literal with a decimal point is a `float`, not a decimal: `total * 1.2` is a type error
(`expected float, found decimal 10 2`), not an implicit conversion; integer literals do adapt
(`total * 2` is decimal arithmetic). Write the literal as a decimal, e.g.
`.total * toDecimal 10 2 1.2`, and convert the result with `toDecimal p s` when it must return to
the declared type. To change a column's scale, say so: `toDecimal 12 2 .total`.

## 4. Expressions

### 4.1 Application, lambdas, and definitions

- `f x y` applies `f` to `x`, then to `y`.
- `x => body` is a one-parameter lambda; curry for more.
- `(x : ty) => body` is the same lambda with an annotated parameter. The annotation is
  **checked**, not documentation: the body is typed with `x` at `ty`, and a call site must supply it.
  The parentheses are required — `x : ty => body` is a syntax error, since a `:` cannot otherwise
  say how far it reaches.
- Most functions take their **subject last**: `upper .name`, `substring 1 3 .s`,
  `coalesce 0 .score`, `addDays 7 .d`. This is what makes partial application a reusable stage.
- `q & stage` means `stage q`. The pipeline's right operand is a whole expression.

```cagara
users : query { id = int, name = string } = table "public" "users"

addOne = x => x + 1
clean = trim >>> lower
byName = n => q => where (.name == n) q

main = users & byName "ada" & select { .id, x = addOne .id, e = .name & clean }
```

Annotating a parameter pins the type its body would otherwise leave open, the way a signature does
for a whole definition. Its type variables relate what the annotation mentions — in
`(least : expr ?g ?r int)` one `r` is the row of the parameter and of the query it builds — but they are
*filled in* by the argument rather than promised for every type the way a signature's are, because a
parameter is monomorphic and has exactly one type at each use:

```cagara
users : query { id = int, name = string, age = int } = table "public" "users"

onlyAdults = (q : query { id = int, name = string, age = int }) =>
  q & where (.age >= 18)

atLeast = (least : expr ?g ?r int) => q => where (.age >= least) q

main = users & onlyAdults & atLeast 21 & select { .id, .name }
```

A binding block binds without an annotation; write the lambda it stands for when a local needs a type:
`{ f = (x : expr ?g ?r int) => x + 1; f .id }`. A bare `(x : int)` is a value parameter and
cannot read the row, so applying it to `.id` is a type error.

A parameter is monomorphic, and its first use settles it. If that use reads a row, the parameter is
an expression over *that* row, so a later use at another row (usually after a `select`) disagrees
and is reported as a missing column, naming the parameter there. The annotation is the fix:

```cagara-fragment
-- a value: used as-is at each use, over whatever row that use has, so it works anywhere
named = (p : string) => q => q & where (.name == p)
-- an expression that sees a different row at each use; `?g` is its phase
above = (x : expr ?g ??r int) => q => q & where (.id >= x)
```

`??g` and `??r` mean "a phase/row per use". They are parameter-annotation markers rather than types:
they take no type arguments, and they accept only an index-free value — a literal, an expression
built from literals, or another marker's parameter. A column cannot be passed to a `??r` parameter
(it carries a row), and a column or aggregate cannot be passed to a `??g` one (it carries a phase);
the diagnostic says which. A marker may also turn up in an *inferred* type (`h = q => two q` is
`expr col ??r string -> …`), which is the honest rank-2 type of a helper whose only use of `q` is as
another marker's argument. When in doubt, annotate the parameter with its **value** type.

A marker on a *definition's* signature is different from one on a parameter. `?g` there is
universal: the definition promises to accept every phase, and a body that wraps a `where`, `select`
or `agg` only works at that stage's phase. Write the stage's phase (`col`, `win`, `agg`) in the
signature; the diagnostic names it when the body pins a `?g`.

A `??r` in a definition's signature *is* a rank-2 parameter, and it works when the body's lambda
writes the same annotation:

```cagara
x : query { id = int, tag = string } = table "s" "x"

tagged : expr col ??r string -> query { id = int, tag = string } =
  (p : expr col ??r string) => x & where (.tag == p)
```

A bare parameter stays one row even when the signature says otherwise — the diagnostic says to add
the annotation — and a marker in the signature's *result* position is still refused, because a
result has no mention to freshen.

### 4.1.1 Local bindings

A binding block names intermediate expressions. It uses the same braces as a record, with
semicolon-separated bindings followed by the final body expression:

```cagara
users : query { id = int, amount = float } = table "public" "users"

main = users & select {
    .id,
    total = { base = .amount * 1.2; base + 1.0 },
    doubled = { x = .id; x + x }
  }
```

The form is `{ name = value; ...; body }`. The bindings are lexical and monomorphic, and they are
inlined at compile time, so they add no SQL stage. Each binding sees the bindings above it; a
binding cannot refer to itself or to a later binding (there is no recursive binding block). Nested
blocks work:

```text
{ x = 1; { y = 2; x + y } }
```

A record uses commas between fields (`{ id = .id, total = .amount }`), while a binding block uses
`;` after each binding; when the first item is `name = value`, the first top-level `;` or `,`/`}`
after its value decides which form it is.

Because the binding is monomorphic, a helper that must be used at two different types should stay a
top-level definition (top-level definitions are generalized). Use a binding block for intermediate
values and for keeping a computation in one projection.

### 4.2 Operators and precedence

Tighter binds first. Application is tighter than every operator.

| Level | Operators | Associativity | Meaning |
|---|---|---|---|
| — | `f x` | left | application |
| 23 | `>>>` `<<<` | right | composition |
| 21 | `??` | right | null fallback |
| 19 | `*` `/` `%` | left | arithmetic |
| 17 | `+` `-` | left | arithmetic |
| 15 | `++` `<>` | right | `++`: string concatenation; `<>`: combine (`string`, `maybe string`, `list`), §7.2/§4.7 |
| 13 | `==` `!=` `<` `<=` `>` `>=` | left | comparison |
| 11 | `&&` | left | boolean and |
| 9 | `\|\|` | left | boolean or |
| 1 | `&` | left | pipeline/apply |
| 0 | `$` | right | apply (loosest) |

Consequences worth memorizing:

- `??` binds tighter than arithmetic: `.s ?? 0 + 1` is `COALESCE(s, 0) + 1`.
- `&` is looser than every expression operator (only `$` is looser), so
  `q & where (.a > 1) & select {.a}` chains.
- `>>>` is tighter than `&`, so `q & (f >>> g)` composes before applying.
- `++` is plain string concatenation: `string` only, and NULL if either side is NULL. `<>` is
  **combination**, not inequality: on `string` it is the same operation as `++`, and it also works
  on `maybe string` (whichever side is present, concatenating when both are) and on `list a`
  (concatenation). It is Haskell's `<>`, not a second inequality operator.

Arithmetic is not overloaded across types. `+ - *` accept `int` with `int`, `float` with `float`, or
two equal `decimal p s`; `/` is `int`/`float` only; `%` is `int` only. `/` on `int` truncates toward
zero and `%` keeps the dividend's sign, in every dialect.

### 4.3 Records

A record is `{ name = expr, ... }`, or `{ .name }` as shorthand for `{ name = .name }`. Records are
used for `select`/`update`/`agg` field lists, window specs, and custom signatures. Field order is
preserved. A field name is an identifier; it may not be quoted.

```cagara
users : query { id = int, name = string } = table "public" "users"

main = users & select { .id, label = upper .name }
```

Fields in one record are independent: a later field cannot read an earlier field's alias. Use a
second `select`/`update` stage instead.

### 4.4 Lists

`[a, b, c]` is **both** a key list and a `list a` value:

- Where keys are expected, it is a key list: `order [asc .a, desc .b]`, a window spec's
  `{ partition = [.user_id], order = [asc .ts] }`, and `arrayAggBy`'s order. `inList` take a
  literal list *value*, not a key list: `inList [1, 2, 3] .id` works, while `inList .xs .id` fails
  (`expected list ?a, found expr …`).
- Where a value is expected, it is a `list a` — `list int`, `list string` and so on — so it can be
  selected (`select { xs = [1, 2, 3] }`), compared (`[1, 2] == [1, 2]`), combined with `<>`, and
  passed to the list functions in §4.7 and §7.8, including `listMap`/`listFilter` with an ordinary
  lambda.

Elements must be homogeneous: `[1, 2.0]` is an error. `[]` is accepted where keys are expected
(`order []`, `partition = []`, `arrayAggBy []`, `inList [] .id`). As a value, an empty list has no
element type and is refused (`select { xs = [] }`, `listLength []`); an annotation can supply the
type at a definition (`x : list int = []`). What the list type still has no first-class function for
is building one incrementally: there is no `append` and no cons cell; `arrayAgg`, `<>` and a literal
are how a list is made. A list function or constructor needs a target that can express a per-element
scope — PostgreSQL compiles it to a subquery over the list's indexes, DuckDB to `list_transform`,
ANSI to ordered `UNNEST` with `ARRAY_AGG`, BigQuery to `ARRAY(SELECT …)` — and a target with no
array type refuses *that construct* at compile time (see §4.7).

### 4.5 Conditionals

`ifThenElse cond then else` compiles to a searched `CASE`. Both values must have the same type, and
the condition must be a non-null `bool`.

`case { cond -> value; ...; true -> value }` is the multi-way form. Arms are separated by `;`, not
`,`; the whole expression is braced so it nests inside records and arguments. The final arm must be
literally `true -> value`; it is the required default.

```cagara
orders : query { id = int, amount = float, status = string } = table "public" "orders"

main = orders & select {
    .id,
    bucket = case {
      .amount > 1000.0 -> "huge";
      .amount > 100.0 -> "big";
      true -> "small"
    }
  }
```

Rules:

- Conditions are tried top to bottom; the first true wins.
- Every condition is a non-null `bool`; a `maybe bool` needs `isTrue` or `coalesce`.
- Every value has one type; `ifThenElse` has the same rule.
- Arms share a phase: aggregate arms belong in `agg`, window arms in `select`.

### 4.6 Casts

Casts are named by their destination and are explicit:

| Call | From | To |
|---|---|---|
| `toInt x` | `float`, `decimal p s`, `string` | `int` |
| `toFloat x` | `int`, `decimal p s`, `string` | `float` |
| `toBool x` | `int`, `float`, `string` | `bool` |
| `toString x` | `int`, `float`, `decimal p s`, `date`, `timestamp`, `bool` | `string` |
| `toDate x` | `timestamp`, `string` | `date` |
| `toTimestamp x` | `date`, `string` | `timestamp` |
| `toDecimal p s x` | `int`, `float`, `string`, `decimal q t` | `decimal p s` |
| `tryInt x`, `tryFloat x` | `string` | `maybe int` / `maybe float` |
| `tryBool x` | `string` | `maybe bool` |
| `tryDate x`, `tryTimestamp x` | `string` | `maybe date` / `maybe timestamp` |
| `tryDecimal p s x` | `string` | `maybe (decimal p s)` |

`toInt` truncates a `float` or `decimal` toward zero (lossy for a decimal with a fractional part);
`toFloat` produces a 64-bit double and is the lossy conversion to binary floating point. Neither is
a round-trip; use `toString` to see the exact value. `toDecimal p s x` returns `decimal p s`, the
language's own exact scalar — not a `float` with a SQL type. `try*` returns `maybe`; handle it
(`coalesce 0 (tryInt .code)`). SQLite has no `TRY_CAST`, but the intrinsic does not need one: it
emits a validating expression instead, so `tryInt`, `tryFloat`, `tryBool` and `tryDate` compile
there. `tryTimestamp` is refused on SQLite, and `tryDecimal` is refused on PostgreSQL, SQLite and
BigQuery; `toDecimal` is refused on SQLite and BigQuery (§7.3).
`fromString`/`fromInt`/`fromFloat` are alternative spellings of the `to*` functions, named by
source; `fromString` is overloaded and often ambiguous.

### 4.7 Overloading, aliases, lists, and JSON

A name defined more than once, each definition with a signature, is an overload set. The checker
picks the candidate that fits the use. `+`, `-`, `*`, `/`, `sum`, `toInt`, etc. work this way.

```cagara
double : expr ?g ?r int -> expr ?g ?r int = x => x + x
double : expr ?g ?r float -> expr ?g ?r float = x => x + x

users : query { age = int, score = float } = table "public" "users"
main = users & select { a = double .age, b = double .score }
```

An overload replaces **types**, and two rules keep that honest — both are reported at the
definition, not at some call site far away:

- every definition of a name takes the **same number of parameters** (`f x` must have one meaning,
  however many definitions `f` has);
- no two definitions have the **same signature**. A repeat is not an overload: every use that fits
  it fits the first, so it can never be chosen. Type-variable names do not make a difference —
  `a -> ?a` and `b -> ?b` are the same signature.

The axes that *are* overloads are what the prelude uses: a narrower or wider type (`int`/`float`), a
nullable one (`a`/`maybe a`), a source type (`string`/`int` into `toInt`), and a phase (`expr`/value).

An expression that reads **no row** is also a value. A function like `yearOfDate` has one
signature — `yearOfDate : expr ?g ?r int` — and `yearOfDate .d` puts `d`'s column into the
expression's row, while `yearOfDate currentDate` leaves that row a variable, because nothing in it
refers to a column. A row
expression whose row is still unknown is read as its value wherever a scalar is expected:

```cagara
start : date = truncYear currentDate      -- a value: nothing here reads a row
y : int = yearOfDate currentDate           -- likewise
cutoff : date = addDays (-7) currentDate  -- so parametric helpers compose
```

That is why there is no second `date -> date` overload of `truncYear`. Adding one beside
`expr ?g ?r date -> expr ?g ?r date` makes the two candidates tie whenever a column's type is not yet
known, and the tie is a real ambiguity: only the row says whether `.d` is a `date` or a
`timestamp`. `x : int = .a` stays an error for the same rule read backwards — a column reference
*does* put a row into the expression, so it is not a value.

`(e : ty)` is a **type ascription**: the expression is checked against the type rather than
inferred. It is the only way to annotate below a definition or a lambda parameter, and it erases —
the SQL is the expression's own, since the type was already checked:

```cagara
t : query { a = int, s = string } = table "public" "t"

pinned = t & select { x = (.a : int) }         -- `int`, not an unknown
```

It is a check, not a cast: `select { x = (.s : int) }` on that same table is an error — "expected
int, found string" — in the words an unannotated mismatch gets. To convert, use a `to*` function
(`toInt .s`).

#### Lists, JSON, and lifting

`list a` is a value type too, not only a key list. A column can hold one, an aggregate can build
one, and a literal is one:

```cagara
t : query { id = int, n = int } = table "public" "t"

grouped = t & agg { k = group .id, xs = arrayAgg .n }        -- xs : list int
fixed   = t & select { threes = [1, 2, 3] }                  -- a list literal
twice   = t & agg { k = group .id, xs = arrayAgg .n }
            & select { k = .k, both = .xs <> .xs }           -- `<>` concatenates lists
sized   = t & select { n = listLength [1, 2, 3] }            -- 3
found   = t & select { y = listContains [1, 2, 3] 2 }        -- true
ordered = t & agg { k = group .id, xs = arrayAggBy [asc .n] .n }   -- the list, sorted
back    = t & agg { xs = arrayAgg .n } & unnest .xs          -- the rows again…
            & select { n = .value }                          -- …as `value`
lifted  = t & agg { k = group .id, xs = arrayAgg .n }
            & update { maybe_xs = just .xs }                     -- stand-in for a nullable column
            & select { k = .k, n = lift listLength .maybe_xs }   -- a maybe list, measured
```

`lift f x` applies `f` to the value inside a `maybe`: `nothing` stays `nothing`, `just v` becomes
`just (f v)` (`CASE WHEN x IS NULL THEN NULL ELSE f(x) END`). It is how a function over values is
used on a nullable column without a nullable overload of every function — `lift (parseDate
"%Y%m%d") .d` is a `maybe date` from a `maybe string`. `x` appears twice in the SQL, so bind an
expensive expression with a binding block first.

`arrayAggBy [asc .ts] .id` is the *ordered* list aggregate — `ARRAY_AGG(id ORDER BY ts)`. `arrayAgg`
has no order of its own, so its list is whatever the engine produced: unstable between runs, and
"the last three ids" cannot be said. The keys are the same `asc`/`desc` list `order` takes.
`arrayAggBy` takes its keys inside the call, so it cannot be combined with `filtered` or
`distinctAgg`: those rewrite the argument, and a key list is not an argument.

`listAt i xs` reads one element, counting from 1 like every SQL array subscript — `listAt 1 .xs` is
the first, and a position past the end is `nothing` rather than an error. `listLength` and
`listContains` measure and search a list. The array *type* is available on ANSI, PostgreSQL, DuckDB,
Trino, Presto, Athena, Spark, Databricks, ClickHouse and BigQuery; their spellings are the target's
(`size`/`collect_list`/`groupArray`, `element_at`, `has`,
`arrayMap`/`ARRAY_LENGTH`/`SAFE_OFFSET`, …). ANSI has no lambda, so
`listMap`/`listFilter` use standard ordered `UNNEST` and `ARRAY_AGG`; BigQuery
has no lambda either, so it uses correlated `ARRAY(SELECT …)` subqueries.
`filtered` over `arrayAgg` follows the same clause split as any filtered aggregate: on the FILTER
targets (§7.6) it is `ARRAY_AGG(x) FILTER (WHERE p)`; on BigQuery it is
`ARRAY_AGG(CASE WHEN p THEN x END IGNORE NULLS)`; on Spark/Databricks it is
`collect_list(CASE WHEN p THEN x END)`, and on ClickHouse `groupArray(CASE WHEN p THEN x END)`.
`unnest` is lowered everywhere the list type is (ANSI/PostgreSQL/DuckDB use a
LATERAL subquery, Trino `CROSS JOIN UNNEST`, ClickHouse `ARRAY JOIN`,
Spark/Databricks `LATERAL VIEW explode`). `arrayAggBy` on ClickHouse sorts a
collected tuple by its keys: an all-ascending key list uses `arraySort` and an
all-descending one `arrayReverseSort` (with a NULL-last flag, because reversing
would otherwise move the NULLs to the front); a mixed `asc`/`desc` list ranks each
key's sorted distinct values and sorts once by those rank tuples, negated for a
descending key, so both directions and NULLS LAST fit one sort. Spark and
Databricks sort collected structs with a comparator, so they take any mix. `arrayAgg` (unordered)
works everywhere the type does.

`json` is an opaque JSON value. The list-facing pair is:

```cagara
t : query { xs = list int } = table "public" "t"

document = t & select { js = listToJson .xs }                -- a JSON array value
elements = t & select { back = jsonToList (listToJson .xs) } -- maybe (list json)
```

`listToJson` is the target's array-to-JSON constructor (`to_jsonb`, `to_json`,
`TO_JSON`, `CAST(… AS JSON)`, `toJSONString`). `jsonToList` answers `just` the
element list when the value is a JSON array and `nothing` when it is valid JSON
but not an array; the elements are `json` values, not decoded scalars. An invalid
JSON value is the target's own error, the same way `parseDate` is strict.
Spark/Databricks and ClickHouse can build the JSON value but cannot read it back
as a nullable array of JSON values, so `jsonToList` refuses there; ANSI has no
JSON value and refuses both.

`listMap f xs` applies `f` to every element, `listFilter p xs` keeps the elements where `p`
holds, and `listFlatMap f xs` concatenates the lists `f` returns, all in the list's order:

```cagara
t : query { id = int, xs = list int, factor = int } = table "public" "t"

doubled = t & select { ys = listMap (x => x * 2) .xs }
scaled  = t & select { ys = listMap (x => x * .factor) .xs }   -- the closure reads the row
large   = t & select { ys = listFilter (x => x > 10) .xs }
twice   = t & select { ys = listFlatMap (x => [x, x]) .xs }
```

The function is compile-time Cagara, applied to a symbolic element, so it can be a lambda, a
prelude function, or the caller's own definition. The body may read the enclosing row. PostgreSQL
has no lambda, so it lowers to a subquery over the list's indexes (ordered, and `'{}'` for an empty
list); DuckDB lowers to `list_transform`/`list_filter`/`flatten`. `listFlatMap` uses a native flatten of an
array of arrays (or PostgreSQL's/ANSI's ordered `UNNEST ... WITH ORDINALITY`), and
BigQuery expands the inner list with a second correlated `UNNEST` inside
`ARRAY(SELECT …)`. A list built by an aggregate in the same
stage is refused — put `agg` in one stage and the list function in the next, so the array is a
column.

`unnest` expands each row once per
element, keeping the other columns (the SQL is a `CROSS JOIN LATERAL`, so they repeat) and naming the
element `value`. That name is fixed, so a row that already has a `value` is refused: two columns of
the same name would make the second unreachable. `listContains` takes a list *value* (a column, an
`arrayAgg` result, or a literal); `inList` takes a literal member list.

The SQL follows the dialect: `ARRAY[1, 2, 3]`, `ARRAY_AGG(n)` and `a || b` on PostgreSQL;
`list_value(1, 2, 3)`, `list(n)` and `list_concat(a, b)` on DuckDB. A dialect with no array type
(SQLite, MySQL, T-SQL, Snowflake, Oracle, Redshift, Hive, StarRocks) **refuses** a construct that has
to spell an array — a list literal, `arrayAgg`/`arrayAggBy`, `unnest`, `listLength`, `listContains`,
`listAt`, `listMap`/`listFilter`/`listFlatMap`, `listToJson` — naming the construct and the target, so
a `list` is never silently rewritten as JSON text. A bare `list` column selected straight through
(`SELECT id, xs FROM …`) is emitted as the column and is not refused; the database column is the
source of truth for it.

An alias is a definition whose body is another name; it carries overloading with it:

```cagara
s = sum
u = upper
```

Each use re-selects the overload, so `s .amount` and `s .id` may pick different candidates. This is
an ordinary definition, not a second syntax for a stage: the prelude's `join` and `lookupJoin` are
aliases of `innerJoin` and `leftJoin`, and `semiJoin`/`antiJoin` are equations over `markExists`
(§5.9).

### 4.8 Composition and pipeline values

A stage is any function from a query to a query. It can be named, composed, or written inline:

```cagara
users : query { id = int, age = int } = table "public" "users"

public_ids = select {.id} >>> where (.id > 1)
adults = users & (q => where (.age > 18) q)
main = users & public_ids
```

`f >>> g` applies `f` first, then `g`; `f <<< g` applies `g` first. A composed stage binds tighter
than `&`, so no parentheses are needed around `f >>> g` in `q & f >>> g`; use parentheses when the
composition contains a pipeline.

---

## 5. Query stages and their expression constructors

Every stage takes the query **last**, so `q & stage` and `stage q` are the same. The table lists the
signature, the output row, and the constraints. Rows from `inList` onward are expression
constructors used *inside* stages, not query stages themselves.

| Stage | Signature | Output row | Key rules |
|---|---|---|---|
| `table "s" "t"` | `string -> string -> query ?r` | declared row | closed annotation mandatory |
| `values rows` | `list (row (mapValue (expr ?g ?z) ?r)) -> query ?r` | the records' row | every field constant; every row names the same columns in the same order |
| `where p` | `expr col ?r bool -> query ?r -> query ?r` | same as input | `p` row-phase, non-null `bool` |
| `requirePresent .k` | `columnLabel ?k (maybe ?a) -> query ?r -> query (present ?k ?r)` | input, `k` non-null | `k` is a direct nullable column |
| `select f` | `row (mapValue (expr win ?r) ?s) -> query ?r -> query ?s` | exactly `f`'s fields | fields row/win/const; no aggregates |
| `update f` | `row (mapValue (expr win ?r) ?s) -> query ?r -> query (merge ?r ?s)` | input overlaid by `f` | right-wins; new names append |
| `agg ?f` | `row (mapValue (expr agg ?r) ?s) -> query ?r -> query ?s` | exactly `f`'s fields | each field `group` or aggregate/const |
| `order ks` | `list (sortkey ?r) -> query ?r -> query ?r` | same as input | row-phase keys; NULLs last |
| `limit n` | `expr col ?r int -> query ?r -> query ?r` | same as input | non-negative literal/constant |
| `offset n` | `expr col ?r int -> query ?r -> query ?r` | same as input | non-negative literal/constant |
| `distinct` | `query ?r -> query ?r` | same as input | deduplicates the whole row |
| `omit "c"` | `symbol ?k -> query ?r -> query (removeKey ?k ?r)` | input without `c` | key is a literal |
| `prefix "p"` | `symbol ?k -> query ?r -> query (keyMap (prependSym ?k) ?r)` | every name prefixed | key is a literal |
| `suffix "s"` | `symbol ?k -> query ?r -> query (keyMap (appendSym ?k) ?r)` | every name suffixed | key is a literal |
| `rename "to" "from"` | `symbol ?to -> symbol ?from -> query ?r -> query (keyMap (renameSym ?to ?from) ?r)` | input with `from` renamed to `to` | both labels are literals; `to` must not exist, `from` must |
| `unnest xs` | `expr col ?r (list ?a) -> query ?r -> query (merge ?r { value = ?a })` | input plus `value = ?a` | the element is named `value`; a row that already has `value` is refused |
| `innerJoin q p` | `query ?s -> expr col (join ?r ?s) bool -> query ?r -> query (joinOverlay ?r ?s)` | left row, then the right's columns; a shared name becomes `right_<name>` | predicate uses `.<`/`.>`; a shared name keeps both, the right one renamed `right_<name>` |
| `join q p` | `innerJoin` under SQL's own name | same | alias; same rules |
| `leftJoin q p` | same, result right side nullable | `joinOverlay ?r (mapValue (AsNullable) ?s)` | right columns `maybe` |
| `lookupJoin q p` | `leftJoin` under a lookup name | same as `leftJoin` | alias of `leftJoin`; a right side with several rows per key still multiplies left rows — aggregate it first; `requirePresent .k` narrows a matched column |
| `rightJoin q p` | same, result left side nullable | `joinOverlay (mapValue (AsNullable) ?r) ?s` | left columns `maybe` |
| `fullJoin q p` | same, both sides nullable | both sides nullable | both sides `maybe` |
| `crossJoin q` | `query ?s -> query ?r -> query (joinOverlay ?r ?s)` | left row, then the right's | every pair, one from each side |
| `semiJoin q p` | `query ?s -> expr col (join ?r ?s) bool -> query ?r -> query (removeKey "exists" (merge ?r { exists = bool }))` | left only | rows with a match, no new columns; a prelude equation (`markExists`, `where`, `omit`), not a primitive |
| `antiJoin q p` | same | left only | rows without a match |
| `markExists q p` | `query ?s -> expr col (join ?r ?s) bool -> query ?r -> query (merge ?r { exists = bool })` | the left row plus `exists = bool` | the column *replaces* one of that name |
| `union q2` | `query ?b -> query ?a -> query ?a` | the subject's row | deduplicates; the two rows are separate variables, and `Cons::Set` requires the operands to match |
| `unionAll q2` | same | left row | keeps duplicates |
| `intersect q2` | same | left row | deduplicates |
| `except q2` | same | left row | deduplicates |
| `inList [..] e` | `list ?a -> expr col ?r ?a -> expr col ?r bool` | `bool` | first argument is a literal list, not a column; members homogeneous |
| `asc e`, `desc e` | `expr col ?r ?a -> sortkey ?r` | sort key | only inside `order`/spec; one-line equations over `sortKey` |
| `sortKey "asc" e` | `symbol ?k -> expr col ?r ?a -> sortkey ?r` | sort key | the direction is a label; `asc`/`desc` pass it |
| `group e` | `expr col ?r ?a -> expr agg ?r ?a` | aggregate key | only inside `agg` |
| `grouping "rollup" e` | `symbol ?k -> expr col ?r ?a -> expr agg ?r (maybe ?a)` | group key with subtotals | the shape is a label; `rollup`/`cube` are equations over it |
| `rollup e`, `cube e` | `expr col ?r ?a -> expr agg ?r (maybe ?a)` | group key with subtotals | `grouping "rollup"`/`grouping "cube"` as functions; see §5.4 |

`row (mapValue (expr ?g ?r) ?s)` is a record of expressions, not an expression
returning a record. The map preserves labels and wraps each value type from `?s`
in `expr ?g ?r`. The inferred `?g` is the least phase shared by the fields:
constants alone give `const`, ordinary column expressions give `col`, and adding
a window to those fields gives `win`. In a parameter type the phase says what
the consumer accepts: `select` and `update` check at `win`, so a scalar field
can be used unchanged. `agg` checks at `agg`, admitting constants and aggregates
but not ungrouped column expressions.

Nullable keys: `asc`, `desc`, `sortKey`, `group`, `grouping`, `rollup` and `cube` each have a second
overload taking `expr col ?r (maybe ?a)`, so a nullable sort or group key works directly. `grouping`
accepts only `"rollup"` and `"cube"` as its shape label.

### 5.1 `table`

```cagara
users : query { id = int, name = string, deleted_at = maybe timestamp } =
  table "public" "users"

main = users
```

Two string literals: schema and table. The schema may be `""` (`table "" "t"` emits `FROM t`). The
annotation is not checked against a live database; it is the source of truth. Each field must have a
concrete SQL value type, including inside `maybe` and `list`. A table without a closed annotation
fails with “the columns ... are unknown”.

### 5.1.1 `values`

`values` is a table whose rows are written out. It is a source, not a stage: it
takes no query, and the row it produces is the records' own row.

```cagara
people = values [
    { id = 1, name = "ada", score = 9.5 },
    { id = 2, name = "bob", score = 7.0 }
  ]

none : query { id = int } = values []

main = people & where (.score > 8.0) & select { .id, .name }
```

The row is inferred from the records, so the annotation is optional. All rows
must name the same columns in the same order; a different name is a type error
at the row that differs. An empty list has no row of its own, so it needs the
annotation — `values []` alone fails with "the columns ... are unknown".

Every field is data, not an expression over a table: a column reference,
aggregate, or window function is refused when the query is compiled. Calls that
only build a constant are allowed, which is how a typed literal is written:
`toDate "2025-01-01"` for a `date`, `toDecimal 10 2 1.5` for a
`decimal 10 2`, and `nothing`/`just 1` for a nullable column. A literal itself
does not widen to the annotation (`{ d = "2025-01-01" }` is a `string`), the
same as a `select` field.

On Trino/Presto/Athena, PostgreSQL and DuckDB the compiler emits the target's
table-valued `VALUES` constructor:

```sql
SELECT t1.id, t1.name FROM (VALUES (1, 'ada'), (2, 'bob')) AS t1("id", "name")
```

Every other target reads the portable form, one `SELECT` per row joined by
`UNION ALL`, because ANSI has no table-valued `VALUES` constructor that all of
them share. An empty table is one all-NULL row with the declared types and
`WHERE 1 = 0` on every target. A literal whose natural type differs from the
column's (a `nothing`, for instance) is cast, so the SQL column has the declared
type.

A `list` column needs at least one non-NULL row: the SQL array type of an
all-NULL or empty list column cannot be spelled portably, so that table is
refused with a message saying so.

### 5.1.2 Reading rows from a data file

`values (csv "data/ids.csv")` is the same table, with its rows taken from a file.
Four readers name a format — `csv`, `json`, `toml` and `yaml` — and each takes
one string literal: the file's path, resolved against the directory of the file
that writes the call, exactly as `import` is.

```cagara
ids = values (csv "data/ids.csv")

main = ids & where (.cino == "170290003760669") & select { .cino }
```

The reader yields the records themselves, not a table: it is what `values`
takes as its argument. The compiler reads the file and replaces the call with
those records, so everything after that point is ordinary `values`: the columns and their types
are inferred, the table fuses, joins and aggregates like any other, and the rows
are embedded in the SQL. The file is never read at run time. No annotation is
needed; one that is written is checked against the inferred row like any other
`values` annotation.

What each format means for a cell:

| reader | shape | a cell |
|---|---|---|
| `csv` | a header record, then one record per row | always `string`; an empty unquoted cell is `nothing`, a quoted empty cell (`""`) is the empty string; in a one-column file a blank line is a row whose cell is `nothing` |
| `json` | an array of objects | `int`, `float`, `bool`, `string`, `nothing` (`null`), or a `list` |
| `toml` | one array of tables, under any key (`[[row]]`) | as JSON; a TOML datetime is a `string` |
| `yaml` | a sequence of mappings | as JSON; booleans are `true`/`false` only, so `y` and `on` are strings |

CSV carries no type, and the compiler does not guess one: a column of account
numbers stays `string` because `"00123"` and `123` are different accounts.
Convert where the query needs a number or a date with `toInt`, `toFloat`,
`toDate` or `toTimestamp`.

The rest is one rule for every format:

- The columns are the header, or the union of the objects' keys in first-seen
  order. A key missing from one object is `nothing` in that row.
- A column with a `nothing` is a `maybe`; its other values are `just x`, as if
  written by hand. A column that is `nothing` in every row has no type to infer,
  so annotate the definition:
  `t : query { note = maybe string } = values (json "rows.json")`.
- A column that holds a whole number in one row and a fractional one in another
  is `float`. A column that mixes text with numbers, or a list with a scalar, is
  refused: a column has one type.
- A cell that is an array is a `list`. An empty array is refused — the language
  cannot write a list with no element type — and an object inside a cell is
  refused: a column holds scalars or lists of them.
- A column name must be an identifier (`party`, `_id`, `case`); rename a header
  like `customer number` in the file.
- The path is a literal, and the names are call forms rather than prelude
  functions: a module that defines its own `csv` shadows the reader in that
  module.

A file that does not exist, cannot be read, or does not parse is a diagnostic at
the call, naming the resolved path and the row or column when there is one:

```text
q.cagara:1:13: error: cannot read csv data file `data/ids.csv` (resolved to
  `/work/data/ids.csv`): No such file or directory (os error 2)
```

The file is a source of the query: `cagara` and `cagara build` re-read it on the
next run, and the language server re-reads it on the next save or watched-file
event.

### 5.1.3 `param`

`(param "name" : t)` is a value the **run** supplies: the string is the
parameter's name and the ascription is its type.

```cagara
orders : query { id = int, amount = float, created_at = date } = table "public" "orders"

main =
  orders
  & where (.created_at >= (param "since" : date))
  & where (.amount > (param "floor" : float))
```

A literal-mode compile substitutes the values the flags give, so the SQL is
finished:

```sh
cagara q.cagara --param since=2024-01-01 --param floor=10.5
-- main
SELECT ... WHERE (created_at >= '2024-01-01') AND (amount > 10.5);
```

With `--bind` the uses become the target's placeholders and the statement
reports what the host has to supply:

```sh
cagara q.cagara --bind --dialect postgres
-- main
-- params: $1 since : date, $2 floor : float
SELECT ... WHERE (created_at >= ($1)) AND (amount > ($2));
```

Rules:

- Write the ascription. The checker leaves an unconstrained parameter's type
  open, and the compiler refuses an open type rather than guessing
  (`a param needs a type the compiler can see`).
- One name takes one type: the host supplies one value, so two uses that
  disagree are an error.
- A `--param` value must be an `int`, `float`, `bool`, `string`, `date` or
  `timestamp`. A `list`, `json`, `maybe` or `decimal` parameter is only
  available under `--bind`, where the host supplies it.
- Under `--bind`, a parameter cannot stand where the SQL needs a literal:
  `limit`/`offset` take a compile-time count, so `limit (param "n" : int)` is
  refused. Use it in a predicate, or inline the value with `--param`.
- `--bind` and `--optimize` cannot be combined: the optimizer may remove or move
  a placeholder, and the host supplies values by position.

### 5.2 `where`

```cagara
users : query { id = int, age = int, active = bool } = table "public" "users"

main = users & where (.age >= 18 && .active)
```

`where` sees the row produced by the previous stage. A predicate may not **construct** an aggregate or
a window, and it is a non-null `bool`. A nullable condition is refused rather than silently read as
"NULL means false": that reading is SQL's three-valued filter, and it is a decision about the data, so
the program says it. `whereTrue p` is that filter; `where (isTrue p)` is the same choice made inline.

```cagara
t : query { id = int, flag = maybe bool } = table "public" "t"

main = t & whereTrue .flag          -- WHERE flag
-- main = t & where .flag            -- refused: a condition here must be a non-null `bool`, and this one is a `maybe bool`
-- main = t & where (isTrue .flag)   -- also fine: WHERE COALESCE(flag, FALSE)
```

The distinction matters most over an aggregate, where it decides whether a NULL group survives. `sum`
is `maybe`, so `.total > just 100` is a `maybe bool`:

```cagara
t : query { id = int, n = maybe int } = table "public" "t"

by_id = t & agg { k = group .id, total = sum .n }

kept = by_id & whereTrue (.total > just 100)   -- HAVING SUM(n) > 100
-- wrong = by_id & where (coalesce 0 .total > 100)  -- HAVING COALESCE(SUM(n), 0) > 100; keeps a NULL-sum group
```

`whereTrue` passes the predicate through, so this costs no `COALESCE` in the emitted SQL: the first is
`HAVING SUM(n) > 100`, and only an explicit `isTrue` adds the wrapper.

### 5.3 `select` and `update`

`select` **replaces** the row with exactly the listed fields. `update` **merges** over the row:
existing names keep their position and take the new value; new names append; unmentioned columns
pass through.

```cagara
users : query { id = int, name = string, age = int } = table "public" "users"

picked = users & select { id = .id, label = upper .name }     -- id, label
merged = users & update { age = .age + 1, display = .name }   -- id, name, age, display
```

`select {.a, .b}` is shorthand for `{a = .a, b = .b}`. To rename, write `new = .old`. To drop a
column, use `omit`; `select` is a whitelist that fails closed when the schema grows.

### 5.4 `agg`

`agg` declares the output row. Each field is a grouping key (`group expr`, `rollup e`, `cube e`, or
`grouping "rollup"|"cube" e`), an aggregate expression, or a constant. If no field is grouped, the
result is one row for the whole input.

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

Rules:

- Ungrouped bare columns are rejected: `agg { n = count, name = .name }` fails.
- Aggregates do not nest: `sum (sum .amount)` fails. Use an earlier `agg`.
- Aggregates belong only in `agg`; `select { x = sum .amount }` fails.
- A later `agg` may aggregate the previous `agg`'s output; that is a separate stage, not nesting.
- `sum`, `avg`, `min`, `max` return `maybe`. `count`, `countOf`, `countDistinct` return `int`. A
nullable column needs no separate name: `sum` accepts `int`, `float`, `decimal p s` and their
`maybe` forms, and every overload emits the same `SUM(x)`.
- A nullable column goes to the same aggregate — `sum .m` is `maybe int`, and `countOf .m`
  counts the non-null values. Coalescing first changes `avg`/`min`/`max`.
- An aggregate is a **value**, so three combinators modify one instead of a name per
  combination. `filtered p a` keeps only the rows `p` keeps, `distinctAgg a` makes the
  argument distinct, and `over spec a` is the same aggregate as a window:

  ```text
  & agg {
      total = sum .amount,                                    -- SUM(amount)
      paid  = filtered (.status == "paid") (sum .amount),     -- SUM(amount) FILTER (WHERE …)
      who   = distinctAgg (countOf .user_id),                 -- COUNT(DISTINCT user_id)
    }
  ```

  They compose: `distinctAgg (filtered p (sum .x))` is `SUM(DISTINCT x) FILTER (WHERE p)`, and
  needs no name of its own. The predicate is a non-null row-phase `bool` with no aggregate or
  window. `FILTER (WHERE p)` is the usual spelling; MySQL, T-SQL, BigQuery, Spark, ClickHouse,
  Oracle, Databricks, Hive and StarRocks get `CASE WHEN p THEN x END` inside the argument instead.
  When every aggregate shares one predicate, use `where` before `agg` instead.
- A filter after `agg` is the aggregate's `HAVING` — the same `where`, in the clause where it
  belongs. It stays an outer `WHERE` over a derived table when something that runs *after* grouping
  sits in between: a window, `distinct`, `limit`/`offset`.
- A window may read an aggregate's output in a later `select`; a window field in `agg` is rejected.
- **Subtotals:** `rollup e` and `cube e` are grouping keys whose type is `maybe a` — the subtotal
  rows have NULL there. `agg { region = rollup .region, revenue = coalesce 0.0 (sum .amount),
  n = count }` emits `GROUP BY ROLLUP(region)`; `cube` groups every subset of its keys. A plain
  `group` beside them groups within the subtotals. SQLite and MySQL have no grouping sets, so the
  compiler enumerates the sets as `UNION ALL`ed aggregates there; `rollup`/`cube` compile on every
  target. Label a NULL subtotal key by wrapping the same `rollup`/`cube` expression in
  `coalesce`/`??` — `label = coalesce "all regions" (rollup .region)` — or compute the label in a
  later `select`/`update`; `lift` does not turn a NULL subtotal key into a label inside `agg`.

Correct grouped report:

```cagara
orders : query { id = int, user_id = int, amount = float } = table "public" "orders"

main = orders & agg {
    user_id = group .user_id,
    total = coalesce 0.0 (sum .amount),
    n = count
  }
```

Different aggregates over different row subsets in one pass:

```cagara
orders : query { id = int, user_id = int, amount = float, status = string } =
  table "public" "orders"

main = orders & agg {
    user_id = group .user_id,
    paid = filtered (.status == "paid") (sum .amount),
    refunded = filtered (.status == "refunded") (sum .amount),
    n_paid = filtered (.status == "paid") count
  }
```

`filtered` keeps the type of the aggregate it modifies: `filtered p (sum .x)` is
`maybe`, `filtered p count` is non-null `int`. A group with no matching row is
`NULL` for the value aggregates and `0` for the counts — SQL `FILTER`'s
behaviour, without the clause.

### 5.5 `order`, `limit`, `offset`, `distinct`

```cagara
orders : query { id = int, amount = float, created_at = date } = table "public" "orders"

main =
  orders
  & order [desc .amount, asc .id]
  & offset 40
  & limit 20
```

- `order` takes a list of `asc`/`desc` keys; keys are expressions over the current row. Every key
  says its direction — there is no bare-key-means-ascending form, so `order [.a]` is an error and
  `order [asc .a]` is the only way to say it. Wrap a compound key in parentheses:
  `order [asc (coalesce 0 .x)]`; application binds tighter than operators, so `asc .x + 1` parses
  as `(asc .x) + 1` and is a type error.
- NULLs sort **last** in both directions. `nullsFirst (asc .m)` puts them first, and `nullsLast`
  states the default; both wrap a *direction*, so `nullsFirst .m` is an error — where NULLs go
  depends on the direction the default already chose. Where the target supports `NULLS LAST`, the
  SQL says so; where it does not (MySQL, T-SQL), the backend emits a leading
  `CASE WHEN x IS NULL THEN 1 ELSE 0 END` key that gives the same order.
- A second `order` sorts rows that are already sorted, so its keys lead and the earlier ones become
  tiebreakers: `order [asc .a] & order [desc .id]` is `ORDER BY id DESC, a`.
- `limit` and `offset` take an integer literal, a definition that is an integer constant, or an
  expression over literals that folds to one — `limit (2 + 3)` is `LIMIT 5`. An expression that
  reads a column cannot be a count. They do not order by themselves. **Their order in the pipeline
  matters**, because each acts on what the one before it returned: `& offset 40 & limit 20` skips
  forty rows and then takes twenty (rows 41 to 60), while `& limit 20 & offset 40` takes twenty rows
  and then skips forty of those — nothing. The compiler folds the second into `LIMIT 0` and warns
  about the `limit` before `offset`, so the SQL says what the pipeline meant.
- `distinct` deduplicates the whole row; it is the only deduplicating stage besides `union`,
  `intersect`, and `except`. A `distinct` cannot follow an `order` whose key the projection dropped
  — `order [asc .ts] & select { .name } & distinct` is an error, because SQL refuses to sort a
  deduplicated projection by a column it no longer has, and keeping the key to sort by it would
  dedupe on a wider row instead.


### 5.6 `omit`, `prefix`, `suffix`, `rename`

```cagara
users : query { id = int, name = string, password_hash = string } =
  table "public" "users"

no_secret = users & omit "password_hash"
prefixed = users & prefix "u_"
suffixed = users & suffix "_v2"
renamed = users & rename "display_name" "name"

main = no_secret & select { .id, .name }
```

- `omit` drops exactly one column; chain for more.
- `prefix`/`suffix` rename every column; later stages use the new names.
- `rename "to" "from"` renames one column and keeps the others; the new name comes first. It is one
  stage, so a missing `from` or an existing `to` is an error, unlike `update` (which would silently
  add or overwrite). `rename` also works on a column an `agg` produced.
- `omit`, `prefix`, `suffix` and `rename` take literal labels. A helper may take the label as a
  parameter (`addPrefix = p => q => q & prefix p`, used as `t & addPrefix "x_"`), because the
  parameter is bound to a literal at the call site. A `string`-typed definition or computed
  expression is **not** a `symbol` and is rejected.
- `select` (whitelist) and `omit` (blacklist) have opposite behaviour when the schema changes; pick
  deliberately.

### 5.7 Joins

The predicate **must** name the side of every column: `.<x` is the left input, `.>x` the right.
Plain `.x` is an error inside a join predicate.

```cagara
users : query { id = int, name = string } = table "public" "users"
orders : query { id = int, user_id = int, amount = float } = table "public" "orders"

main =
  users
  & innerJoin (orders & select { user_id = .user_id, order_id = .id, amount = .amount })
      (.<id == .>user_id)
  & select { .id, .name, .order_id, .amount }
```

`users` and `orders` both have `id`, so the merged row cannot carry two columns with the same name.
The right one is **renamed** to `right_id` rather than dropped, so nothing is lost and
`select { .id, .right_id }` reads both. A `select` on the operand is still worth writing when you
want a different name or want to drop the unused columns — it renames `orders.id` to `order_id` —
but it is a readability choice, not a requirement.

| Named | SQL | Keeps |
|---|---|---|
| `innerJoin q p` | `INNER JOIN` | matching rows only |
| `join q p` | `INNER JOIN` | alias of `innerJoin`; matching rows only |
| `leftJoin q p` | `LEFT JOIN` | all left rows |
| `lookupJoin q p` | `LEFT JOIN` | alias of `leftJoin`; all left rows |
| `rightJoin q p` | `RIGHT JOIN` | all right rows |
| `fullJoin q p` | `FULL JOIN` | all rows from both; emulated on the MySQL family |
| `crossJoin q` | `INNER JOIN … ON TRUE` | every pair, one from each side |
| `markExists q p` | `EXISTS` as a column | the left row plus `exists = bool` |
| `semiJoin q p` | `WHERE EXISTS` | left rows with a match (left columns only) |
| `antiJoin q p` | `WHERE NOT EXISTS` | left rows with no match (left columns only) |

Output columns: left input's columns, then the right input's — including the ones the left also has,
under a renamed key.

A name **both** sides have is **renamed**: the left keeps it and the right becomes
`right_<name>`, so two tables that both have an `id` can be joined and both ids read. `.<x`/`.>x`
name the inputs only inside the predicate, so a dropped column would be unreachable — there is
nothing to warn about because nothing is lost:

```cagara
users : query { id = int, name = string } = table "public" "users"
orders : query { id = int, user_id = int, amount = float } = table "public" "orders"

main = users & innerJoin orders (.<id == .>user_id)
             & select { .id, .name, .right_id, .amount }
```

A name already taken is prefixed again (`right_right_id`) rather than numbered: `id_2` says nothing
about why, and its number depends on how many joins came before.

`select` renames and drops, `update` overwrites and appends, and `rename "to" "from"` moves one
column while keeping the others; any of them reshapes an operand, and the outer joins (`leftJoin`,
`rightJoin`, `fullJoin`) all take the same reshaped operand.

After a left/right/full join, the nullable side's columns become `maybe` (never doubly so). A join
predicate sees each input's row as it is: this join adds no nullability to its own predicate, so a
`leftJoin` predicate reads non-null columns. In a *chained* join, a key that is already `maybe`
from an earlier outer join stays `maybe`; comparing it needs `isTrue` or `eqMaybe` — for example
`leftJoin c (isTrue (.<bid == just .>bid2))`. Do not coalesce a NULL key to `0`: that matches a
NULL-extended row to a real row whose key is 0. `.<` and `.>` are valid **only** inside the
predicate; after the join refer to `.x`, and a name both sides had is the left column — the right
one is `right_<name>`.

`lookupJoin` is `leftJoin` and nothing else: a right side with more than one row per key still
multiplies left rows. Aggregate the right side to one row per key first; when only matched rows
should survive, narrow a nullable right column with `requirePresent .k` (or filter with
`where (isNotNull .k)`).

Filtering the nullable side is a semantic choice. `where (isNotNull .amount)` drops the unmatched
rows; omit it to keep them. A comparison such as `where (.amount > 0.0)` is a type error until the
value is handled (`coalesce`, `??`, `isTrue`). `countOf` accepts the nullable column directly: it is
SQL `COUNT(x)` over the null-extended side, so it counts matched rows and is never NULL:

```cagara
users : query { id = int } = table "public" "users"
orders : query { user_id = int, amount = float } = table "public" "orders"

main =
  users
  & leftJoin orders (.<id == .>user_id)
  & agg {
      id = group .id,
      matched = countOf .user_id
    }
```

A join input may be any query; parenthesize a pipeline on the right:

```cagara
users : query { id = int } = table "public" "users"
orders : query { user_id = int, amount = float } = table "public" "orders"

main =
  users
  & leftJoin (orders & where (.amount > 10.0)) (.<id == .>user_id)
  & select { .id, .amount }
```

### 5.8 Set operations

Both operands must have the same columns — the same names with the same types, matched **by name**,
so the operand order may differ. The result keeps the **subject's** columns and their **column
order** — the subject is the last argument, i.e. the query the pipeline supplies, and the one written
first in the source. Row order is not promised; add an `order` stage if it matters.

```cagara
a : query { id = int, name = string } = table "public" "a"
b : query { id = int, name = string } = table "public" "b"

main = a & except b      -- a EXCEPT b
```

| Function | Meaning | Duplicates |
|---|---|---|
| `union b a` | `a UNION b` | removed |
| `unionAll b a` | `a UNION ALL b` | preserved |
| `intersect b a` | `a INTERSECT b` | removed |
| `except b a` | `a EXCEPT b` | removed |

A stage takes its subject **last** (`except b a` reads "except `b`, from `a`"), and for a set
operation the subject is the left operand, so `a & except b` and `except b a` are the same query.
Only `except` and `intersect` make operand order observable. There is no `INTERSECT ALL` or
`EXCEPT ALL`.

### 5.9 Named stages, no symbolic aliases

Every stage is a named definition, usually applied with `&` (`q & where p`); direct application
(`where p q`, `except b a`) is the same call, since `&` is just reverse application (§4.1). There is
no `&?`-style alias family and no `?`/`<?`/`?>`/`<?>` join symbols — those are not Cagara syntax
(`a ? b` is a parse error). The only
alternative spellings are ordinary prelude definitions with the same meaning:

- `join` is `innerJoin`, and `lookupJoin` is `leftJoin`; `crossJoin s` is `innerJoin s true`.
- `semiJoin` and `antiJoin` are equations over `markExists`, `where` and `omit`, not primitives.
- `rename` is its own stage (§5.6).

Use the named stage (`innerJoin`, `leftJoin`) in generated code; `join`/`lookupJoin` exist for
queries read from SQL, and are aliases rather than a second grammar.

The pipeline therefore reads:

```text
main = users & where .active & order [asc .name] & limit 10
main = users & innerJoin orders (.<id == .>user_id)
```

The column still keeps its leading dot (`.name`). A bare `name` would have to be a definition — the
prelude alone defines a couple of hundred lowercase names, and `id`, `count`, `order`, `group`, `min`,
`max`, `left` and `right` are all among them, so implicit column names would silently mean a
function on the tables that matter most.

Three more expression operators: `$` (application, loosest of all), `<<<` (composition backwards),
and `<>` (combine — string concatenation, first-present on `maybe string`, concatenation on `list`;
§4.2, §4.7). `++` is plain string concatenation.

---

## 6. Semantics: rows, phases, nulls

### 6.1 Row changes

| Stage | Output row |
|---|---|
| `where`, `order`, `limit`, `offset`, `distinct` | input row unchanged |
| `select f` | exactly the fields of `f`, in order |
| `update f` | input row with `f` overlaid: existing positions kept, new names appended |
| `agg ?f` | exactly the fields of `f` |
| `omit "c"` | input row minus `c`, order kept |
| `prefix "p"` / `suffix "s"` | all names rewritten, order and types kept |
| `rename "to" "from"` | input row with `from` renamed to `to`, order kept |
| `unnest xs` | input row plus `value` (the element type) |
| `innerJoin` / `join` | left row, then the right's columns; a shared name on the right becomes `right_<name>` |
| outer join (`leftJoin`/`lookupJoin`/`rightJoin`/`fullJoin`) | same, nullable side's types wrapped in `maybe` |
| `crossJoin` | inner-join row: left row, then the right's other columns |
| `markExists` | left row plus `exists = bool` (replaces a column of that name) |
| `semiJoin`, `antiJoin` | left row only |
| set operation | left operand's row |

A name introduced by `select`/`update` is visible to every **later** stage, not to fields in the same
record. A dropped name is invisible later and is reported with “no column”.

### 6.2 Phases

| Construct | Allowed phase |
|---|---|
| `where` predicate | Row |
| `select`/`update` field | Row, Win, or Const |
| `agg` field | Agg or Const; a grouping key (`group`, `rollup`, `cube`, `grouping`) is Row |
| `order` key | Row only |
| window `partition`/`order` key | Row only (scalar expressions allowed; no aggregates/windows) |
| join predicate | Row over the two join inputs |
| `limit`/`offset` | Const int |
| set operands | queries with equal rows |

The practical rule: **if a value is an aggregate or a window, give it its own stage**. A filter on an
aggregate follows `agg`; a filter on a window follows a `select` that names it.

### 6.3 Nullability

`maybe a` means a value that may be SQL `NULL`. A type variable in a signature means non-null, so
operators require non-null operands.

Where `maybe` comes from:

| Source | Result |
|---|---|
| column declared `maybe` | `maybe` |
| nullable side of left/right/full join | that side's columns `maybe` |
| `sum`, `avg`, `min`, `max` — filtered or not | `maybe` (empty/all-null input) |
| `lag`, `lead`, `firstValue`, `lastValue` | `maybe` (a NULL at the partition edge) |
| `over spec` of a `maybe`-returning aggregate | `maybe` |
| `over spec count`, `rowNumber`, `rank`, `denseRank`, `ntile` | non-null `int` |
| `count`, `countOf`, `countDistinct`, `filtered p count` | non-null `int` |
| `isNull`, `isNotNull`, `isTrue` | non-null `bool` |
| `try*` casts | `maybe` |

Handling:

| Call | Meaning |
|---|---|
| `x ?? default` / `coalesce default x` | use `default` if `x` is NULL |
| `nothing` | SQL NULL at any `maybe` type |
| `just x` | treat non-null `x` as nullable (does not create NULL) |
| `nullIf x y` | NULL when `x == y` |
| `isNull x`, `isNotNull x` | tests, non-null `bool` |
| `isTrue x` | nullable bool, NULL becomes false |
| `eqMaybe x y` | nullable equality; two NULLs are equal |
| `lift f x` | apply `f` to the value inside a `maybe`: `nothing` stays `nothing`, `just v` becomes `just (f v)` (§4.7) |

Examples:

```cagara
users : query { id = int, score = maybe int } = table "public" "users"
orders : query { user_id = int, amount = maybe float } = table "public" "orders"

main =
  users
  & leftJoin orders (.<id == .>user_id)
  & agg {
      id = group .id,
      total = coalesce 0.0 (sum .amount),
      n = countOf .user_id
    }
```

`countOf` takes the nullable column directly — it is SQL `COUNT(x)`, which skips NULLs — so it is
how matched rows are counted across an outer join. `sum`/`avg` over a nullable column pass it
straight through too, so `avg` does not count a missing value as zero the way `avg (coalesce 0 .x)`
would. Summing an indicator is the third spelling, when the predicate is more than "not NULL".

A nullable value **is** a usable sort key and group key: SQL already says what they mean (NULLs sort
last, which the language fixes, and NULL forms its own group). Wrapping one in `coalesce` changes the
answer — `group (coalesce 0 .m)` merges the NULL group into the `0` group. A comparison needs the
nullable signature when either side is `maybe`: `==`/`!=` then return `maybe bool` and accept a mixed
pair, while `<`/`<=`/`>`/`>=` have only non-null/non-null and `maybe`/`maybe` forms, so a mixed pair
is a type error naming `just`:

```cagara
users : query { id = int, score = maybe int } = table "public" "users"

main =
  users
  & order [asc (coalesce 0 .score)]
  & agg { bucket = group (coalesce 0 .score), n = count }
```

Conditional aggregation after an outer join is the common reporting shape; every nullable argument
gets a default. A nullable string compared to a literal must be coalesced to a string first:

```cagara
accounts : query { id = int, name = string } = table "public" "accounts"
tx : query { account_id = int, amount = float, kind = string } =
  table "public" "tx"

main =
  accounts
  & leftJoin tx (.<id == .>account_id)
  & agg {
      id = group .id,
      name = group .name,
      deposits = coalesce 0.0 (filtered (coalesce "" .kind == "deposit") (sum .amount)),
      withdrawals = coalesce 0.0 (filtered (coalesce "" .kind == "withdrawal") (sum .amount)),
      n = countOf .account_id
    }
```

---

## 7. Prelude catalog (exact names and argument order)

The prelude is imported automatically. **These are the only names that exist**: the query stages and
their constructors are in §5; every other prelude definition is below. If a function is missing,
write a `sql` template (§8.4) or report it unavailable. `cagara doc --prelude` prints the same
catalog with each definition's own documentation, taken from the `---` blocks in the files under
`prelude/` (joined in a fixed order and checked as one module).

Notation: signatures are exact for the shown overloads; `expr ?g ?r ?a` means an expression over the
current row. A name with several lines is overloaded. Two shorthands are used, because writing every
overload out would bury the shape:

- `same` means "the type of the argument this replaces" — `abs : expr ?g ?r int -> same` is the `int`
  overload, and the `float` one returns `float`.
- `a|b` lists the overloads of one parameter — `negate : expr ?g ?r int|float|decimal ?p ?s -> same`
  is three definitions.

Every type *variable* is written with the `?` sigil (`?a`, `?r`), which is the spelling a signature
in a file must use: a bare letter is a type constructor name, so `id : a -> a` is an error.

### 7.0 Most-used names (the rest of §7 is exhaustive)

```text
stages     where p   select { ... }   update { ... }   agg { group ..., ... }   order [asc|desc ...]
           limit n   offset n   distinct   omit "c"   innerJoin q p   leftJoin q p   union q
values     nothing   just x   x ?? d   coalesce d x   isNull x   isNotNull x   isTrue x
numbers    sum .x   avg .x   min .x   max .x   count   countOf .x   countDistinct .x
           abs x   round x   roundTo digits x   safeDiv b a   filtered p agg   distinctAgg agg
strings    upper x   lower x   trim x   length x   substring start len s   concat a b   a ++ b
           like pattern s   ilike pattern s   replaceAll from to s   contains sub s
dates      currentDate   currentTimestamp   truncMonth .d   addDays n .d
           yearOfDate .d   monthOfYear .d   daysBetween start end   parseDate "fmt" s   formatDate "fmt" .d
windows    rowNumber {partition = [...], order = [...]}   lag spec .x   lead spec .x
           over spec (sum .x)   frame = runningFrame / wholePartition   rows (preceding n) currentRow
```

This block is a memory aid, not a substitute for the exact signatures below and in §5.

### 7.1 Combinators and pipeline

```text
_&_    : ?a -> (?a -> ?b) -> ?b          x & f      = f x
_$_    : (?a -> ?b) -> ?a -> ?b          f $ x      = f x
_>>>_  : (?a -> ?b) -> (?b -> ?c) -> ?a -> ?c
_<<<_  : (?b -> ?c) -> (?a -> ?b) -> ?a -> ?c
id     : ?a -> ?a
param  : string -> ?a                    (param "name" : t) — §5.1.3
asc desc : expr col ?r ?a -> sortkey ?r
nullsFirst nullsLast : sortkey ?r -> sortkey ?r
rename   : symbol ?to -> symbol ?from -> query ?r -> query (keyMap (renameSym ?to ?from) ?r)
```

`rename "to" "from"` is a stage (§5.6); it appears here because it is a prelude definition.

### 7.2 Comparison, logic, arithmetic, strings

```text
==  !=  <  <=  >  >=   : expr ?g ?r ?a -> expr ?g ?r ?a -> expr ?g ?r bool
==  !=                 : also one `maybe` side or both: result `maybe bool`
<  <=  >  >=           : also both sides `maybe`: result `maybe bool`
                         (one `maybe` side is a type error naming `just`)
&&  ||                 : expr ?g ?r bool -> expr ?g ?r bool -> expr ?g ?r bool
not                    : expr ?g ?r bool -> expr ?g ?r bool

ifThenElse             : expr ?g ?r bool -> expr ?g ?r ?a -> expr ?g ?r ?a -> expr ?g ?r ?a  (searched CASE)
                         expr ?g ?r bool -> expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a)
caseWhen               : expr col ?r bool -> expr col ?r ?a -> expr col ?r ?a -> expr col ?r ?a
                         expr col ?r bool -> expr col ?r (maybe ?a) -> expr col ?r (maybe ?a) -> expr col ?r (maybe ?a)

+ - *                  : expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r int        (also float and decimal overloads)
/                      : expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r int        (truncates toward zero)
/                      : expr ?g ?r float -> expr ?g ?r float -> expr ?g ?r float
%                      : expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r int        (sign of dividend)
safeDiv                : expr col ?r int -> expr col ?r int -> expr col ?r (maybe int)   safeDiv b a = a / b, NULL if b = 0
safeMod                : expr col ?r int -> expr col ?r int -> expr col ?r (maybe int)   safeMod b a = a % b, NULL if b = 0
++                     : expr ?g ?r string -> expr ?g ?r string -> expr ?g ?r string
<>                     : expr ?g ?r string -> expr ?g ?r string -> expr ?g ?r string
<>                     : expr ?g ?r (maybe string) -> expr ?g ?r (maybe string) -> expr ?g ?r (maybe string)
<>                     : expr col ?r (list ?a) -> expr col ?r (list ?a) -> expr col ?r (list ?a)
concat                 : expr col ?r string -> expr col ?r string -> expr col ?r string

upper lower trim ltrim rtrim : expr ?g ?r string -> expr ?g ?r string
length                 : expr ?g ?r string -> expr ?g ?r int
substring              : expr col ?r int -> expr col ?r int -> expr col ?r string -> expr col ?r string
left right             : expr ?g ?r int -> expr ?g ?r string -> expr ?g ?r string
lpad rpad              : expr col ?r int -> expr col ?r string -> expr col ?r string -> expr col ?r string
replaceAll             : expr col ?r string -> expr col ?r string -> expr col ?r string -> expr col ?r string
strpos                 : expr ?g ?r string -> expr ?g ?r string -> expr ?g ?r int
position               : expr col ?r string -> expr col ?r string -> expr col ?r int   (alias of strpos)
contains               : expr ?g ?r string -> expr ?g ?r string -> expr ?g ?r bool
startsWith endsWith    : expr ?g ?r string -> expr ?g ?r string -> expr ?g ?r bool
like ilike             : expr ?g ?r string -> expr ?g ?r string -> expr ?g ?r bool
repeat                 : expr ?g ?r int -> expr ?g ?r string -> expr ?g ?r string
reverse                : expr ?g ?r string -> expr ?g ?r string

abs                    : expr ?g ?r int|float|decimal ?p ?s -> same
negate                 : expr ?g ?r int|float|decimal ?p ?s -> same
round                  : expr ?g ?r float -> expr ?g ?r float
                         expr ?g ?r (decimal ?p ?s) -> same
roundTo                : expr ?g ?r int -> expr ?g ?r float -> expr ?g ?r float
                         expr ?g ?r int -> expr ?g ?r (decimal ?p ?s) -> same
floor ceil             : expr ?g ?r float -> expr ?g ?r float
sqrt                   : expr ?g ?r float -> expr ?g ?r float
cbrt                   : expr col ?r float -> expr col ?r float
exp ln                 : expr ?g ?r float -> expr ?g ?r float
log2 log10             : expr ?g ?r float -> expr ?g ?r float
logBase                : expr ?g ?r float -> expr ?g ?r float -> expr ?g ?r float
power                  : expr ?g ?r float -> expr ?g ?r float -> expr ?g ?r float
radians degrees        : expr ?g ?r float -> expr ?g ?r float
sign                   : expr ?g ?r int -> expr ?g ?r int;  expr ?g ?r float -> expr ?g ?r int
greatest least         : expr ?g ?r ?a -> expr ?g ?r ?a -> expr ?g ?r ?a     (two arguments)

between                : expr col ?r ?a -> expr col ?r ?a -> expr col ?r ?a -> expr col ?r bool   between lo hi x
ratio                  : expr col ?r int|float -> ... -> expr col ?r float          ratio whole part
percentOf              : expr col ?r int|float -> ... -> expr col ?r float          percentOf whole part
chr                    : expr ?g ?r int -> expr ?g ?r string
ascii                  : expr ?g ?r string -> expr ?g ?r int
random                 : expr ?g ?r float
```

The nullable overloads return `maybe bool`. `==` and `!=` accept a mixed pair (`maybe int == int` is
`maybe bool`) as well as two `maybe` sides. `<`, `<=`, `>`, `>=` accept only two non-null operands or
two `maybe` operands: a mixed pair such as `maybe int > int` is a type error naming `just` (write
`.total > just 100`, or compare non-null values). Handle a `maybe bool` with `isTrue`, `coalesce`,
or `whereTrue` (§6.3); `eqMaybe` is the null-safe equality.

`caseWhen` is `ifThenElse`'s body under another name, but its signatures are `col`-phase; a helper
parameterized by `?g` must call `ifThenElse`. Both accept `maybe` branches, so
`ifThenElse p (just x) nothing` is legal; the condition is still a non-null `bool` (§4.5).

`select { r = random } & select { a = .r, b = .r }` returns the same draw in
both columns of each row. Write `select { a = random, b = random }` for two
draws. This applies to projected columns, not to arbitrary SQL functions in a
`sql` template.

Argument order is subject-last, which is the reverse of the SQL spelling:

| Call | Meaning | Emitted (PostgreSQL spelling; dialect-specific spellings vary) |
|---|---|---|
| `substring start len s` | `len` chars from `start` | `SUBSTRING(s, start, len)` |
| `left n s`, `right n s` | first/last `n` chars | `LEFT(s, n)` |
| `lpad n fill s` | pad left to width `n` | `LPAD(s, n, fill)` |
| `replaceAll from to s` | replace every `from` | `REPLACE(s, from, to)` |
| `strpos sub s` | 1-based position, 0 if absent | `POSITION(sub IN s)` |
| `contains sub s` | plain substring test | `POSITION(sub IN s) > 0` |
| `like pattern s` | SQL `LIKE` | `s LIKE pattern` |
| `concat a b` / `a ++ b` | string concatenation | `a \|\| b` |
| `a <> b` | combine (`string`, `maybe string`, `list`) | `a \|\| b` / `COALESCE(a \|\| b, a, b)` / list-concat |
| `roundTo digits x` | round to `digits` places | `ROUND(x, digits)` (PostgreSQL float: `ROUND(x::DECIMAL, digits)`) |
| `logBase base x` | logarithm of `x` to `base` | `LOG(base, x)` (T-SQL/BigQuery: `LOG(x, base)`) |
| `power exponent base` | `base` raised to `exponent` | `POWER(base, exponent)` |

Dialect notes for the Emitted column: `++`, `concat` and `<>` on strings emit `CONCAT(a, b)` (and
`COALESCE(CONCAT(a, b), a, b)` on `maybe string`) on MySQL, T-SQL and StarRocks; `strpos`/`contains`
emit `INSTR` on SQLite/BigQuery, `STRPOS` on DuckDB/Trino, `LOCATE` on MySQL and `CHARINDEX` on
T-SQL; `<>` on lists is `list_concat` on DuckDB, `ARRAY_CONCAT` on BigQuery, `concat` on
Trino/Presto/Athena/Spark, `arrayConcat` on ClickHouse and `||` on ANSI/PostgreSQL. `inList`
takes a **literal** member list; use `listContains` for a list value or column.

Positions and lengths are 1-based. `contains`/`startsWith`/`endsWith` treat `%` and `_` literally;
`like` does not. `length` counts characters, including trailing spaces.

**Every function here compiles for every `--dialect`.** Where an engine's own rule would differ, the
backend emits the spelling that agrees, so one program means one thing:

- `like` is **case-sensitive** on the targets the suite runs it on. SQLite's `LIKE` is
  case-insensitive for ASCII unless the connection turns that off, so it is spelled as a `GLOB`
  with the pattern translated instead. MySQL, MariaDB and SQL Server are the exception: their `LIKE`
  follows the column's collation, which is usually case-insensitive (SQL Server's default collation
  is CI), and no rewrite is applied there.
- `ilike` folds case, but only ASCII does that on SQLite — its case mapping is ASCII-only, and
  `upper`/`lower` have the same limit there.
- `lpad`/`rpad` work on SQLite despite it having neither `LPAD` nor `RPAD`: the padding is built
  from `ZEROBLOB`, which every SQLite has. SQL Server 2022 has neither either; they are
  `REPLICATE` plus `LEFT`/`RIGHT` there.
- SQL Server spells some functions differently and the backend follows it: `ln` is `LOG(x)`,
  `log2` is `LOG(x, 2)`, `chr` is `CHAR`, `repeat` is `REPLICATE`, and a `timestamp` is
  `DATETIME2` (its `TIMESTAMP` is a binary row version).
- `roundTo` on an exact half is the one case the compiler cannot reconcile, because SQLite has no
  decimal type: `roundTo 1 0.35` is `0.3` there and `0.4` on DuckDB and PostgreSQL. The targets
  disagree about the rounding (and PostgreSQL's float overload rounds via `ROUND(x::DECIMAL, n)`),
  so this is not a spelling the backend can equalise. Round half away from zero explicitly if the
  value matters.

```cagara
orders : query { id = int, email = string, name = string } = table "public" "orders"

main = orders & select {
    .id,
    slug = replaceAll " " "-" (trim .name),
    local = left (strpos "@" .email - 1) .email,
    domain = lower (substring (strpos "@" .email + 1) 99 .email),
    has_at = contains "@" .email
  }
```

### 7.3 Casts

```text
toInt        : expr ?g ?r float|decimal ?p ?s|string -> expr ?g ?r int
toFloat      : expr ?g ?r int|string|decimal ?p ?s -> expr ?g ?r float
toBool       : expr ?g ?r int|float -> expr ?g ?r bool
               expr col ?r string -> expr col ?r bool   (true/t/yes/y/1 true, false/f/no/n/0 false, other text false)
toString     : expr ?g ?r int|float|decimal ?p ?s|date|timestamp|bool -> expr ?g ?r string
toDate       : expr ?g ?r timestamp|string -> expr ?g ?r date
toTimestamp  : expr ?g ?r date|string -> expr ?g ?r timestamp
toDecimal    : expr col ?r int -> expr col ?r int -> expr col ?r string|int|float -> expr col ?r (decimal ?p ?s)
toDecimal    : expr col ?r int -> expr col ?r int -> expr col ?r (decimal ?p ?s) -> expr col ?r (decimal ?q ?t)
               (the first two arguments are the result's precision and scale; the decimal-source overload re-scales to q,t)
tryInt       : expr ?g ?r string -> expr ?g ?r (maybe int)
tryFloat     : expr ?g ?r string -> expr ?g ?r (maybe float)
tryBool      : expr col ?r string -> expr col ?r (maybe bool)   (NULL for text that names neither)
tryDate      : expr ?g ?r string -> expr ?g ?r (maybe date)
tryTimestamp : expr ?g ?r string -> expr ?g ?r (maybe timestamp)
tryDecimal   : expr col ?r int -> expr col ?r int -> expr col ?r string -> expr col ?r (maybe (decimal ?p ?s))
fromString   : expr col ?r string -> expr col ?r int|float|date     (overloaded; may be ambiguous)
fromInt      : expr col ?r int -> expr col ?r float
fromFloat    : expr col ?r float -> expr col ?r int
```

`toDecimal 18 2 .amount` emits `CAST(amount AS DECIMAL(18, 2))` and returns `decimal 18 2` — the
language's own exact scalar, not a `float` with a SQL type. On a decimal source it re-scales, and its
result parameters are its own: `toDecimal 12 2 .total` is `decimal 12 2`. `toInt` of a `float`
truncates toward zero in every dialect (`toInt` of a decimal does the same), and `toFloat` is a
64-bit double; the backend casts to the matching SQL width rather than a 32-bit `INT`/`FLOAT`.
`try*` returns `maybe`; handle it (`coalesce 0 (tryInt .code)`). `toBool` reads the spellings
warehouses actually hold (`"true"`/`"t"`/`"yes"`/`"y"`/`"1"` and their negatives, case-insensitively)
and reads any other text as false; `tryBool` answers NULL instead. The `from*` names are alternative
spellings named for the source; `fromString` is overloaded and often ambiguous.

Dialect limits: `toDecimal` is refused on SQLite (no exact decimal type) and BigQuery (a `CAST`
target there is plain `NUMERIC`, so precision and scale cannot be stated). `tryDecimal` is refused
on PostgreSQL, SQLite and BigQuery for the same reasons (PostgreSQL has no `TRY_CAST`), and
`tryTimestamp` is refused on SQLite. A `decimal` column can still be read on those targets; use
`toFloat` when an approximation is intended.

The precision and scale of `toDecimal`/`tryDecimal` are read at compile time: write integer literals
(or definitions bound to literals). `toDecimal (10 + 8) 2 .x` and `toDecimal .p .s .x` do not set a
scale — they emit plain `DECIMAL` and leave the result `decimal ?a ?b`.

### 7.4 Dates and timestamps

```text
currentDate      : date
currentTimestamp : timestamp
now              : expr col ?r timestamp
yesterday        : expr col ?r date

toDate           : expr ?g ?r timestamp|string -> expr ?g ?r date
toTimestamp      : expr ?g ?r date|string -> expr ?g ?r timestamp
parseDate        : string -> expr ?g ?r string -> expr ?g ?r date
parseTimestamp   : string -> expr col ?r string -> expr col ?r timestamp
formatDate       : string -> expr ?g ?r date -> expr ?g ?r string
formatTimestamp  : string -> expr col ?r timestamp -> expr col ?r string

addDays addWeeks addMonths addYears
                 : expr ?g ?r int -> expr ?g ?r date -> expr ?g ?r date
                 : expr col ?r int -> expr col ?r timestamp -> expr col ?r timestamp
addQuarters      : expr col ?r int -> expr col ?r date -> expr col ?r date
                 : expr col ?r int -> expr col ?r timestamp -> expr col ?r timestamp
addHours addMinutes addSeconds
                 : expr col ?r int -> expr col ?r timestamp -> expr col ?r timestamp

truncYear truncMonth truncWeek
                 : expr ?g ?r date|timestamp -> same
truncQuarter     : expr ?g ?r date -> expr ?g ?r date
                 : expr col ?r timestamp -> expr col ?r timestamp
truncDay truncHour truncMinute
                 : expr ?g ?r timestamp -> expr ?g ?r timestamp

yearOfDate quarter monthOfYear dayOfMonth dayOfWeek dayOfYear
                 : expr ?g ?r date|timestamp -> expr ?g ?r int
weekOfYear       : expr col ?r date|timestamp -> expr col ?r int
isoWeekOfDate    : expr col ?r date -> expr col ?r int
                                     -- the body both `weekOfYear` overloads share
hour minute second : expr ?g ?r timestamp -> expr ?g ?r int
monthName monthAbbrev dayName dayAbbrev
                 : expr col ?r date|timestamp -> expr col ?r string

daysBetween      : expr ?g ?r date -> expr ?g ?r date -> expr ?g ?r int
weeksBetween     : expr col ?r date -> expr col ?r date -> expr col ?r int
monthsBetween    : expr col ?r date -> expr col ?r date -> expr col ?r int
quartersBetween  : expr col ?r date -> expr col ?r date -> expr col ?r int
yearsBetween     : expr col ?r date -> expr col ?r date -> expr col ?r int
secondsBetween minutesBetween hoursBetween
                 : expr col ?r timestamp -> expr col ?r timestamp -> expr col ?r int
```

A **field** and a **bucket** are different questions, and the names say which: `monthOfYear .d` is
1–12, so `group (monthOfYear .d)` puts January 2024 and January 2025 in one row. For a month bucket
use `truncMonth .d` (a `date` for a date input, a `timestamp` for a timestamp input).
`monthName`/`dayName` are the English names, for a label rather than a number.

- `parseDate "%Y%m%d" s`, `parseTimestamp "%Y-%m-%d %H:%M:%S" s` and their `format*` inverses take a
  **format**, written once for every dialect: a parsing function reads the numeric `%Y %m %d %H
  %M %S` and `%%`, and `formatDate`/`formatTimestamp` also take `%b`/`%B` (month name), `%a`/`%A`
  (weekday name) and `%j` (day of year). The backend translates it (`YYYYMMDD` for PostgreSQL,
  `%Y%m%d` for MySQL, `yyyyMMdd` for Spark, …). The format must resolve to a compile-time literal:
  a string literal, or a definition/parameter bound to one; a computed string or a column is
  refused.
- The parse/format functions work on every dialect, including SQLite and T-SQL, which have no
  format *parser*. Because
  the format is a literal it is decomposed at compile time: parsing rebuilds the ISO string from
  fixed-width slices of the input, and SQLite's formatting becomes one single-specifier `strftime`
  per field with a `CASE` for a month or weekday name. `monthName`, `dayName`, `monthAbbrev` and
  `dayAbbrev` are therefore available everywhere.
- A **formatting-only specifier in a parse format** (`parseDate "%B %d" s`, `parseDate "%Y%j" s`)
  is refused on every target, not just the two that slice: a name has no fixed width, and a day of
  the year carries no year, so the parsers would disagree, and accepting one would make the
  language's surface depend on `--dialect`. Use a numeric format, or `toDate` on a string that is
  already ISO.
- `date` has no hour; `hour`/`truncHour`/`addHours` require `timestamp`. Convert with `toTimestamp`.
- `daysBetween start end` is positive when `end` is later; use `toDate` on a timestamp first.
- `daysBetween` — and `weeksBetween`, `secondsBetween`, `minutesBetween`, `hoursBetween`, which are
  built on it — do not compile for `--dialect oracle`: the compiler refuses with “DATEDIFF with
  unit DAY has no exact translation for Oracle”. `monthsBetween`, `quartersBetween` and
  `yearsBetween` are pure field arithmetic and do work there.
- `dayOfWeek` is 0 for Sunday; `truncWeek` starts on Monday (ISO).
- A string literal widens to `date`/`timestamp` where the expected type is known.

```cagara
orders : query { id = int, created_at = timestamp, due = date } = table "public" "orders"

main = orders & select {
    .id,
    month_start = truncMonth .created_at,
    next_month = addMonths 1 .created_at,
    overdue = .due < currentDate,
    age_days = daysBetween .due currentDate,
    hour = hour (toTimestamp .due)
  }
```

### 7.5 Nulls

```text
coalesce   : expr ?g ?r ?a -> expr ?g ?r (maybe ?a) -> expr ?g ?r ?a
coalesce   : expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a)
??         : expr ?g ?r (maybe ?a) -> expr ?g ?r ?a -> expr ?g ?r ?a
??         : expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?a)
just       : expr ?g ?r ?a -> expr ?g ?r (maybe ?a)
nullIf     : expr ?g ?r ?a -> expr ?g ?r ?a -> expr ?g ?r (maybe ?a)
isNull     : expr ?g ?r (maybe ?a) -> expr ?g ?r bool
isNotNull  : expr ?g ?r (maybe ?a) -> expr ?g ?r bool
isTrue     : expr ?g ?r (maybe bool) -> expr ?g ?r bool
eqMaybe    : expr col ?r (maybe ?a) -> expr col ?r (maybe ?a) -> expr col ?r bool
whereTrue  : expr col ?r (maybe bool) -> query ?r -> query ?r     (the nullable filter)
tryBoolTrue  : expr col ?r string -> expr col ?r (maybe bool)
tryBoolFalse : expr col ?r string -> expr col ?r (maybe bool)
tryBoolOr    : expr col ?r (maybe bool) -> expr col ?r (maybe bool) -> expr col ?r (maybe bool)
```

`nothing` itself is a **literal**, not a prelude name: it is listed in §2.2, typed `maybe a` at
any phase.

`coalesce fallback value` takes the nullable value **last**: `coalesce 0 .score`,
`.score & coalesce 0`, and `.score ?? 0` all return `.score` when present and `0` otherwise.
With a nullable fallback, the result stays nullable: `coalesce .backup .score` is `.score ?? .backup`.

`nothing` is SQL `NULL` at any nullable type; `just x` marks a non-null `x` as nullable and emits
`x`. `just` has one definition and takes a **non-null** value: an already-`maybe` value is used
directly, so `just .nullable_col` is rejected with “expected a non-null value, found a `maybe`”;
`maybe (maybe a)` is `maybe a`, so no second overload exists. A value also becomes `NULL` through a
nullable column, an outer join, `nullIf`, a `try*` cast, or an aggregate/window with no value. In
particular, `just 1` still emits `1`, while `nothing` emits `NULL`.

`nothing` has type `maybe a`; a surrounding context fixes `a` (`coalesce 0 nothing` is `int`,
`isNull nothing` is legal anywhere). A bare projection such as `n = nothing` stays `maybe a` until
another use constrains it.

`x == nothing` is emitted as `x IS NULL` and `x != nothing` as `x IS NOT NULL`: SQL cannot compare
against NULL, so the comparison is rewritten rather than emitted. The expression is still typed
`maybe bool` (one operand is `maybe`), so `where (.x == nothing)` is a type error: write
`where (isNull .x)` / `where (isNotNull .x)` for a non-null `bool`, or `whereTrue (.x == nothing)`.

The integer `/` and `%` operators retain their `int` result type for compatibility, but a zero
divisor produces SQL NULL. If the divisor can be zero, use `safeDiv` or `safeMod` (§7.2) so the
checker requires the caller to handle that possibility.

`tryBoolTrue`, `tryBoolFalse` and `tryBoolOr` are the three definitions `tryBool` is built from;
they are listed for completeness, not as vocabulary to reach for.

### 7.6 Aggregates (only in `agg`)

```text
count              : expr agg ?r int                              COUNT(*)
countOf            : expr col ?r ?a -> expr agg ?r int                  COUNT(x)
countOf            : expr col ?r (maybe ?a) -> expr agg ?r int          COUNT(x)
countDistinct      : expr col ?r ?a -> expr agg ?r int                  COUNT(DISTINCT x)
countDistinct      : expr col ?r (maybe ?a) -> expr agg ?r int          COUNT(DISTINCT x)
countOfMaybe       : expr col ?r (maybe ?a) -> expr agg ?r int          COUNT(x), stated as nullable
countDistinctMaybe : expr col ?r (maybe ?a) -> expr agg ?r int          COUNT(DISTINCT x), stated as nullable

sum : expr col ?r int -> expr agg ?r (maybe int)
sum : expr col ?r float -> expr agg ?r (maybe float)
sum : expr col ?r (maybe int) -> expr agg ?r (maybe int)
sum : expr col ?r (maybe float) -> expr agg ?r (maybe float)
sum : expr col ?r (decimal ?p ?s) -> expr agg ?r (maybe (decimal 38 ?s))
sum : expr col ?r (maybe (decimal ?p ?s)) -> expr agg ?r (maybe (decimal 38 ?s))

avg : expr col ?r int -> expr agg ?r (maybe float)
avg : expr col ?r float -> expr agg ?r (maybe float)
avg : expr col ?r (maybe int) -> expr agg ?r (maybe float)
avg : expr col ?r (maybe float) -> expr agg ?r (maybe float)
avg : expr col ?r (decimal ?p ?s) -> expr agg ?r (maybe (decimal 38 ?s))
avg : expr col ?r (maybe (decimal ?p ?s)) -> expr agg ?r (maybe (decimal 38 ?s))

min : expr col ?r ?a -> expr agg ?r (maybe ?a)
min : expr col ?r (maybe ?a) -> expr agg ?r (maybe ?a)
max : expr col ?r ?a -> expr agg ?r (maybe ?a)
max : expr col ?r (maybe ?a) -> expr agg ?r (maybe ?a)

arrayAgg   : expr col ?r ?a -> expr agg ?r (list ?a)              ARRAY_AGG(x) — a list column
arrayAggBy : list (sortkey ?r) -> expr col ?r ?a -> expr agg ?r (list ?a)   ARRAY_AGG(x ORDER BY …)

filtered    : expr col ?r bool -> expr agg ?r ?a -> expr agg ?r ?a
distinctAgg : expr agg ?r ?a -> expr agg ?r ?a
filtered    : expr col ?r bool -> expr agg ?r (maybe ?a) -> expr agg ?r (maybe ?a)
distinctAgg : expr agg ?r (maybe ?a) -> expr agg ?r (maybe ?a)
over        : winspec ?r -> expr agg ?r ?a -> expr win ?r ?a
over        : winspec ?r -> expr agg ?r (maybe ?a) -> expr win ?r (maybe ?a)
```

Grouping keys — `group`, `grouping "rollup"|"cube"`, `rollup`, `cube` — are expression constructors in
§5.4 and the §5 table; each also has a `maybe`-key overload, so a nullable column can be grouped
directly. `grouping` accepts only `"rollup"` and `"cube"`.

`count` is a value, not a call: write `n = count`, not `count ()`. `sum`/`avg`/`min`/`max` return
`maybe`; `coalesce 0 (sum .x)` makes a number. `countOf`/`countDistinct` accept a nullable column
directly — `COUNT(x)` skips NULLs by definition, which is what counting a nullable column *is* — so
their `maybe` overloads are the same function, and `countOfMaybe`/`countDistinctMaybe` are aliases
kept for queries written against them.
`arrayAgg` needs a dialect with a real array type: ANSI (`ARRAY`), PostgreSQL, DuckDB,
Trino/Presto/Athena, Spark/Databricks, ClickHouse and BigQuery. The others refuse it with a message
naming the target: a `list` there would have to be JSON text wearing the array's name, which changes
the type without saying so — the one thing a refusal is *for*. This is a type-level gap rather than
a spelling one, so there is no emulation to emit. `arrayAggBy` orders inside the call and takes the
same keys as `order`; it cannot be wrapped in `filtered` or `distinctAgg` (§4.7).

The nullable overloads keep SQL's own semantics: the column passes straight through, so `sum .x`
over a `maybe` column emits `SUM(x)`, not `SUM(COALESCE(x, 0))`. This matters for `avg`/`min`/`max`:
over `[NULL, 5]`, `avg .x` is `5`, while `avg (coalesce 0 .x)` is `2.5`.

`avg` of a `decimal` is implemented for PostgreSQL and DuckDB only. Every other target refuses the
query (“exact decimal avg is implemented for PostgreSQL and DuckDB only”); convert with `toFloat`
first if an approximate mean is intended. `sum` of a decimal works everywhere.

**Three modifiers, not a name per combination.** An aggregate is a value, so the modifiers nest:
`distinctAgg (filtered p (sum .x))`.

- `filtered p a` keeps the rows where `p` holds. It emits SQL `FILTER (WHERE p)` on PostgreSQL,
  DuckDB, SQLite, Trino, Snowflake, Redshift, Athena, Presto and ANSI, and
  `SUM(CASE WHEN p THEN x END)` / `COUNT(CASE WHEN p THEN 1 END)` where the clause is absent:
  MySQL, T-SQL, BigQuery, Spark, ClickHouse, Oracle, Databricks, Hive and StarRocks. Either
  spelling gives `FILTER`'s semantics: a group with no matching row stays `NULL` for the value
  aggregates and `0` for the counts.
- `distinctAgg a` is `DISTINCT` inside the aggregate.
- `over spec a` makes it a window function; see §7.7. When every aggregate in the stage shares one
  predicate, `where` before `agg` is cheaper than `filtered` on each of them.

### 7.7 Windows (only in `select`/`update` fields)

A window specification is a record:

```text
{ partition = [expr, ...], order = [asc expr, desc expr, ...], frame = <a frame record> }
```

All fields are optional; `{}` is valid. `partition`/`order` keys are row-phase: scalar expressions
such as `truncMonth .ts` are fine, but aggregates and windows are not.

```text
rowNumber rank denseRank : winspec ?r -> expr win ?r int
lag lead                 : winspec ?r -> expr ?g ?r ?a -> expr win ?r (maybe ?a)
lagBy leadBy             : winspec ?r -> expr ?g ?r int -> expr ?g ?r ?a -> expr win ?r (maybe ?a)
firstValue lastValue     : winspec ?r -> expr ?g ?r ?a -> expr win ?r (maybe ?a)
ntile                    : winspec ?r -> expr ?g ?r int -> expr win ?r int
percentRank cumeDist     : winspec ?r -> expr win ?r float

rows range groups        : { at = string, offset = int } -> { at = string, offset = int }
                           -> { unit = string, start = { at = string, offset = int },
                                end = { at = string, offset = int } }
unboundedPreceding       : { at = string, offset = int }
unboundedFollowing       : { at = string, offset = int }
currentRow               : { at = string, offset = int }
preceding following      : int -> { at = string, offset = int }
wholePartition           : { unit = string, start = { at = string, offset = int },
                             end = { at = string, offset = int } }
runningFrame             : { unit = string, start = { at = string, offset = int },
                             end = { at = string, offset = int } }
```

```cagara
orders : query { id = int, user_id = int, amount = float, ts = timestamp } =
  table "public" "orders"

main = orders & select {
    .id,
    rn = rowNumber {partition = [.user_id], order = [desc .ts]},
    running = over {partition = [.user_id], order = [asc .ts], frame = runningFrame} (sum .amount)
  }
```

`lag spec .x` is the previous row; `lagBy spec 12 .x` is twelve rows back — a year-over-year
comparison over a monthly partition. They are separate names because a name's definitions must all
take the same number of parameters, so `lag spec` and `lag spec 2` could not be overloads.

A frame is data — an ordinary record, not a built-in type — so it is written with
ordinary record syntax and its `int` offsets are compile-time values: `preceding
(1 + 2)` folds, while `preceding .id` is a type error. A frame is not a spec:
`lag wholePartition .amount` is wrong; write `lag {frame = wholePartition} .amount`. A spec is a record, not a list: `rowNumber [asc .id]` is
wrong; write `rowNumber {order = [asc .id]}`. The spec comes first: `ntile {order = [asc .id]} 4`,
not `ntile 4 {order = [asc .id]}`.

An aggregating window (`over spec (sum …)`, and the other aggregates) that orders without naming a
frame gets the **running** frame, `ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW`. SQL's
own default, `RANGE … CURRENT ROW`, folds rows with equal order keys into the same value, so a
running total would be wrong per row whenever the key repeats. A ranking function or `lag`/`lead`
gets no frame clause when the spec names none — it stays frameless; if the spec does name a
`frame`, the compiler emits it for them too (SQL ignores it for these functions). Ask for another
frame explicitly: `frame = wholePartition`, `rows unboundedPreceding unboundedFollowing`,
`rows (preceding 3) currentRow`, and so on.

Frame dialect limits: `groups` works on ANSI, PostgreSQL, DuckDB, SQLite, Trino, Oracle, Athena and
Presto; MySQL, T-SQL, BigQuery, Spark, ClickHouse, Snowflake, Redshift, Databricks, Hive and
StarRocks refuse it. `range` is refused on MySQL, T-SQL and StarRocks because their `NULLS LAST`
emulation adds a second sort key (a `range` frame needs exactly one); `rows` works on every target.

### 7.8 Lists, JSON, and lifting

```text
listLength   : expr ?g ?r (list ?a) -> expr ?g ?r int
listLength   : expr ?g ?r (list (maybe ?a)) -> expr ?g ?r int
listContains : expr ?g ?r (list ?a) -> expr ?g ?r ?a -> expr ?g ?r bool
listAt       : expr ?g ?r int -> expr ?g ?r (list ?a) -> expr ?g ?r (maybe ?a)
listToJson   : expr ?g ?r (list ?a) -> expr ?g ?r json
jsonToList   : expr ?g ?r json -> expr ?g ?r (maybe (list json))
listMap      : (expr ?g ?r ?a -> expr ?g ?r ?b) -> expr ?g ?r (list ?a) -> expr ?g ?r (list ?b)
listFilter   : (expr ?g ?r ?a -> expr ?g ?r bool) -> expr ?g ?r (list ?a) -> expr ?g ?r (list ?a)
listFlatMap  : (expr ?g ?r ?a -> expr ?g ?r (list ?b)) -> expr ?g ?r (list ?a) -> expr ?g ?r (list ?b)
lift         : (expr ?g ?r ?a -> expr ?g ?r ?b) -> expr ?g ?r (maybe ?a) -> expr ?g ?r (maybe ?b)
```

`listAt 1 .xs` is the first element (subscripts count from 1); a position past the end is `nothing`.
`listLength` measures a list (including a list of nullables), and `listContains` searches a list
*value*. `listMap`/`listFilter`/`listFlatMap` apply an ordinary Cagara function to each element; the
body may read the enclosing row, so `listMap (x => x * .factor) .xs` works. `lift f x` applies `f`
inside a `maybe`: `nothing` stays `nothing`, `just v` becomes `just (f v)`.

`listToJson` turns a list into the opaque `json` value; `jsonToList` gives `just` the element list
when the value is a JSON array and `nothing` when it is valid JSON but not an array. Dialect support
for lists and JSON is in §4.7 (Lists, JSON, and lifting); a target with no array or JSON type refuses
the query at compile time.
`arrayAgg`/`arrayAggBy` are in §7.6, and `unnest` is a stage in §5; `[]` as a value is refused.

---

## 8. Escape hatches and modules

### 8.1 Precedence cannot be declared

`infixl`/`infixr` are not part of source. Operator precedence is fixed by the compiler; a line that
looks like a declaration is not a definition, so it fails with “expected a definition (`name = ...`)
or `import` at column 0” rather than changing the parser.

### 8.2 Unknown operators

Every operator you write must be in the fixed table (§4.2). A typo such as `&>>` is an
“unknown operator” error rather than a different parse. You cannot add operators from source.

### 8.3 Modules

```text
-- schema.cagara
users : query { id = int, name = string, password_hash = string } =
  table "public" "users"
```

```text
-- public.cagara
import "schema.cagara" as s

public_users = s.users & select { .id, display_name = .name }
main = public_users
```

- `as` is optional: with it, names are qualified; without it, names are unqualified.
- Imports are relative to the importing file. Cycles are errors (`import cycle: ...`). Two definitions
  of one name with the same signature in a single module are an overload error (§4.7). Importing two
  unqualified modules that define the same name is **not** diagnosed — the later import wins, or the
  root definition does if it defines the name — so use `as`.
- Imported operators are reachable as `s._+_` when that module defines the operator; an alias does
  not re-export the prelude's operators.

### 8.4 Custom SQL templates

When the prelude lacks a function, define a `sql` template. **A type signature is mandatory**: it
gives the template its arity (number of `->` before the result) and its phase (`expr`/`agg`/`win`).

```cagara
users : query { id = int, name = string, amount = float } = table "public" "users"

myUpper : expr ?g ?r string -> expr ?g ?r string = sql "UPPER($1)"
mySum : expr ?g ?r float -> expr agg ?r (maybe float) = sql "SUM($1)"

report = users & agg { total = coalesce 0.0 (mySum .amount) }

main = report
```

Placeholders are `$1` ... `$n`, 1-based, standing alone in **expression position** (not inside a
name, a string literal, or a type position such as `CAST(x AS $1)`), with no gaps. A template the SQL
parser would silently shorten — one ending in an operator or a comma, like `$1 +` — is rejected
rather than shipped. The body itself is not type checked.

A template may also use a **type hole** `$name`, where `name` is a variable of its signature. It is
replaced by the instantiated type's ANSI SQL spelling — `BIGINT`, `DOUBLE PRECISION`, `VARCHAR`,
`BOOLEAN`, `DATE`, `TIMESTAMP`, `DECIMAL(p, s)`, or a number for a `decimal` parameter — so one
definition can emit different SQL at each type:

```cagara
castAs : expr col ?r ?a -> expr col ?r ?b = sql "CAST($1 AS $b)"

t : query { id = int } = table "public" "t"

main : query { id = int, n = int, d = date } =
  t & select { id = .id, n = castAs .id, d = castAs .id }
```

`castAs .id` is `CAST(id AS BIGINT)` where the result is `int` and `CAST(id AS DATE)` where it is
`date`. A row, phase, or mapper variable has no spelling and is an error, as is a type outside the
list above (`maybe`, `list`). Avoid dialect-specific spellings: templates are
parsed and rewritten for the target dialect. Prefer naming a `CAGARA_*` intrinsic only in the
prelude, not in user code.

### 8.5 Internal forms, and the row formers

`primitive "..."` is internal: it names a built-in operation, and it is how the prelude defines its
own stages. Unknown primitive names are errors at the definition. A primitive whose operation is
selected by a word carries it as a **tag** after a colon (`primitive "__set:union"`); the tag is
checked against a closed table, so `__set:nope` and a tag on a primitive that takes none are both
errors at the definition. `merge ?r ?s` and
`joinOverlay ?r ?s` are row *type* formers — in `update`'s and the joins' signatures respectively —
not operations on queries; their collision rules differ (`merge` keeps the right value,
`joinOverlay` keeps both columns). To combine queries, use a join or a set operation, and note
that `semiJoin`/`antiJoin` are ordinary definitions: `markExists` (the `EXISTS` as a value),
`where`, `omit`. A stage with a *contract* — the ones whose result row is a rule the checker
computes (`where`, `select`, `update`, `agg`, the joins, the set operations, `omit`, `prefix`,
`suffix`) — also has a compiler-side type; every other primitive's declared
signature is the whole story. `-- no prelude` on the first line disables the prelude and requires
redefining `table` with `primitive "__table"`; do not use it unless the task asks.

`mapValue` is a **type** former, not a stage: it appears in the signatures of
`select`/`update`/`agg` and in a join's widened row. Nullability comes from an
outer join or from a `maybe` annotation, not from a stage applied to a finished
query.

### 8.6 Tooling

```text
cagara file.cagara [--dialect NAME] [--only DEF|alias.DEF] [--arg VALUE]…
                    [--param NAME=VALUE]… [--bind] [--pretty] [--optimize]
                    [--types] [--list] [--no-config]
cagara -                         # read source from stdin
cagara fmt [--check] <files...>  # format in place; `-` for stdin
cagara doc <path...|-> [--json]  # the reference a file carries in `---` comments
cagara doc --prelude             # the built-in prelude, documented
cagara doc <path...> --check     # list definitions with no doc comment (warns only)
cagara check [--json] [--no-config] [path]...  # report every file under a path (default: `.`) that does not check
cagara build [--json] [--out DIR] [--dialect NAME] [--pretty] [--optimize]
             [--param NAME=VALUE]… [--bind] [--no-config] <path>...
                                 # every root query under a path, as SQL or JSON
cagara lsp                       # language server over stdio
cagara completions <SHELL>       # bash, zsh, fish, elvish or powershell completion script
cagara --help                    # per-command help: cagara fmt --help
cagara --version                 # also -V; exit 0
```

- `cagara.toml` (nearest at or above the working directory) supplies project defaults:
  `[defaults] dialect = "postgres"` and `[build] out = "build/sql"`. A relative `out` resolves
  against the manifest's directory; `--dialect`/`--out` win over it, and `--no-config` ignores it
  for one run. `cagara fmt` does not read it. Without a manifest the default dialect is `ansi`.
  The language server re-reads the manifest when a watched `cagara.toml` event arrives and
  republishes every open document when the target it resolves to changes.
- `--dialect` changes the SQL that is emitted and, where no equivalent exists, whether the
  program compiles. A construct the target cannot spell is either rewritten into equivalent SQL —
  `fullJoin` becomes a `LEFT JOIN` unioned with the right rows that have no match on the MySQL
  family, `rollup`/`cube` become one `agg` per grouping set on SQLite and MySQL — or refused with
  a message naming what to write instead, which only happens where no equivalent exists (a
  `groups` window frame on MySQL and T-SQL, a `list` construct on a dialect with no array type).
  A `%B` name in `parseDate` is refused everywhere, for portability rather than by a target.
  Numeric `parseDate` formats do compile there.
  Common targets include `postgres`, `mysql`, `sqlite`, `duckdb`, `tsql`, `bigquery`, `snowflake`,
  `trino`, `spark`; `--dialect nope` lists all 18 and exits 2. SQLite and DuckDB run in CI; other
  dialects use the ANSI/Postgres fallback for some intrinsics, and
  [`docs/SQL-DIALECTS.md`](docs/SQL-DIALECTS.md) says which target was checked by which means.
- `--only DEF` compiles one definition instead of `main`. It must be a **query** unless `--types` is
  given, because only query definitions produce SQL; with `--types`, `--only n` prints `n : int` for
  a scalar. `--only alias.DEF` reads a definition out of an imported module, e.g. `--only s.users`
  after `import "s.cagara" as s`. The printed statement is labelled `-- <selected>` (`-- main` by
  default).
- `--arg VALUE` (repeatable) supplies a definition's arguments, applied in order, so a report can be
  a function: `cagara report.cagara --only revenue --arg 2024-01-01`. Each value is the literal it
  looks like — a number (normalized to Cagara's literal grammar), `true`/`false`, otherwise a
  string (which widens to `date`/`timestamp`
  where the parameter says so). A function `main` or a dotted `--only alias.fn` asked for without
  arguments names the number it needs; a local `--only fn` only reports that it is not a query.
- `--param name=value` (repeatable) supplies the value for a `(param "name" : t)` use. The type is
  the source's ascription, so the flag carries only the value. `int`, `float` and `bool` values are
  parsed at the flag and rejected when malformed (`--param n=1.5` → not an `int`); a `float` must
  be finite and is written in canonical form (so `1e5` becomes `100000.0`, and `NaN` is refused);
  `string`, `date` and `timestamp` values are passed through as their SQL string literal, so the
  compiler does not check a date/timestamp spelling. The value appears in the SQL as a literal
  (`--param since=2024-01-01` → `WHERE (created_at >= '2024-01-01')`). The types a literal can
  spell are `int`, `float`, `bool`, `string`, `date` and `timestamp`.
- `--bind` leaves `param` uses to the host instead, emitting the target's placeholders and
  reporting the parameter list above the statement (`-- params: $1 since : date, ...`). A placeholder
  carries its number or name, so `--bind` works where the target has one:
  PostgreSQL/Redshift/DuckDB (`$1`), SQLite (`?1`), Oracle (`:1`), T-SQL and BigQuery (`@p1`). A
  target with only positional `?` placeholders refuses `--bind`. `--bind` and `--optimize` cannot be
  combined.
- `--list` prints every query-typed definition (table declarations included; functions and scalars
  skipped), each labelled `-- name`, instead of only the entry point; it ignores `--only`.
- `cagara check [--json] <path>…` reports every file under a path that does not check. Each file is
  checked as a *library*, so a directory of table declarations is reportable without one being
  `main`; dot directories are skipped. `--json` writes one object per line
  (`severity`, `kind`, `path`, `line`, `column`, `message`, `fixes`) to stdout instead of text to
  stderr. Exit codes: `0` no errors (warnings do not fail), `1` at least one error, `2` a usage error.
- `cagara build` prints one `-- <path>: <name>` block per query-typed definition (table declarations
  included; functions and scalars skipped). `--json` prints one document with `version`, `dialect`,
  `files`/`queries` and `diagnostics`; `--out DIR` writes `<source stem>.<name>.sql` per query;
  `--json --out` also prints the manifest naming the files. Warnings do not fail the build; errors do,
  while still emitting the queries that compiled.
- `--types` prints inferred `name : type` lines instead of SQL; useful for checking a row after a
  stage, but do not depend on the printed field order. It is a report, not a compile gate: a scalar
  `main` can print a type under `--types` while a plain compile still rejects it (`main` must be a
  query).
- `--pretty` formats the SQL; `--optimize` runs the SQL optimizer.
- `fmt` is a formatter, not a validity fixer: an unparseable file is left unchanged.
- `doc` prints the `---` documentation of each top-level definition with its inferred signature and
  the `---` notes of its record fields, as markdown or with `--json`. It needs no `main` and no well-typed file: a reference is most useful
  for a file that is still being written. `--check` reports undocumented definitions on stderr and
  exits 0, so it can be run in a loop without failing a build.

---

## 9. SQL → Cagara translation table

Use this to map a request, not to write SQL.

| SQL | Cagara |
|---|---|
| `SELECT a, b FROM t` | `t & select {.a, .b}` |
| `SELECT * FROM t` | `t` (or `t & select {.a, .b, ...}`) |
| `SELECT a AS x FROM t` | `t & select { x = .a }` |
| `SELECT DISTINCT a FROM t` | `t & select {.a} & distinct` |
| `WHERE p` | `t & where p` (before `select` if `p` uses source columns) |
| `GROUP BY k` + aggregates | `t & agg { k = group .k, ... = sum .x }` |
| `HAVING p` | `... & agg { ... } & where p` |
| `ORDER BY x DESC` | `... & order [desc .x]` |
| `ORDER BY x NULLS FIRST` | `... & order [nullsFirst (asc .x)]` |
| `LIMIT n OFFSET m` | `... & offset m & limit n` |
| `INNER JOIN u ON a = b` | `t & innerJoin u (.<a == .>b)` |
| `LEFT JOIN u ON a = b` | `t & leftJoin u (.<a == .>b)` |
| `RIGHT JOIN`, `FULL JOIN` | `rightJoin`, `fullJoin` |
| `WHERE EXISTS (...)` | `t & semiJoin u (.<a == .>b)` |
| `WHERE NOT EXISTS (...)` | `t & antiJoin u (.<a == .>b)` |
| `EXISTS (...) AS flag` | `t & markExists u (.<a == .>b)` (column `exists`) |
| `UNNEST(xs)` | `... & unnest .xs` (column `value`) |
| `RENAME old TO new` | `... & rename "new" "old"` (keeps other columns) |
| `UNION` / `UNION ALL` | `a & union b` / `a & unionAll b` |
| `INTERSECT` / `EXCEPT` | `a & intersect b` / `a & except b` |
| `GROUP BY ROLLUP(k)` / `CUBE(k)` | `agg { k = rollup .k, ... }` / `cube .k` |
| `COUNT(*)` | `count` inside `agg` |
| `COUNT(x)` | `countOf .x` |
| `COUNT(DISTINCT x)` | `countDistinct .x` |
| `SUM(x)` | `sum .x` (result `maybe`) |
| `AVG(x)` | `avg .x` (result `maybe float`) |
| `MIN(x)` / `MAX(x)` | `min .x` / `max .x` (result `maybe`) |
| `SUM(x) FILTER (WHERE p)` | `filtered p (sum .x)` |
| `AVG(x) FILTER (WHERE p)` | `filtered p (avg .x)` |
| `MIN(x)` / `MAX(x) FILTER (WHERE p)` | `filtered p (min .x)` / `filtered p (max .x)` |
| `COUNT(*) FILTER (WHERE p)` | `filtered p` count |
| `COUNT(x) FILTER (WHERE p)` | `filtered p (countOf .x)` |
| `COUNT(DISTINCT x) FILTER (WHERE p)` | `filtered p (distinctAgg (countOf .x))` |
| `ARRAY_AGG(x)` | `arrayAgg .x` inside `agg` (array targets only) |
| `ARRAY_AGG(x ORDER BY t)` | `arrayAggBy [asc .t] .x` inside `agg` |
| `COUNT(x)` where `x` is `maybe` | `countOf .x` |
| `SUM/AVG/MIN/MAX(x)` where `x` is `maybe` | `sum`/`avg`/`min`/`max .x` |
| `COALESCE(x, 0)` | `coalesce 0 .x` or `.x ?? 0` |
| `CASE WHEN c THEN a ELSE b END` | `ifThenElse c a b` |
| `CASE WHEN ... WHEN ... ELSE ... END` | `case { c1 -> v1; c2 -> v2; true -> v3 }` |
| `CAST(x AS INT)` | `toInt .x` |
| `x IS NULL` / `x IS NOT NULL` | `isNull .x` / `isNotNull .x` |
| `x IN (1, 2, 3)` | `inList [1, 2, 3] .x` |
| `x BETWEEN a AND b` | `between a b .x` (or `.x >= a && .x <= b`) |
| `x LIKE 'p%'` | `like "p%" .x` |
| `x \|\| y` | `.x <> .y` |
| `ROW_NUMBER() OVER (...)` | `rowNumber {partition = [.k], order = [desc .t]}` |
| `SUM(x) OVER (...)` | `over {partition = [.k], order = [asc .t]} (sum .x)` |
| `LAG(x) OVER (...)` | `lag {partition = [.k], order = [asc .t]} .x` |
| `WITH q AS (...)` | define `q = ...`; reference `q` (the compiler emits a CTE for a shared subtree such as `union active active`; a reused stage in a join or select may be inlined, so check `--pretty` output) |

### 9.1 Constructs that do not exist

If a request needs one of these, say so or write a `sql` template; do not guess a spelling.

- **SQL statement syntax:** `SELECT`, `FROM`, `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY` and the
  other SQL clauses as keywords. Cagara's lowercase `where`, `order`, `limit`, `offset`, `select`,
  and `agg` are functions/stages, not clauses.
- **Operators:** words `AND`, `OR`, `NOT`; `=` for equality (use `==`); `<>` for inequality (it is
  combine/concatenation, not inequality; use `!=`); `\|\|` for concatenation (it is boolean or; use
  `++` or `<>`); `!`; `^` as power.
- **Values:** `NULL` (use `nothing`), uppercase `TRUE`/`FALSE`, `INTERVAL`, `DATE '...'`,
  single-quoted strings.
- **Casts:** `CAST(x AS t)`; use `toInt`/`toFloat`/`toString`/`toDate`/`toTimestamp`/`toDecimal`.
- **Predicates:** infix `BETWEEN`, `IS NULL`, `LIKE`, `IN (SELECT ...)`, `EXISTS`. Use `between a b .x`
  (or two comparisons), `isNull`, `like`, `semiJoin`, `antiJoin`.
- **Subqueries:** no `FROM (SELECT ...)`, no correlated subqueries, no `LATERAL`. Compose named query
  definitions instead; a join input may be a query.
- **Aggregation:** `GROUPING SETS` as such (the spellings are `rollup`/`cube` in `agg`), `DISTINCT ON`,
  and the `QUALIFY` keyword as source syntax. A filter on a window is written as a `select` that
  names the window column, then `where`; the backend emits native `QUALIFY` on DuckDB, Snowflake and
  BigQuery and a derived table elsewhere. A filter directly after `agg` is `HAVING` (`where`).
  SQL's `FILTER (WHERE ...)` clause is not syntax; write `filtered p agg`, or spell `CASE` in a
  custom aggregate template.
- **Functions not in §7:** more aggregates (`median`, `stddev`, `string_agg`,
  `bool_and`/`bool_or`; `array_agg` is `arrayAgg`), `split`, `regexp_*`. These may be added as `sql`
  templates, but only with a signature.
- **Language features:** user types; map types (there is no map type; `list a` is the only collection
  type); records **as `expr`/column values** — a record is a `row { ... }` value (`x = { a = 1 }`,
  `x.a`, passing it to a function, and lists of records all work), but it cannot be a `select` field,
  a comparison operand, or a column; `if` statements, loops, exceptions, multiple statements,
  DDL/DML (`INSERT`, `UPDATE`, `DELETE`, `CREATE`), `infixl`/`infixr`, user-defined operators.
  Parameters are supported as a typed value, `(param "name" : t)` (§5.1.3), not as statement syntax.
- **Escaping:** string interpolation, raw multiline strings, backslash line continuation.

---

## 10. Complete examples

Each block is a whole file. Copy the shape, not just the tokens.

### 10.1 Filter, compute, sort, page

```cagara
users : query { id = int, name = string, age = int, active = bool } =
  table "public" "users"

adults =
  users
  & where (.age >= 18 && .active)
  & select { id = .id, label = upper .name, next_age = .age + 1 }
  & order [asc .label]
  & offset 20
  & limit 10

main = adults
```

### 10.2 Grouped report with a filter after aggregation

```cagara
orders : query { id = int, user_id = int, amount = float, status = string } =
  table "public" "orders"

paid = orders & where (.status == "paid")

report =
  paid
  & agg {
      user_id = group .user_id,
      revenue = coalesce 0.0 (sum .amount),
      n = count
    }
  & where (.n >= 5)
  & order [desc .revenue]

main = report
```

### 10.3 Left join, null handling, and matched-row count

```cagara
users : query { id = int, name = string } = table "public" "users"
orders : query { id = int, user_id = int, amount = float } = table "public" "orders"

report =
  users
  & leftJoin (orders & select { user_id = .user_id, amount = .amount }) (.<id == .>user_id)
  & agg {
      id = group .id,
      name = group .name,
      total = coalesce 0.0 (sum .amount),
      matched = countOf .user_id
    }
  & order [desc .total]

main = report
```

### 10.4 Top N per group with a window

```cagara
orders : query { id = int, user_id = int, amount = float, ts = timestamp } =
  table "public" "orders"

ranked =
  orders
  & select {
      .id,
      .user_id,
      .amount,
      rn = rowNumber {partition = [.user_id], order = [desc .amount]}
    }
  & where (.rn <= 3)

main = ranked & select { .id, .user_id, .amount }
```

### 10.5 Conditional aggregation and month bucketing

```cagara
orders : query { id = int, amount = float, status = string, ts = timestamp } =
  table "public" "orders"

monthly =
  orders
  & agg {
      month = group (truncMonth .ts),
      paid = coalesce 0.0 (filtered (.status == "paid") (sum .amount)),
      total = coalesce 0.0 (sum .amount),
      n = count
    }
  & order [asc .month]

main = monthly
```

### 10.6 Set operations and deduplication

```cagara
users : query { id = int, name = string } = table "public" "users"
vips : query { id = int, name = string } = table "public" "vips"

everyone = users & unionAll vips
only_vips = users & intersect vips
names = users & select { .name } & distinct

main = names
```

### 10.7 A reusable stage and a custom SQL function

```cagara
orders : query { id = int, user_id = int, amount = float, status = string } =
  table "public" "orders"

paidOnly = q => where (.status == "paid") q
shout : expr ?g ?r string -> expr ?g ?r string = sql "UPPER($1)"

report =
  orders
  & paidOnly
  & select { .user_id, .amount, status = shout .status }
  & agg {
      user_id = group .user_id,
      total = coalesce 0.0 (sum .amount),
      n = count
    }
  & order [desc .n]

main = report
```

### 10.8 A self-join with renamed sides

```cagara
employees : query { id = int, name = string, manager_id = int } =
  table "public" "employees"

boss : query { id = int, name = string } = table "public" "employees"

boss_named = boss & select { boss_id = .id, boss_name = .name }

main =
  employees
  & leftJoin boss_named (.<manager_id == .>boss_id)
  & select { .id, .name, .boss_name }
```

Renaming the right side is the readable way to choose the output names; it is not required. A shared
name in the join output resolves to the left column, so without the rename the boss's name is
`.right_name` (and `select { boss_name = .name }` after the join would pick the employee's name).
With the rename, every output name says which side it came from.

### 10.9 Module layout

The two-file layout is shown once in §8.3: `schema.cagara` declares tables, and `public.cagara` does
`import "schema.cagara" as s`, selects from `s.users`, and sets `main`. Use `as` in generated code;
an unqualified import can be shadowed silently (§8.3).

### 10.10 Subtotals with `rollup`

```cagara
orders : query { id = int, region = string, amount = float } = table "public" "orders"

main =
  orders
  & agg {
      region = rollup .region,
      label = coalesce "all regions" (rollup .region),
      revenue = coalesce 0.0 (sum .amount),
      n = count
    }
  & order [asc .label]
```

`rollup` (and `cube`) make the grouping key `maybe` because the subtotal rows have NULL there; the
`label` column is how a report gives that row a name. It works on every dialect: SQLite and MySQL get
one aggregate per grouping set, `UNION ALL`ed (§5.4).

### 10.11 Lists: collect, measure, and expand

```cagara
t : query { id = int, xs = list int } = table "public" "t"

measured = t & select {
    .id,
    n = listLength .xs,
    has_two = listContains .xs 2,
    doubled = listMap (x => x * 2) .xs
  }

expanded = t & unnest .xs & select { .id, x = .value }

main = measured
```

`listMap`/`listFilter`/`listFlatMap` take an ordinary Cagara function and run it per element;
`unnest` turns each element into a row named `value`. `t & agg { xs = arrayAgg .id }` builds a list
from a column, and `arrayAggBy [asc .id] .id` gives it an order (§7.6, §7.8).

### 10.12 Latest row per key (dedupe)

There is no `DISTINCT ON`: name the row number in one stage, then filter it in the next.

```cagara
orders : query { id = int, user_id = int, ts = timestamp, amount = float } =
  table "public" "orders"

latest =
  orders
  & select {
      .id,
      .user_id,
      .ts,
      .amount,
      rn = rowNumber {partition = [.user_id], order = [desc .ts, desc .id]}
    }
  & where (.rn == 1)
  & select { .id, .user_id, .ts, .amount }

main = latest
```

`order` inside the window spec breaks ties deterministically — `desc .id` here. A filter on `.rn`
must come after the `select` that names it.

### 10.13 Running total and moving average

```cagara
orders : query { id = int, user_id = int, ts = timestamp, amount = float } =
  table "public" "orders"

main =
  orders
  & select {
      .id,
      .user_id,
      .ts,
      .amount,
      running = over {partition = [.user_id], order = [asc .ts], frame = runningFrame} (sum .amount),
      moving_avg = over {
          partition = [],
          order = [asc .ts],
          frame = rows (preceding 2) currentRow
        } (avg .amount)
    }
```

Without a `frame`, an ordered aggregate window defaults to the running frame
(`ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW`); `runningFrame` states it explicitly. `avg`
returns `maybe float` (no row in the frame is `nothing`); wrap it with `coalesce` if a non-null is
needed. A `rows (preceding n) currentRow` frame counts rows, not peers, so ties do not inflate the
moving average.

### 10.14 Existence: semi-join, anti-join, and an `exists` column

```cagara
users : query { id = int, name = string } = table "public" "users"
orders : query { user_id = int, amount = float } = table "public" "orders"

with_match =
  users
  & markExists orders (.<id == .>user_id)
  & select { .id, .name, matched = .exists }

matched = users & semiJoin orders (.<id == .>user_id)
unmatched = users & antiJoin orders (.<id == .>user_id)

main = with_match
```

`markExists` keeps the left row and adds `exists = bool`; `semiJoin`/`antiJoin` keep the left row
only. All three are `EXISTS` tests, so a right row can never duplicate a left one. A later `select`
that drops `.exists` also drops the `EXISTS` clause — use `semiJoin` when filtering is the point.

### 10.15 Pivot with conditional aggregates

```cagara
sales : query { region = string, quarter = string, amount = float } =
  table "public" "sales"

main =
  sales
  & agg {
      region = group .region,
      q1 = coalesce 0.0 (filtered (.quarter == "Q1") (sum .amount)),
      q2 = coalesce 0.0 (filtered (.quarter == "Q2") (sum .amount)),
      total = coalesce 0.0 (sum .amount)
    }
  & order [asc .region]
```

One `filtered p (sum .x)` per output column replaces SQL's `SUM(CASE WHEN p THEN x END)`; it works
on every target (§5.4, §7.6). Use `ifThenElse` only when you need a non-zero default in the same
aggregate.

### 10.16 Typed parameters

```cagara
orders : query { id = int, created_at = date, amount = float } = table "public" "orders"

main =
  orders
  & where (.created_at >= (param "since" : date))
  & select { .id, .amount }
```

Compile with `--param since=2024-01-01` to inline the value, or with `--bind --dialect postgres` to
emit a placeholder and a `-- params:` line. The ascription is required; `--param` values are
`int`, `float`, `bool`, `string`, `date`, or `timestamp` (§5.1.3, §8.6). `values [...]` is the
inline-table source (§5.1.1), and `values (csv "data/ids.csv")` reads rows from a file (§5.1.2).

---

## 11. Diagnostics → fixes

The compiler names the column and often the fix. Match the wording, then apply the rule.

| Compiler message (abridged) | Cause | Fix |
|---|---|---|
| `no column \`x\`; available: ...` | typo, or the column was dropped/renamed | use an available name; check the current stage's row |
| `field \`x\` must be a column expression or constant, found ...` | bare name that is a definition (often a prelude function), e.g. `agg { x = id }` | use `.id`; a bare name is never a column |
| `uses a column that is not grouped; wrap it in \`group\` or aggregate it` | bare column in `agg` | `x = group .x` or aggregate it |
| `this argument contains an aggregate; aggregates cannot nest` | `sum (sum .x)` | aggregate in an earlier `agg` stage |
| `field \`x\` is an aggregate; aggregates belong in \`agg\`, not \`select\`` | aggregate in `select`/`update` | move it into `agg` |
| `\`where\` cannot filter on an aggregate; filter the output of an \`agg\` stage instead` | aggregate in `where` | move the filter after `agg` (HAVING) |
| `\`where\` cannot filter on a window function; \`select\` it first, then filter the new column` | window in `where` | compute the window in `select`, then `where` |
| `expected a non-null value, found a \`maybe\`` | operator on nullable | `coalesce`, `??`, `isNull`, `isTrue`; a nullable *condition* is `whereTrue` |
| `a condition here must be a non-null \`bool\`` | `maybe bool` in `where` | `whereTrue p`, or `isTrue p` on the value |
| `only one side is nullable: \`x ?? default\` takes a \`maybe\`` | `??`/`just` mismatch | `??` only on `maybe`; `just` to add maybe |
| `join predicates must say which input a column comes from` | plain `.x` in a join predicate | `.<x` / `.>x` |
| `\`.<x\` and \`.>x\` ... only be used in a join predicate` | side field after the join | use `.x` on the output row |
| `sort and partition keys must be plain column expressions` | aggregate/window in `order` or spec | compute it in an earlier stage |
| `a partition key has no direction: write \`partition = [.k]\` ...` | `asc`/`desc` in `partition` | drop the direction in `partition`; directions go in `order` |
| `this argument contains a window function; windows cannot nest` | window where a value is needed | `select` it first, then filter/sort |
| `field \`x\` is a window function; compute it in a \`select\` stage after \`agg\`` | window in `agg` | compute after `agg` in `select` |
| `limit needs a non-negative count, got -1` | negative limit | use a non-negative literal |
| `limit expects an int` / `offset expects an int` | column or non-integer expression as a count | use a literal or a constant expression (`limit (2 + 3)`) |
| `a projection needs at least one field` | empty `select {}` or `agg {}` | list at least one field |
| `field \`a\` appears twice` | duplicate field name | rename one |
| `a \`case\` must end with a default arm, written \`true -> value\`` | no default | append `true -> value` |
| `\`case\` needs at least one arm` | empty `case {}` | add arms; end with `true -> ...` |
| `\`null\` is not this language's name` | SQL NULL literal | use `nothing`; `maybe a` is the type; `??` supplies a default |
| `integer literal is too large (the limit is 9223372036854775807)` | overflow | use a smaller literal |
| `needs a type signature: a \`sql\` template...` | template without signature | add `name : expr ?g ?r a -> expr ?g ?r b` |
| `template uses placeholders up to $2 but its signature has 1 ...` | placeholder/arity mismatch | number placeholders `$1..$n` exactly |
| `SQL template \`$0 + $1\`: placeholders are 1-based` / `... is missing placeholder \`$1\`` | `$0` or a gap | number `$1..$n` with no gaps; placeholders stand alone in expression position |
| `\`$r\` is a row variable; a type hole must be a value type` | type hole naming a row/phase/mapper variable, or an unsupported type (`maybe`, `list`) | use a value type variable of the signature; see §8.4 |
| `unknown operator \`&>>\`` | operator not in table | use a listed operator |
| `the columns of table ... are unknown; give its definition a closed type` | table without annotation | add `query { ... }` |
| `ambiguous use of ...` | overloaded name whose result type is unconstrained (e.g. `fromString .s`) | name the target: `toInt .s`, `toFloat .s`, `toDate .s`, … |
| `no overload of ... matches ...` | no candidate fits, one line per candidate | the line names the argument that disagrees, e.g. ``argument 1 expects `int`, the use has `string` `` |
| `type mismatch: expected int, found float` | int/float mix | `toInt` / `toFloat` |
| `cannot apply a value of type int to an argument` | juxtaposition of non-functions (e.g. `1e3`) | use a correct literal/function |
| `listMap needs a list that is already a column` | list built by an aggregate in the same stage | put `agg` in its own stage |
| `\`byId\` does not match its signature: no column \`id\`` | open/bare row annotation on a column-reading helper | name the field: `query { id = int \| ?r }` and `expr col { id = int \| ?r } int` |
| `\`?g\` is a universal phase ... write \`col\`` | helper signature says `?g` but body uses a stage (`where`, `select`, ...) | write `col` in the signature, or annotate the parameter with its own row |
| `\`byId\` has a type error, so this use cannot be checked` | cascade from a bad signature | fix the definition first; call sites are not the problem |
| `\`main\` must be a query, found ...` | scalar definition named `main` | make `main` a query, or omit it for a library |
| `\`main\` must be a query, but this is a function that still takes N argument(s)` | `main = x => ...` (partial application) | apply `main` fully, or omit it for a library |
| `a line starting with an identifier in column 0 begins a new definition` | unindented continuation | indent the line, or start it with an operator such as `&`; a `;` on the previous item does **not** make it legal |
| `unknown name \`_&_\`` | prelude disabled | remove `-- no prelude` or define your own |

Two habits prevent the rest: give every table an accurate closed annotation, and ask **which phase**
(row, aggregate, window) each value belongs to. Most phase errors are fixed by moving the computation
one stage earlier.

---

## 12. Preflight checklist

Run this in order before returning a file. If `cagara` is available, validate as you go:
`cagara file.cagara` (exit 0 and one `-- main` statement), `cagara file.cagara --types` (inspect
the inferred rows), `cagara file.cagara --pretty` (readable SQL), and `cagara check file.cagara`
(same diagnostics without needing `main`). Do not return a file that does not exit 0 unless you
cannot run the compiler; say so if that is the case.

1. **Layout:** every definition header starts in column 0; every continuation line is indented (or
   starts with an operator such as `&`). A column-0 identifier that is not a header is a layout
   error; a top-level `;` only ends an item and does not rescue a continuation.
2. **Tables:** each `table` definition has a closed `query { ... }` annotation.
3. **Entry point:** `main` exists and is a query (or the file is intentionally a library).
4. **Columns:** every `.x` is a column of the row at that point; no bare column names. Local
   binding blocks are lexical and cannot refer to themselves.
5. **Row changes:** `select` (replace) vs `update` (merge) vs `omit`/`rename` chosen deliberately;
   shared join names keep the left column and rename the right one to `right_<name>`.
6. **Aggregation:** aggregates only in `agg`; every field is a grouping key (`group`, `rollup`,
   `cube`, `grouping`), an aggregate, or a constant; no nested aggregates; `sum`/`avg`/`min`/`max`
   wrapped in `coalesce` when a non-null is needed; a nullable aggregate input uses the same name's
   nullable overload (not `coalesce`, which changes `avg`/`min`/`max`); a filtered aggregate is
   `filtered p agg` (an `ifThenElse` with a zero default changes `avg`/`min`/`max`).
7. **Windows:** only in `select`/`update` fields; filter/sort on the named column in a later stage.
8. **Nulls:** predicates and operators see non-null values; every `maybe` is handled.
9. **Joins:** predicate uses `.<` and `.>`; both columns exist on the correct sides; output
   name/shared-column rule understood; a nullable join key is compared with `isTrue`/`eqMaybe`;
   `lookupJoin` is a `leftJoin` (aggregate the right side for one row per key).
10. **Sets:** operands have the same columns (names and types, matched by name); the result's
    **column** order is the left operand's, and row order is not guaranteed unless you add `order`.
11. **Lists:** homogeneous; `[..]` is a key list (`order`, window `partition`/`order`, `arrayAggBy`
    keys; `inList` takes a literal list value) or a `list a` value (select, compare, combine, list
    functions). `[]` is accepted where the element type is known (key positions, `inList [] .x`, or
    an annotated empty list such as `x : list int = []`); `select { xs = [] }` and `listLength []`
    fail.
12. **Conditionals:** `case` ends with `true -> value`; arms share a type and phase; conditions are
    non-null `bool`.
13. **Names:** every stage/function is in §5 or §7; no invented names, SQL keywords, or `#` comments
    (Cagara comments are `--` and `{- ... -}`).
14. **Compile:** `cagara file.cagara` exits 0 and prints exactly one `-- main` statement.

---

## 13. Suggested prompt skeleton for an orchestrator

```text
You are writing Cagara 0.8.5. Read CAGARA.md in full before answering.
Write one complete .cagara file, not a fragment and not SQL.
Use only names and forms listed in CAGARA.md; do not invent functions or SQL keywords.
Define every table with a closed `query { ... }` annotation: table "schema" "name".
Use `.column` for columns; a bare name is a definition, never a column.
`select` replaces the row, `update` merges, `agg` groups; joins use `.<left` / `.>right`.
Handle every `maybe` explicitly; a filter after `agg` is `where` (HAVING).
Use `--` comments (never `#`).
Finish with `main = <query>` and run the §12 checklist.

Schema (authoritative):
<paste table definitions>

Task:
<one paragraph>
Dialect (optional): <ansi | postgres | mysql | ...>
Runtime parameters (optional): <name : type, ...>

If a `cagara` binary is available, run `cagara file.cagara` and fix the first reported error
until it exits 0; use `cagara file.cagara --types` to inspect rows. If it is not available,
say that the file was not compiled. If a function the task needs is absent from §7, write a
`sql` template (§8.4) or report it unavailable — do not invent a name.
Return only the file contents in one `cagara` fenced block.
```

For a repo-integrated agent, copy this file to `AGENTS.md` at the project root (or reference it from
one), so the contract is loaded automatically. For a hosted model, the smallest self-sufficient
subset is Start here + §0 + §4.2 + §5 + §7 + §10 + §11 + §12; it omits layout, literals, types,
modules, and custom SQL, so the full file is still the safer choice.