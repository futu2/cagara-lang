# A Cagara guide

Cagara is a small typed query language that describes a SQL query as a
**typed value**. You build a query by starting from a table and passing it
through a pipeline of stages. Because the whole query is a value, the compiler
can check it — unknown columns, ungrouped fields, `NULL` misuse, and misplaced
aggregates are all reported before any SQL reaches a database.

This guide is meant to be read start to finish. Every example is compiled
output you can reproduce with the `cagara` binary.

- [1. The shape of a program](#1-the-shape-of-a-program)
- [2. Tables: declarations, not connections](#2-tables-declarations-not-connections)
- [3. Pipelines and the `&` operator](#3-pipelines-and-the--operator)
- [4. Columns and expressions](#4-columns-and-expressions)
- [5. Choosing columns: `select` and `update`](#5-choosing-columns-select-and-update)
- [6. Filtering, sorting, and paging](#6-filtering-sorting-and-paging)
- [7. Aggregation](#7-aggregation)
- [8. Nulls](#8-nulls)
- [9. Joins](#9-joins)
- [10. Window functions](#10-window-functions)
- [11. Set operations and `distinct`](#11-set-operations-and-distinct)
- [12. Functions, types, and the prelude](#12-functions-types-and-the-prelude)
- [13. String and date functions in practice](#13-string-and-date-functions-in-practice)
- [14. Writing your own SQL with `sql` templates](#14-writing-your-own-sql-with-sql-templates)
- [15. Modules](#15-modules)
- [16. What the compiler emits](#16-what-the-compiler-emits)
- [17. Command line](#17-command-line)
- [18. Errors you will meet](#18-errors-you-will-meet)
- [19. Style guide](#19-style-guide)
- [20. Where to go next](#20-where-to-go-next)

---

## 1. The shape of a program

A Cagara file is a sequence of top-level definitions. Comments start with `--`
and run to the end of the line. A `---` line documents the definition below it
and a `--!` block documents the file; `cagara doc` turns them into a reference,
and `cagara doc --prelude` prints the prelude's own (see §17).

```cagara
-- A definition is `name = expression`, optionally with a type annotation.
users : query { id = int, name = string, age = int, active = bool } =
  table "public" "users"

adults =
  users
  & where (.age >= 18 && .active)
  & select { id = .id, name = .name }
  & order [asc .name]
  & limit 10

-- `main` is the definition printed by `cagara file.cagara`.
main = adults
```

### Declaring several tables at once

A module that mirrors one schema can say so once. `catalog` is a *declaration*, not a
value: it lowers to one ordinary definition per entry, exactly as if each had been
written out.

```cagara
--- The public schema.
catalog "public" {
  --- The user table.
  users = { id = int, name = string, age = int, active = bool },
  orders = { id = int, user_id = int, amount = float }
}
```

The columns are a record type, and a `---` block above an entry documents that table —
`cagara doc` shows it, and the language server's outline lists each entry. `catalog` is
not a keyword, so a definition may still be called `catalog`.

Three ideas carry most of the language:

1. **A query is a value.** `users` is not a connection or a handle; it is a
   description of a relation. `adults` is another one, derived from it.
2. **A pipeline is built with `&`.** Each stage takes the query on its left and
   produces a new query.
3. **The compiler knows your columns.** Every row has a fixed set of named
   columns with types, and the pipeline carries that record from stage to stage.

There is no `SELECT` keyword, no `FROM`, and no statement structure. Those come
out the other end as SQL.

The definition named `main` is the file's entry point. The other definitions
are helpers that build values for it; use `--only NAME` when you want to
inspect one of them directly. A file without `main` is still checked, but it
prints no SQL because it is a library.

Definitions start in column 0; every continuation line is indented. A line that
starts with an *identifier* in column 0 begins a new definition, so an
unindented continuation that starts with a name is reported as a layout error; a
line that starts with an operator (`& where …`) is a continuation and is
accepted. A top-level `;` is an optional item terminator, useful when generated
code cannot guarantee indentation. The formatter leaves a `;`-terminated item
exactly as written — terminator included — rather than re-laying it out.

### Column references start with a dot

`.name` means "the column `name` of the input row". This small syntax does a lot
of work: it makes column references visually distinct from function names and
lets the compiler tell them apart unambiguously.

---

## 2. Tables: declarations, not connections

A table declaration gives the compiler the table's name and row schema. It does
**not** connect to a database or inspect a live catalog. Nothing here is
verified against a real server; your annotation is the source of truth.

```cagara
users : query { id = int, name = string, age = int, active = bool } =
  table "public" "users"

orders : query { id = int, user_id = int, amount = float, status = string, created_at = date } =
  table "public" "orders"
```

`table "schema" "name"` takes two string literals. The annotation is mandatory:
every physical column needs a concrete SQL value type, recursively through `list`
and `maybe`. Type variables and open rows remain available in query helpers.

### A table made of literal rows

When the data is small and known now, `values` writes the rows out instead of
naming a physical table. The row type is inferred from the records, so a
standalone table needs no annotation:

```cagara
people = values [
    { id = 1, name = "ada", score = 9.5 },
    { id = 2, name = "bob", score = 7.0 }
  ]

main = people & where (.score > 8.0) & select { .id, .name }
```

Every row has to name the same columns in the same order; the empty list is the
only source that cannot infer its row, so it needs one:
`none : query { id = int } = values []`.

The fields are *data*, not expressions over the input: `.id` is not available
inside a values row, and an aggregate or window call is refused. A call that
only builds a constant is fine and is how a typed literal is written —
`toDate "2025-01-01"`, `toDecimal 10 2 1.5`, and `nothing`/`just 1` for a
nullable column. A bare string literal stays a `string`, so write `toDate` when
the column is a `date`.

Trino/Presto/Athena, PostgreSQL and DuckDB get the native table-valued
`VALUES` constructor; every other target gets one `SELECT` per row joined with
`UNION ALL`, because those are the two forms the targets actually read. The
result behaves like any other table either way: it can be filtered, joined,
grouped, and reused.

One edge is refused: a `list` column whose rows are all NULL (including an
empty table) has no array type the SQL can spell portably, so write a row with
a real list value.

### A table made of a data file's rows

A list too large to keep in the source can live in a data file. `csv`, `json`,
`toml` and `yaml` each read one file at compile time and become the rows of a
`values` table:

```cagara
ids = values (csv "data/ids.csv")

main = ids & where (.cino == "170290003760669") & select { .cino }
```

The call is replaced by the records the file holds, so everything downstream is
an ordinary `values`: no annotation is needed, the columns and types are
inferred, and the rows are embedded in the SQL — the file is read at compile
time, never at run time. The path is resolved against the directory of the file
that writes the call, the same rule an `import` uses.

CSV has no types: every cell is a `string`, an empty unquoted cell is `nothing`,
and a quoted empty cell (`""`) is the empty string. A column of account numbers
therefore stays text, and the query converts with `toInt`, `toFloat`, `toDate`
or `toTimestamp` where it needs a number or a date. JSON, TOML and YAML carry
types, and an array cell is a `list`.

The columns are the header or the union of the objects' keys, in first-seen
order; a key missing from one object is `nothing` in that row. A column with any
`nothing` becomes a `maybe` and its other values are `just x`, exactly as if
written by hand. A column that is `nothing` in every row has no type to infer,
so annotate the definition:
`t : query { note = maybe string } = values (json "rows.json")`.

A column has one type: a whole number beside a fractional one promotes the
column to `float`, while text beside a number is refused. An empty list cell is
refused too, because the language cannot write a list with no element type. A
file that cannot be read or parsed is a diagnostic at the call, naming the file
and the row or column.

The file is a source of the query: `cagara` and `cagara build` read it on the
next run, and the language server re-reads it on the next save or watched-file
event.

The scalar types are:

| Type | SQL equivalent | Notes |
|---|---|---|
| `int` | integer | 64-bit; `/` truncates toward zero |
| `float` | floating point / decimal | no implicit conversion to or from `int` |
| `string` | character text | literals in double quotes |
| `bool` | boolean | `true` / `false` comparisons produce it |
| `date` | date | string literals widen to it |
| `timestamp` | timestamp | string literals widen to it |
| `json` | JSON / JSONB | opaque; `listToJson` and `jsonToList` bridge it to `list` |

There is also `maybe a`, a value that may be SQL `NULL`; see
[section 8](#8-nulls).

There are no user-declared types. A name in a type position is either one of the
constructors above or a **type variable**, and a type variable is written with a `?`
sigil — the `?a` in `id : ?a -> ?a`. The sigil is what makes a typo reportable:
`amount = decimol` is `unknown type 'decimol'`, with the list of names the language
does have, rather than a silently-polymorphic column that would accept anything.

That matters because polymorphism is not a licence to be vague: a column annotated
`a = ?x` really can be used as a `string` in one place and an `int` in another, and
nothing rejects it. So use the constructor names verbatim for a column that has to
mean something specific, and reach for `?a` only when you do mean "any type".

A column may be declared nullable:

```cagara
users : query { id = int, deleted_at = maybe timestamp } = table "public" "users"
```

### Literals

| Literal | Type |
|---|---|
| `42` | `int` |
| `1.5` | `float` |
| `"hello"` | `string` |
| `true` / `false` | `bool` |

A string ends at the end of its line, so a missing closing quote is reported
near where you made the mistake instead of swallowing the rest of the file.

Numeric literals are *polymorphic when their context calls for it*, exactly like
Haskell's: `1.5` is a `float`, but `1` can be used where a `float` is expected.
This is the **only** implicit conversion. Values never convert implicitly:

```cagara-fragment
bad = orders & select { x = .amount + .user_id }   -- int and float: type error
```

---

## 3. Pipelines and the `&` operator

`&` applies the stage on its right to the query on its left. It is
left-associative and sits just above `$` — the loosest operator — so a pipeline
reads top to bottom:

```cagara-fragment
revenue =
  orders
  & where (.status == "paid")
  & select { user_id = .user_id, amount = .amount }
  & order [desc .amount]
  & limit 10
```

Each stage has a type. `where` takes a query and a predicate and returns a
query; `select` takes a query and a record of fields and returns a query.
`&` just applies one to the other, so `q & where p` means `where p q`. The
subject comes last — the same convention as the whole prelude, and the reason
partial application works so well (see [section 12](#12-functions-types-and-the-prelude)).

### One spelling per stage

A stage is a named definition applied with `&`: `q & where p` means `where p q`.
There is no alias family and no join symbols. The language used to carry ten
stage aliases (`&?`, `&=`, `&+`, `&*`, `&.`, `&-`, `&|`, `&!`, `&^`, `&~`) and
four join symbols (`?`, `<?`, `?>`, `<?>`); a scan of the author's 736-file port
found eleven uses of the aliases and none of the join symbols, against 379 named
stage links. A second spelling for every operation is a second grammar to learn,
parse, format and document, so the named stage is the only spelling now:

```text
users & where .active & innerJoin orders (.<id == .>user_id) & limit 10
```

The operators besides arithmetic and comparison are:

| Operator | Named form | Meaning |
| --- | --- | --- |
| `&` | — | the pipeline: `x & f` is `f x` |
| `>>>` / `<<<` | — | composition, forwards / backwards: `f >>> g` is `g` after `f` |
| `$` | — | application, loosest of all: `f $ x` is `f x` |
| `??` | `coalesce default x` | the value, or a fallback |
| `++` | `concat a b` | string concatenation |
| `<>` | — | combine: concatenation, or first-present on `maybe string` |

#### Why the operator table still exists

Precedence is a property of the language, not of a module: it has to be known
before a file is read, so no `infixl` line can declare it. The table in
`cagara-syntax`'s `ops` is fixed, and a spelling that is not in it is a compile
error pointing at the operator rather than a silently different parse:

```cagara-fragment
a = 1 + 2 * 3   -- 7: `*` binds tighter than `+`
b = f $ g x     -- f (g x)
```

What each operator *means* is an ordinary prelude definition (`_&&_`, `_++_`,
`_??_`), so spelling and meaning live in the two places they belong.

---

## 4. Columns and expressions

Inside a stage, `.name` refers to the input row's `name` column. Expressions
combine columns, literals, and functions with the usual operators.

```cagara-fragment
t = orders & select {
  id = .id,
  gross = .amount * 1.2,
  label = upper .name,
  is_big = .amount > 100.0,
  both = .amount > 100.0 && .status == "paid"
}
```

### Local bindings

`let name = value in body` names an intermediate value inside an expression.
It is lexical, monomorphic, and inlined at compile time — no SQL stage is added:

```cagara-fragment
t = orders & select {
  id = .id,
  total = let base = .amount * 1.2 in base + 1.0,
  doubled = let x = .id in x + x
}
```

The binding cannot refer to itself (there is no `let rec`). Use a top-level
definition instead when the helper must be polymorphic or shared between
definitions; top-level definitions are generalized, local bindings are not.

### Operator precedence

From tightest to loosest. The levels are fixed by the compiler; a larger number
binds tighter, and application (`f x y`) is tighter than any operator. A source
file cannot declare an operator or change one's level.

| Level | Operators | Associativity |
|---|---|---|
| — | application (`f x y`) | left |
| 23 | `>>>` `<<<` (composition) | right |
| 21 | `??` | right |
| 19 | `*` `/` `%` | left |
| 17 | `+` `-` | left |
| 15 | `<>` (combine — see §strings) | right |
| 13 | `==` `!=` `<` `<=` `>` `>=` | left |
| 11 | `&&` | left |
| 9 | `\|\|` | left |
| 1 | `&` | left |
| 0 | `$` | right |

Two consequences worth remembering:

```cagara-fragment
-- ?? binds tighter than arithmetic, so this is COALESCE(s, 0) + 1
a = t & select { x = .s ?? 0 + 1 }

-- <> is right-associative, like the :: of list languages
b = t & select { l = .first <> " " <> .last }
```

This table is a summary, not the definition: an operator's precedence is what
the compiler's fixed table says. Every operator is fixed there — arithmetic,
comparison, logic and concatenation, the pipeline, and all four combinators
(`&`, `$`, `>>>`, `<<<`) alike — and the prelude supplies their meanings (see
[One spelling per stage](#one-spelling-per-stage)). The gaps
in the numbering leave room for the operators Cagara has that Haskell does not.
The words `infixl` and `infixr` below are Haskell's names for associativity,
used only to compare the two languages; they are not Cagara syntax.

Two associativities differ from Haskell on purpose, both harmless: `&&` and
`||` are `infixl` where Haskell writes `infixr` (both are associative, so the
parse tree is the only difference), and the comparisons are `infixl` where
Haskell writes `infix 4` (non-associative). Cagara's comparisons could be made
non-associative too, but that needs a third entry form in the table, and
`a < b < c` is already rejected as a type error.

`/` on `int` truncates toward zero and `%` keeps the dividend's sign in **every**
dialect — the compiler emits a dialect-appropriate expression rather than
relying on whatever `/` means locally.

### Arithmetic is not overloaded across types

`+ - * /` work on `int` with `int`, or `float` with `float`. Mixing is an
error, and the fix is an explicit cast: `toFloat .user_id`, `toInt .amount`.
`%` is the exception: the prelude defines it for `int` only, so there is no
float remainder — convert with `toInt` first, or write the remainder you need as
a `sql` template.

### Conditionals

`ifThenElse` lowers to a searched `CASE` expression. Both branches must have the
same type.

```cagara-fragment
size = orders & select { id = .id, bucket = ifThenElse (.amount > 100.0) "big" "small" }
```

```sql
SELECT id, CASE WHEN (amount > 100.0) THEN 'big' ELSE 'small' END AS bucket FROM public.orders;
```

When there are more than two cases, `case` writes the chain without nesting:

```cagara-fragment
size = orders & select {
  id = .id,
  bucket = case {
    .amount > 1000.0 => "huge";
    .amount > 100.0 => "big";
    true => "small"
  }
}
```

```sql
SELECT id, CASE WHEN (amount > 1000.0) THEN 'huge'
                WHEN (amount > 100.0) THEN 'big'
                ELSE 'small' END AS bucket FROM public.orders;
```

Arms are separated by `;` (not `,`, which a record uses) and the whole thing is
braced, so a `case` nests inside a record, an argument list, or another `case`
without ambiguity. Each arm is `condition => value`, using the same `=>` a
lambda does. The conditions are tried top to bottom and the first true one
wins.

The last arm is a condition like any other; writing `true => value` is the
default, and it is **required**. That is what makes the expression total: SQL's
`CASE` with no matching branch is `NULL`, but a `case` takes its type from its
arms, so without a default it would claim a non-null value it can fail to
produce. `true` is the only condition that needs no column, so
`case { true => 7 }` is legal and is just `7`.

The conditions and the values are all expressions over the same row, and every
value must have one type — the same rules `ifThenElse`'s three arguments obey:

```cagara-fragment
-- A condition must be a bool, and must not be nullable: a NULL cannot choose
-- an arm. Use `coalesce` or `isNotNull` first, as in `where`.
bad  = orders & select { b = case { .amount => 1; true => 0 } }
bad2 = people & select { b = case { .score > 10 => 1; true => 0 } }   -- .score is maybe
good = people & select { b = case { coalesce 0 .score > 10 => 1; true => 0 } }
```

Because the arms share one phase, a `case` whose arms are aggregates is an
aggregate and belongs in `agg` where `sum` belongs:

```cagara-fragment
q = orders & agg { k = group .user_id, b = case { count > 3 => coalesce 0.0 (sum .amount); true => 0.0 } }
```

### Casts

Casts are named by their **result** type: `toInt`, `toFloat`, `toBool`,
`toString`. There is no implicit conversion between ordinary expressions.

A name is **overloaded by its source**, so `toInt` accepts either a `float`
(a narrowing) or a `string` (a parse) — the same destination reached from
different places. Each `to*` also has a `from*` spelling that names the source
instead, which reads better where the column's type is the surprising part:
`fromString .man_grade` says the value is text being read as a number. They are
the same function.

`toDecimal precision scale x` gives a value the exact type —
`toDecimal 18 2 .amount` is `CAST(amount AS DECIMAL(18, 2))` and its Cagara type is
`decimal 18 2`. That type is what money should be declared as: binary floating
point cannot represent it, and `--types` says which scale a value has.

```cagara
money : query { id = int, total = decimal 10 2 } = table "sales" "orders"
q = money & select { .id, .total }          -- total : decimal 10 2
```

The parameters are checked where they are written (`0 ≤ s ≤ p ≤ 38`). Arithmetic
does **not** convert: `+` and `-` take two operands of the same `decimal p s` and
return that type, so a chain works without casts —

```cagara-fragment
q = money & select { gross = .total + .tax }        -- decimal 10 2, still
bad = money & select { mixed = .total + .other }    -- decimal 10 2 + decimal 12 2: error
```

— and the declared width is the promise about how large a value can be.
Multiplication follows it too, and its product is exact: the engine computes it at
a scale that is the sum of the operands', so the value may carry more digits than
the type — `toDecimal 10 2 (.a * .b)` brings it back, and `toString` shows what the
engine kept. Division is refused, and the reason is the engines rather than the
type system: PostgreSQL keeps a decimal quotient exact, DuckDB promotes it to
`DOUBLE`, so the same rule cannot hold on both. `toDecimal 12 2 .total` is how a
value changes scale.

Aggregates do the widening instead: `sum .total` is `maybe (decimal 38 2)` and
`avg .total` the same, because 38 digits with the operand's scale is what the
portable family holds; `min`/`max` keep the operand's type. A comparison follows the
same rule as arithmetic — one type on both sides — so comparing two different
parameters means bringing them together first:
`(toDecimal 12 2 .a) == (toDecimal 12 2 .b)`.

`toInt` truncates a `float` toward zero in every dialect, and `toFloat` produces
a 64-bit double; the backend casts to the matching SQL width (`BIGINT`,
`DOUBLE PRECISION`/`DOUBLE`/`FLOAT`/`FLOAT64`) rather than a 32-bit
`INT`/`FLOAT`. `toString` also accepts a `bool` and returns `"true"`/`"false"`.

A cast that cannot be performed **fails the query**. Where the value may not be
convertible — a `string` column holding a code, say — use the `try*` forms
instead: `tryInt`, `tryFloat`, `tryDecimal`. They return `maybe`, because the
NULL has to be handled somewhere:

```cagara-fragment
q = t & select { n = coalesce 0 (tryInt .code) }
```

Every target is covered: where `TRY_CAST` exists it is used directly, and on
SQLite and PostgreSQL — which have no such function — the prelude emulates it,
so an unparseable value gives `nothing` rather than SQLite's `0` for `'abc'` or
PostgreSQL's raised error. See [SQL dialect support](SQL-DIALECTS.md).

### Identifiers are quoted when needed

A column name that is not a lowercase word, or that collides with a reserved
word, is quoted in the generated SQL using the dialect's quotes:

```sql
SELECT id, (amount > 100.0) AND (status = 'paid') AS "both" FROM public.orders;
```

That is automatic; you never quote a name yourself.

---

## 5. Choosing columns: `select` and `update`

These two stages are the ones people mix up, so it is worth being precise.

**`select` replaces the whole row.** The output row is exactly the fields you
list, in the order you list them.

```cagara-fragment
picked = users & select { id = .id, label = upper .name }
```

```sql
SELECT id, UPPER(name) AS label FROM public.users;
```

**`update` merges over the row.** A name the input already has keeps its
position and takes the new expression; a name it does not have is appended;
everything else passes through untouched.

```cagara-fragment
greeting = users & update { age = .age + 1, display_name = .name }
```

```sql
SELECT id, name, age + 1 AS age, active, name AS display_name FROM public.users;
```

Note `age` stayed in third position (it existed) and `display_name` was appended.
So `update` is how you rename or recompute a column, and `select` is how you
decide which columns to publish.

```cagara-fragment
-- Drop password_hash by naming what is published; give name its public label.
public_users = schema.users & select { .id, display_name = .name }
```

The stage is written by name; there is no operator alias for it:

```cagara-fragment
public = users & update { name = upper .name } & select {.id, .name}
```

```sql
SELECT id, UPPER(name) AS name FROM public.users;
```

### The `{.name}` shorthand

A field written `{.name}` is short for `{name = .name}`. It mixes freely with
computed fields:

```cagara-fragment
t = users & select {.id, label = upper .name}
```

Use this to select existing columns; use `name = expr` to compute or rename.

### Fields are static

Every row is fully known: a field list names every output column, and the
compiler knows the resulting row before any SQL is emitted. `omit` drops one
column, while `prefix` and `suffix` rewrite names through type-level row maps.

### Dropping a column: `omit`

`omit "k"` removes one column and leaves every other column exactly where it
was:

```cagara-fragment
public_users = schema.users & omit "password_hash"
```

```sql
SELECT id, name, age, active FROM public.users;
```

This is the one thing `select` cannot express, and the difference is worth
knowing. `select` is a whitelist, so it fails *closed*: a column added to
`users` tomorrow is silently not published. `omit` is a blacklist and fails
*open*: the new column passes through. Pick whichever behaviour you want,
deliberately.

Because `omit` knows the row it produces, later stages see the column is gone:

```cagara-fragment
ok  = users & omit "age" & where (.active)
bad = users & omit "age" & where (.age > 1)   -- error: no column `age`
```

And it composes like any other transformation, because the row it produces is
computed from the query it is applied to:

```cagara-fragment
no_id = omit "id"      -- one definition...
a = users & no_id      -- ...used on different tables
b = orders & no_id
```

`a` is `users` without `id`; `b` is `orders` without `id`. The key must be a
*literal* where the stage is applied — the column has to be known when the query
is checked — so a computed name is refused:

```
error: `omit` needs a literal column name, such as `omit "password_hash"`: the column must be known when the query is checked
```

It may still reach the stage through a helper's parameter, because the label is
bound at the call site: `no_id = k => q => omit k q` then `users & no_id "id"`.

### Rewriting names: `prefix`, `suffix`, and `rename`

`prefix "text"` and `suffix "text"` apply a rewrite to **every** column name:

```cagara-fragment
prefixed = users & prefix "u_"               -- id -> u_id, name -> u_name, ...
suffixed = users & suffix "_v2"              -- id -> id_v2, ...
```

```sql
SELECT id AS u_id, name AS u_name, age AS u_age, active AS u_active FROM public.users;
```

A name rewrite keeps field order and types; only labels change, and the rewrite
is injective (`suffix "_2"` takes `a_2` to `a_2_2`), so a rewrite cannot make two
columns collide. Removing a column is `omit`'s job; the error it raises for a
column that is not there is the one to expect from this family of stages
(`no column 'salary'; available: id, name, age`).

One column is `rename "new" "old"`:

```cagara-fragment
moved = users & rename "years" "age"      -- age -> years, everything else kept
```

It is one stage, not `update` followed by `omit`, so both mistakes are errors: a
source name the row does not have (`no column 'nope'`) and a target name already
taken (`'id' is already a column`). The `update`/`omit` pair gets the first one
wrong in particular — `update` *appends* a name it does not find, so a typo adds a
column instead of failing.

There is no `pick`, `mapKeys`, or `Labels` type. Row maps keep names in the
row algebra while preserving ordinary type unification. See the
[row type reference](ROW-TYPES.md) for the rules.

| You want | Write |
|---|---|
| keep these columns | `select {.a, .b}` |
| drop one column | `omit "b"` |
| rename one column | `rename "new" "old"` |
| add a prefix or suffix to every key | `prefix "u_"` / `suffix "_v2"` |
| recompute a column in place | `update {a = .a + 1}` |
| keep both sides of a join | nothing — the right one becomes `right_<name>` |

One trap is worth stating here, because the two stages look similar:
`update {new = .old}` **appends** `new` and keeps `old` in place, so it adds a
column rather than moving one. `rename "new" "old"` is the stage that moves one;
use `prefix` or `suffix` when changing every column name. Section
[5](#5-choosing-columns-select-and-update) covers `update` in full.

**Keeping both sides of a join.** Nothing to do: a name both inputs have keeps the
left value under its own name and gives the right one `right_<name>`, so both are
readable. `.<x` / `.>x` belong to the join predicate only, so `.>id` is **not**
available after the join — `.right_id` is:

```cagara-fragment
order_names =
  orders
  & innerJoin users (.<user_id == .>id)
  & select { .id, .right_id, .name, .amount }     -- orders.id, users.id
```

See [section 9](#9-joins) for the join output rules this follows from.

---

## 6. Filtering, sorting, and paging

`where` keeps rows for which the predicate is true. It takes a `bool`
expression.

```cagara-fragment
adults = users & where (.age >= 18 && .active)
```

`order` sorts. Every sort key is written with `asc` or `desc` — there is no
bare-key form — and takes an expression rather than just a column:

```cagara-fragment
ranked = orders & order [desc .amount, asc .id]
```

**NULLs sort last in both directions.** This is a deliberate choice that makes
the two directions stable with respect to each other, and the compiler emits
whatever each dialect needs to achieve it (`NULLS LAST`, or a leading
`CASE WHEN x IS NULL` key where the dialect lacks it).

`nullsFirst (asc .due)` overrides it for one key — "the rows with no date first" —
and `nullsLast` states the default. Both wrap a *direction*, so `nullsFirst .due`
is an error: where NULLs go depends on the direction the default already chose.

```cagara-fragment
unscheduled_first = tasks & order [nullsFirst (asc .due), asc .id]
```

`limit` and `offset` cap and skip rows, and **the order matters** — they are pipeline
stages, so each one acts on what the one before it returned:

```cagara-fragment
-- Page 2, twenty per page: skip twenty, then take twenty.
page2 = orders & order [asc .id] & offset 20 & limit 20

-- The other order means something else: take the first twenty, then skip twenty of
-- those — which is no rows at all.
nothing = orders & order [asc .id] & limit 20 & offset 20
```

`limit 5 & offset 2` keeps rows 3 to 5: five rows are taken, then two are skipped.
`offset 2 & limit 5` keeps rows 3 to 7: two are skipped, then five are taken. The
first of those is legal and almost never what was meant, so the compiler says so —
a warning, not an error, because "skip rows *within* the first n" is a real
question even if it is rarely the one being asked.

The compiler folds the first into `LIMIT 3 OFFSET 2` and the second into
`LIMIT 5 OFFSET 2`, so neither is surprising in the SQL — it is the pipeline
reading, kept all the way down.

A `distinct` cannot follow an `order` whose key the projection dropped — that
pair is an error, because the sort key is neither sortable under `DISTINCT` nor
safe to carry into it.

**Lists are values.** `arrayAgg` collects a group's values into one (`xs : list int`), `[1, 2, 3]`
is a list literal, `<>` concatenates two — the same combining operator the strings use — and
`listLength`/`listContains` measure and search one, and `unnest xs` turns one back into rows (a
`CROSS JOIN LATERAL`, so the other columns repeat; the element is called `value`). The array
type is also on Trino, Spark/Databricks, ClickHouse and BigQuery; `unnest` is lowered everywhere the
list type is — PostgreSQL/DuckDB/ANSI use a LATERAL subquery, Trino `CROSS JOIN UNNEST`, ClickHouse
`ARRAY JOIN`, Spark `LATERAL VIEW explode`, BigQuery `CROSS JOIN UNNEST` — and a target without the
type refuses the query. ANSI has no lambda either, so `listMap`/`listFilter`/`listFlatMap` use
standard ordered `UNNEST` and `ARRAY_AGG`; BigQuery's are correlated `ARRAY(SELECT …)` subqueries.
A `json` value is opaque: `listToJson` builds a JSON array, and `jsonToList` answers
`maybe (list json)` (`nothing` for valid JSON that is not an array). Spark/Databricks and ClickHouse
can build one but not read one back as a nullable array, so `jsonToList` refuses there.

`asc` / `desc` take an expression, not another sort key: `asc (desc .x)` is a
type error. A key without a direction is one too: `order [.a]` is refused with
"a sort key must say its direction". A window `partition` is the one key list
that has no direction to give, so its keys are written without `asc`/`desc`.

### How `where` positions affect the SQL

`where` fuses into the query below it when that is safe:

```cagara-fragment
a = orders & where (.status == "paid") & select {.id, .amount} & where (.amount > 10.0)
```

```sql
SELECT id, amount FROM public.orders WHERE (status = 'paid') AND (amount > 10.0);
```

A `where` after `agg` is a boundary too. The predicate names an aggregate
output, so the aggregate is lowered into a subquery and the filter sits outside
it:

```cagara-fragment
b = orders & agg { n = count } & where (.n > 5)
```

```sql
SELECT COUNT(*) AS n FROM public.orders HAVING COUNT(*) > 5;
```

The filter belongs to the group, so it is the aggregate's `HAVING` — the column
it names (`n`) is written as the expression it stands for.

A `limit` is also a boundary, and so is an `order` or `limit` sitting between
the `agg` and the `where`: SQL cannot filter on a limited result in the same
`SELECT`.

```cagara-fragment
c = orders & select {.id} & limit 5 & where (.id > 1)
```

```sql
SELECT id FROM (SELECT id FROM public.orders LIMIT 5) AS t1 WHERE (id > 1);
```

You never write the subquery yourself — but knowing when one appears explains
the SQL you get.

---

## 7. Aggregation

`agg` reduces the input to groups. Fields marked `group` identify each group;
every other field must be an aggregate expression. There is no implicit
grouping: the compiler will not guess.

```cagara-fragment
by_user =
  orders
  & agg {
      user_id = group .user_id,
      revenue = sum .amount,
      orders = count
    }
```

```sql
SELECT user_id, SUM(amount) AS revenue, COUNT(*) AS orders FROM public.orders GROUP BY user_id;
```

If **no** field is grouped, the result is one row for the whole input — a global
aggregate:

```cagara-fragment
totals = orders & agg { total = sum .amount, n = count }
```

```sql
SELECT SUM(amount) AS total, COUNT(*) AS n FROM public.orders;
```

### Ungrouped columns are rejected

This is the error the type system exists to catch:

```cagara-fragment
bad = users & agg { n = count, name = .name }
```

```
error: field `name` uses a column that is not grouped; wrap it in `group` or aggregate it
```

Adding `name = group .name` fixes it.

### Aggregates do not nest

An `agg` field is **one** aggregate expression. `sum (sum .age)` is rejected:

```
error: this argument contains an aggregate; aggregates cannot nest
       (aggregate in an earlier `agg` stage)
```

To combine aggregates, use an earlier `agg` stage and then compute on its
output. Aggregates also belong only in `agg`; putting one in `select` is its own
error, with its own message:

```
error: field `s` is an aggregate; aggregates belong in `agg`, not `select`
```

### Aggregates return `maybe`

`sum`, `avg`, `min`, and `max` return `maybe` because SQL produces `NULL` for an
all-`NULL` or empty input. `count`, `countOf`, and `countDistinct` return a
non-null `int`. A *filtered* aggregate keeps its own result type: `filtered p
(sum .x)` is still `maybe`, and `filtered p count` is still non-null `int`. See
the next section.

### Nullable aggregate inputs

Every aggregate accepts a column declared `maybe` under its own name, because SQL
already skips `NULL` in all of them — `SUM`, `AVG`, `MIN`, `MAX`, `COUNT(x)` and
`COUNT(DISTINCT x)`:

```cagara-fragment
q = t & agg {
  total = coalesce 0 (sum .amount),
  average = avg .amount,
  n = countOf .code
}
```

`countOf` and `countDistinct` are worth a word, because their `COUNT` skips NULLs by
definition: counting the non-null values of a nullable column is what they are *for*,
and the result is never nullable. (`countOfMaybe` and `countDistinctMaybe` still
exist as aliases, for queries written against them.)

This is not the same as coalescing first. Over `[NULL, 5]`, `avg .amount` is
`5`, while `avg (coalesce 0 .amount)` is `2.5`; `min .amount` over `[NULL, 5]`
is `5`, while the coalesced form is `0`. Use `coalesce` when a missing value
should count as a default; use the nullable overload when SQL's null-skipping
meaning is what you want. They still return `maybe` for an all-`NULL` or empty
input, and the count forms return non-null `int`. To filter as well, wrap the
aggregate: `filtered (.status == "paid") (sum .amount)` keeps the same type.

### Filtered aggregates

An aggregate is a value — `expr agg ?r a` is a type — so the three ways to
modify one are *applications of it*, not more names:

| Combinator | Meaning | Example |
| --- | --- | --- |
| `filtered p a` | the rows `p` keeps | `filtered (.status == "paid") (sum .amount)` |
| `distinctAgg a` | distinct arguments | `distinctAgg (countOf .user_id)` |
| `over spec a` | the aggregate as a window | `over { partition = [.user_id] } (sum .amount)` |

They compose, which a name per function could not:
`distinctAgg (filtered p (sum .x))` is `SUM(DISTINCT CASE WHEN p THEN x END)`.

A predicate on an aggregate's **input rows** is `filtered`, the portable
spelling of SQL's `SUM(x) FILTER (WHERE p)`: the filter changes which rows reach
each aggregate, not which groups are kept.

```cagara-fragment
sales = orders & agg {
  user_id = group .user_id,
  paid = filtered (.status == "paid") (sum .amount),
  refunded = filtered (.status == "refunded") (sum .amount),
  n_paid = filtered (.status == "paid") count
}
```

```sql
SELECT user_id,
       SUM(amount) FILTER (WHERE status = 'paid') AS paid,
       SUM(amount) FILTER (WHERE status = 'refunded') AS refunded,
       COUNT(*) FILTER (WHERE status = 'paid') AS n_paid
FROM public.orders
GROUP BY user_id;
```

The predicate is a non-null `bool` over the input row and cannot contain an
aggregate or window. It is evaluated before grouping, so it may name a column
that is not a group key (`status` above). A group with no matching rows is
`NULL` for a filtered `sum`/`avg`/`min`/`max`, and `0` for a filtered count —
SQL `FILTER`'s own behaviour, with no `ELSE` to add. A target that has no
`FILTER` clause gets `SUM(CASE WHEN p THEN x END)` instead, which means the same
thing; do not write the `ELSE 0` yourself either way, because for `avg` it
changes the denominator and for the other value aggregates it turns an empty
group's `NULL` into `0`.

When **every** aggregate in the stage shares one predicate, filter before
`agg` instead:

```cagara-fragment
paid = orders & where (.status == "paid") & agg { user_id = group .user_id, total = sum .amount }
```

That filters the rows once. `filtered` is for the case where different
aggregates in one stage need different predicates:
`agg { paid = filtered (.status == "paid") (sum .amount), all = sum .amount }`.

---

## 8. Nulls

Nullability is a real part of the type system, not an afterthought. `maybe a` is
the type of a value that may be SQL `NULL`, and — importantly — **a type
variable in a signature means a non-null type**, so `expr ?g ?r a` and
`expr ?g ?r (maybe a)` are different types. Operators require non-null arguments.

Where nullability comes from:

| Source | Result |
|---|---|
| A column declared `maybe int` | reads as nullable |
| The possibly-absent side of a left, right, or full join | its columns become `maybe` |
| `sum`, `avg`, `min`, `max` — filtered or not | `maybe` |
| `lag`, `lead`, `over` | `maybe` |
| `count`, `countOf`, `countDistinct` (nullable input or not); `over spec count`, `filtered p count` | non-null `int` |
| `isNull`, `isNotNull`, `isTrue` | non-null `bool` |

Handling nulls explicitly:

| Function | Meaning |
|---|---|
| `x ?? default` / `coalesce default x` | use `default` if `x` is `NULL` |
| `x ?? default` | the same, infix (and it binds tighter than arithmetic) |
| `nothing` | SQL `NULL` at any nullable type — a **literal**, not a function |
| `just x` | mark a non-null value as nullable |
| `nullIf x y` | return `NULL` when `x` equals `y` |
| `isNull x` / `isNotNull x` | test for `NULL`, returning non-null `bool` |
| `isTrue x` | treat a nullable boolean `NULL` as false |
| `eqMaybe x y` | compare nullable values, treating two `NULL`s as equal |

`nothing` has type `maybe a`; a surrounding use fixes `a` (`coalesce 0 nothing`
is `int`). A bare `x = nothing` projection remains `maybe a` until another use
constrains it. `just x` is the opposite direction: it keeps `x` and only changes
its type to `maybe`.

The payoff is that the compiler refuses to let a `NULL` slip into a computation
where it would silently poison the result:

```cagara-fragment
u : query { id = int } = table "public" "users"
o : query { user_id = int, amount = float } = table "public" "orders"

t = u & leftJoin o (.<id == .>user_id) & select {.id, amt = .amount + 1.0}
```

```
error: field `amt`: field `amount`: type mismatch: expected float, found maybe float;
       only one side is nullable: `x ?? default` takes a `maybe`, `just x` makes one
```

The fix is to say what a missing amount means:

```cagara-fragment
t = u & leftJoin o (.<id == .>user_id) & select {.id, amt = coalesce 0.0 .amount + 1.0}
```

`countOf` is how matched rows are counted across a left join, because the synthetic
null-extended row has a `NULL` key and `COUNT(x)` skips it:

```cagara-fragment
matches =
  users
  & leftJoin orders (.<id == .>user_id)
  & agg { id = group .id, n = countOf .user_id }
```

The same count without a nullable helper sums an indicator:

```cagara-fragment
matches =
  users
  & leftJoin orders (.<id == .>user_id)
  & agg { id = group .id, n = coalesce 0 (sum (ifThenElse (isNotNull .user_id) 1 0)) }
```

The nullable overloads of `sum`/`avg`/`min`/`max` similarly preserve SQL's
null-skipping semantics instead of treating a missing value as zero. A `where`
takes a non-null `bool`; to filter on a column that may be `NULL`, decide what
`NULL` means for that predicate — `where (.flag ?? false)` drops such rows,
`whereTrue .flag` is the same choice made for you.

### Dropping the rows where a column is missing

`requirePresent .email` keeps the rows where `email` is not NULL **and** makes
`email` non-null in the output row. Every other column keeps its type and
position. This is the one way to turn "may be null" into "is not null", and it
is what makes a nullable column usable by an operation that refuses one:

```cagara
contacts : query { email = maybe string, phone = maybe string } = table "app" "contacts"
main = contacts & requirePresent .email & select { normalized = upper .email, .phone }
```

`upper .email` is legal only because of the narrowing. The stage names its
column by **reference**, not by a string, so the column tested and the column
narrowed are the same occurrence:

```cagara
contacts : query { email = maybe string, phone = maybe string, id = int } =
  table "app" "contacts"

hasEmail = contacts & requirePresent .email
hasPhone = contacts & requirePresent .phone
```

Each of these is refused, because the label has to come from the column itself:
`requirePresent "email"` (a string is not a reference), `requirePresent .id`
(`id` is `int`, so there is nothing to narrow), and
`requirePresent (upper .email)` (a computed value is not a column).

It is not `where (isNotNull .email)`, which keeps the row but leaves the type
`maybe string` — the checker will then refuse `upper .email`. Writing both is
harmless only if the column is still nullable at the second one; applying it
twice to the same column is refused, because the second has nothing to narrow.

For a full treatment, see the [nullability reference](NULLABILITY.md).

---

## 9. Joins

A join takes another query and a predicate. **The predicate must name which
input each column comes from**: `.<x` is the left input, `.>x` is the right.

```cagara-fragment
user_orders =
  users
  & innerJoin orders (.<id == .>user_id)
  & select { id = .id, amount = .amount }
```

| Function | Keeps |
|---|---|
| `innerJoin q on` | only matching rows |
| `leftJoin q on` | all left rows |
| `rightJoin q on` | all right rows |
| `fullJoin q on` | all rows from both |
| `semiJoin q on` | left rows with a match (left columns only) |
| `antiJoin q on` | left rows with no match (left columns only) |

Using a plain `.x` in a join predicate is a specific, helpful error:

```
error: join predicates must say which input a column comes from:
       `.<x` (left) or `.>x` (right)
```

And `.<x` / `.>x` are **only** valid inside a join predicate. Outside it,
`.id` refers to the joined output row:

```
error: `.<x` and `.>x` refer to the inputs of a join
       and can only be used in a join predicate
```

### Output columns of a join

The output is the left input's columns, then the right input's — including the ones
the left already has, under a renamed key. **On a shared name the left column keeps
its name and the right one becomes `right_<name>`**, so nothing is lost and neither
value is shadowed. A name already taken is prefixed again (`right_right_id`) rather
than numbered.

```cagara-fragment
order_names =
  orders
  & innerJoin users (.<user_id == .>id)
  & select { .id, .right_id, .name, .amount }     -- orders.id, users.id
```

`.<x` / `.>x` name the inputs only *inside* the predicate; after the join the two
columns are `.x` and `.right_x`.

### Left joining a summary

`lookupJoin` is `leftJoin` under a second name: it keeps unmatched left rows,
which have NULLs for the right columns, and it has exactly `leftJoin`'s
multiplicity — duplicate right matches produce duplicate output rows. Aggregate
the right side when you want one summary row per key.

```cagara
customers : query { id = int } = table "public" "customers"
orders : query { customer_id = int } = table "public" "orders"
summary = orders & agg { customer = group .customer_id, n = count }
main = customers & lookupJoin summary (.<id == .>customer) & select { .id, .n }
```

The right-hand aggregate makes the match key unique, which is what a lookup
wants. Use `innerJoin` when unmatched left rows should be dropped — or keep the
left join and drop them afterwards, which is the next section.

### Nullability after an outer join

After a left join, the right side's columns are `maybe` (never doubly so), and
the join predicate itself still sees the plain, non-null types. This is what
makes the errors in [section 8](#8-nulls) appear exactly where the null could
originate.

To keep only the rows where a joined column really matched, narrow it with
`requirePresent`. It filters the NULL rows out and makes the column non-null in
the output row, so an operation that refuses a `maybe` accepts it afterwards:

```cagara
customers : query { id = int } = table "public" "customers"
orders : query { customer_id = int } = table "public" "orders"
summary = orders & agg { customer = group .customer_id, n = count }

matched = customers & lookupJoin summary (.<id == .>customer) & requirePresent .n
```

`requirePresent` is described with the other null helpers in
[section 8](#8-nulls).

---

## 10. Window functions

A window function computes across a set of rows related to the current one. In
Cagara **a window is an ordinary expression** — it has a value, so it composes,
and you can use it in arithmetic and in `select`/`update` fields.

The spec is a record:

```cagara
spec = { partition = [.user_id], order = [desc .created_at] }
```

| Field | Meaning |
|---|---|
| `partition` | list of expressions; rows with equal values form one window |
| `order` | list of `asc`/`desc` keys, ordering rows within the window |
| `frame` | a frame such as `wholePartition` or `runningFrame` |

All three are optional; `{}` is a valid spec.

> **`[..]` is a fixed-length key list, and also a `list a` value.** Despite the
> spelling it is not a cons cell or a linked list with a `[]`/`(:)` algebra:
> there is no `append`, and no way to build one up recursively. It *does* have
> `listMap`/`listFilter`/`listFlatMap`, which apply an ordinary compile-time
> lambda to each element. Where keys are expected — the argument of `order`, a spec's
> `partition` and `order` — a list of column expressions is inferred as a
> `sortkey` row, which is why one whose elements are *sort keys* rather than
> columns is a type error there:

```cagara-fragment
bad  = users & select {.id, ks = [asc .age]}   -- a sort key is not an expression:
                                               -- `order [asc .age]` is, `.age` is
bad3 = users & select {.id, rn = rowNumber [asc .age]}
                                               -- expected winspec a, found list (sortkey ...)
```

> Note the last one: a spec is a **record**, not a list. `rowNumber [asc .age]`
> is rejected; write `rowNumber {order = [asc .age]}`. Elements are homogeneous,
> so `[1, 2.0]` is a type error rather than a promoted list. An empty `[]` is
> accepted wherever *keys* are expected (`order = []` is a window with no sort), but
> not as a value: `select { xs = [] }` is refused, because `[]` says nothing about
> what it holds and there is no position to annotate it.

| Function | Returns |
|---|---|
| `rowNumber spec` | `int` |
| `rank spec`, `denseRank spec` | `int` |
| `lag spec expr`, `lead spec expr` | `maybe` (NULL at the edge) |
| `over spec (sum expr`), `over spec (avg expr`) | `maybe` |
| `over spec count` | `int` |

```cagara-fragment
ranked =
  orders
  & select {.id, rn = rowNumber {partition = [.user_id], order = [desc .amount]}}
```

```sql
SELECT id, ROW_NUMBER() OVER (PARTITION BY user_id ORDER BY amount DESC NULLS LAST) AS rn
FROM public.orders;
```

A running total uses a frame:

```cagara-fragment
running =
  orders
  & select {
      .id,
      total = over {partition = [.user_id], order = [asc .created_at], frame = runningFrame} (sum .amount)
    }
```

```sql
SELECT id,
       SUM(amount) OVER (PARTITION BY user_id ORDER BY created_at NULLS LAST
                         ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) AS total
FROM public.orders;
```

Frames are built from `rows` and the bounds `unboundedPreceding`,
`unboundedFollowing`, `currentRow`, `preceding n`, `following n`. Two named
frames cover the common cases: `wholePartition` and `runningFrame`.

Note that a frame is **not** a spec. `lag wholePartition .amount` is a type
error (`expected winspec ?a, found row { unit = string, … }`); wrap it:
`lag {frame = wholePartition} .amount`.

### Windows may not go where a value cannot

Because a window is computed per row, it cannot appear in a place that must be
normalized before rows exist. These are rejected, each with a targeted message:

```cagara-fragment
bad1 = orders & where ((rowNumber {order = [desc .amount]}) <= 3)
-- this argument contains a window function; windows cannot nest
-- (compute it in an earlier `select` stage)

bad2 = orders & order [asc (rowNumber {})]
-- sort and partition keys must be plain column expressions;
-- compute aggregates or windows in an earlier stage

bad3 = orders & innerJoin x (.<id == (.>id + rowNumber {}))
-- join predicates cannot contain aggregates or window functions
```

Note that the error is about *building* a window in that position, not about
reading a column that a window produced. Once `rowNumber` has been selected into
a plain column, filtering on that column is perfectly normal — which is what the
next snippet does. The distinction is the whole point: a window is not a value
until a stage has computed it.

The pattern is always the same: compute the window in its own stage, then use
the new column in the next one.

```cagara-fragment
ranked = orders & select {.id, rn = rowNumber {order = [desc .amount]}}
top3   = ranked & where (.rn <= 3)
```

Compare `bad1` above with `top3` here. They look almost identical, but `.rn` in
`top3` is an ordinary `int` column of `ranked`, computed by an earlier stage,
whereas `bad1` asks `where` to build a window itself. Only the second is legal:

```sql
SELECT id, rn
FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY amount DESC NULLS LAST) AS rn
      FROM public.orders) AS t1
WHERE (rn <= 3);
```

Windows nest just as little as aggregates — `rowNumber` inside `rowNumber` is
rejected, with the advice to compute the inner one in an earlier stage. But
unlike aggregates, a window may be *composed*: `rowNumber spec + 1` is fine.

---

## 11. Set operations and `distinct`

Set operations combine two queries that have **the same columns** — the same names
with the same types, matched by name, so the two may list them in either order. The
result keeps the columns and order of the subject, which is the query written first
(`users & union vips` answers in `users`' order). A stage takes its subject
**last**, and for a set operation the subject is the left operand:

```cagara-fragment
everyone = union vips users          -- users UNION vips
both     = intersect vips users      -- users INTERSECT vips
rest     = except vips users         -- users EXCEPT vips
allUsers = unionAll vips users       -- users UNION ALL vips
```

The result keeps the columns and order of the subject — the query the pipeline
supplies — so `users & except vips` is the same query as `except vips users`.
Only `except` and `intersect` can tell the two operands apart — `union` and
`unionAll` are commutative, so their order is not observable.

`union` removes duplicate rows, while `unionAll` preserves them.

`distinct` removes duplicate rows:

```cagara-fragment
names = users & select {.name} & distinct
```

`distinct` is a **lowering barrier**: a projection, aggregate, or window that
follows it sees the deduplicated rows rather than folding into the `DISTINCT`,
and `ORDER BY` is always emitted outside it. This matters because SQL would
otherwise change which rows are considered duplicates.

Membership tests use `inList` (also available as `in`):

```cagara-fragment
t = users & where (inList [1, 2, 3] .id)
```

```sql
SELECT id, name, age, active FROM public.users WHERE (id IN (1, 2, 3));
```

This is the one place a bracket is a genuine value list: `inList` takes a list of
literals that become the members of a SQL `IN (...)`, rather than sort keys. The
elements are still homogeneous, so `inList [1, 2.0] .id` is a type error.

---

## 12. Functions, types, and the prelude

The prelude — `prelude/core.cagara` (general function combinators) and the SQL/
query files beside it (`query.cagara`, `join.cagara`, `aggregate.cagara`,
`scalar.cagara`, `text.cagara`, `math.cagara`, `cast.cagara`, `date.cagara`) —
is imported into every module automatically. The files are
joined in a fixed order and checked as one module. It is ordinary
Cagara — you can read it, and it is the best reference for what is available.
It is built on the `sql "..."` and `primitive "..."` **body forms**, which are
the whole of what the Rust core provides:

```cagara
table : string -> string -> query ?r = primitive "__table"
upper : expr ?g ?r string -> expr ?g ?r string = sql "UPPER($1)"
```

A body form is syntax, not a name, so `primitive "__table"` needs no import —
`__table` is the argument the form reads, in the same way `UPPER($1)` is the
text `sql` reads. Nothing about it is in scope.

### Turning the prelude off

A module that wants none of it puts this on the **first line**:

```cagara
-- no prelude
table : string -> string -> query ?r = primitive "__table"
t : query { a = int } = table "s" "t"
```

The implicit import goes; the grammar does not. `&`, `where` and `+` are the
compiler's, so they still parse, while `_&_` and `where` are simply names the
module no longer has — an unknown name, like any other. Write your own, or
import a module that has. The marker must be the whole first line: a leading
space, trailing text, or a later line is an ordinary comment.

Operator *precedence* is not part of this. It is fixed in the compiler, so
turning the prelude off changes which names exist and never how an expression
groups.

### Functions and partial application

Functions are written with `=>`:

```cagara
addOne = x => x + 1
add = a => b => a + b
```

**Arguments come last-in-the-signature, subject-last in usage.** This makes
partial application a reusable transformation:

```cagara-fragment
coalesce 0          -- a function: turn a maybe int into an int
addDays 7           -- a function: shift a date a week later
contains "@"        -- a function: test a string
upper >>> trim      -- a function: uppercase then trim
```

The combinators:

| Name | Meaning | Fixity |
|---|---|---|
| `f >>> g` | `g` after `f` (composition) | right at level 23, tighter than every other operator |
| `x & f` | apply `f` to `x` | left at level 1, the pipeline |
| `f $ x` | apply `f` to `x` | right at level 0, the loosest operator |

These are Haskell's own fixities: `$` is `infixr 0` and `&` is `infixl 1` from
`Data.Function`, and `>>>` is `Control.Category`'s forward composition, which
in Haskell binds tighter than everything (as `(.)` does). Keeping composition
tight is what makes `trim >>> lower >>> replaceAll "-" ""` read left to right
and `f >>> g $ x` mean `(f >>> g) $ x`. The fixed table gives them these
levels; the prelude defines what they mean, like every other operator.

Composition with `>>>` is why subject-last matters:

```cagara-fragment
clean = users & select {.id, e = .email & trim >>> lower}
```

Because `&` is the pipeline it sits at level 1, one above `$`, so its right
operand is a whole expression — the same as in Haskell, where `&` is `infixl 1`
and `==` is `infix 4`. Compare after applying by parenthesising:

```cagara-fragment
-- `.a & toInt` is the applied value; without the parens `&` would swallow the
-- comparison into its right operand.
is_five = users & select { ok = (.a & toInt) == 5 }
```

A function name can be bound to another definition, and calling that alias is
the same as calling what it names:

```cagara-fragment
up = upper                    -- an alias for a template
myCase = caseWhen             -- `caseWhen` is itself an alias of `ifThenElse`
s = sum                       -- an alias of an overload set
q = users & select { x = up .name }
```

An alias carries overloading with it: `s = sum` still chooses per use, so
`s .amount` and `s .user_id` pick the `float` and `int` candidates respectively,
exactly as `sum` would. Chains work too (`g = up`). A definition whose whole
body is another name has no body of its own to run, so it is the *target* that
provides one — which is why `up`, `s` and `myCase` can be called at all.

### Parameters that read a row

A bare lambda parameter is **one type**, settled by its first use. When that use
puts it in an expression, the parameter becomes an expression over the row of
*that* use — and every later use has to be at the same row:

```text
-- `.k == pd` fixes pd to the row { k, status }; the second use is at the
-- row { k2 } the select produced, so the two disagree.
f = pd => a & where (.k == pd) & select { k2 = .k } & where (.k2 >= pd)
```

The failure is reported at the *column* — `no column k2; available: k, status`
— because the two rows have already been made equal. When it takes that shape the
diagnostic names the parameter too; the source change is an annotation:

```cagara
users : query { id = int, name = string } = table "public" "users"

--- A *value* parameter: each use lifts it over that use's own row.
named = (p : string) => q => q & where (.name == p)

--- A parameter that reads a row: one row per use.
--- `??g` is a phase per use, `??r` a row per use; both take no arguments and
--- are only meaningful inside a parameter annotation.
atLeast = (x : expr ?g ??r int) => q => q & where (.id >= x)

main = users & named "ada" & atLeast 21
```

`(p : string)` is the one to try first: it makes the parameter a value, and a
value is lifted into an expression at every use, so the parameter works at any
row. `(x : expr ?g ??r int)` is for a parameter that is an *expression* and must
see a different row at each use; the price is that a column expression cannot be
passed to it, because the column carries a row of its own that the marker will
not accept. The diagnostic says both, in one line.

### Overloading

A name defined more than once, each with a type signature, is an **overload
set**. The compiler picks the definition whose signature fits each use:

```cagara-fragment
_+_ : expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r int
_+_ : expr ?g ?r float -> expr ?g ?r float -> expr ?g ?r float
```

This is how `+` works on both numeric types while still refusing to mix them.

A helper whose overloads stay open keeps them as *holes* in its type, and every
use fills them in — so one helper can be used at several types in the same
query:

```cagara-fragment
twice = x => x + x
t = users & select { a = twice .age, b = twice .amount }
```

### Types

A query's type is written `query { ... }`, and `--types` prints it:

```
users  : query { id = int, name = string, age = int, active = bool }
adults : query { id = int, label = string }
```

Expression types are written `expr ?g ?r a` — an expression in phase `g`, over row `r`,
producing `a` — plus `expr agg ?r a` for an aggregate and `expr win ?r a` for a window.
You mostly will not write these yourself, but they appear in signatures and in
error messages.

A helper that reads a named column can still have a signature: name the fields
it needs and use `| r` for the rest of the row. A bare `query ?r` says nothing
about the row's fields, so it cannot be used for a column-reading helper:

```cagara
byId : expr col { id = int | ?r } int -> query { id = int | ?r } -> query { id = int | ?r } =
  i => q => where (.id == i) q
```

### The prelude at a glance

This is orientation, not the catalog. `cagara doc --prelude` prints every name with
its signature and doc comment, generated from the prelude itself — that is the list to
trust, and the one that cannot drift. What follows is the shape of it, so you know
what to look up.

| group | the names worth knowing |
|---|---|
| logic | `==` `!=` `<` `<=` `>` `>=` `&&` `\|\|` `not` |
| arithmetic | `+` `-` `*` `/` `%` `negate`, `<>`/`concat`; `safeDiv` `safeMod` for a quotient that can be undefined, `between` `ratio` `percentOf` |
| strings | `upper` `lower` `trim` `ltrim` `rtrim` `length` `substring` `left` `right` `lpad` `rpad` `replaceAll` `strpos` `contains` `startsWith` `endsWith` `like` `ilike` |
| dates | `currentDate` `now` `yesterday` `toDate` `toTimestamp` `parseDate` `formatDate`; `add*` and `trunc*` by unit; the field readers `yearOfDate` `monthOfYear` `dayOfMonth` `dayOfWeek` `dayOfYear` `weekOfYear` `hour` `minute`; the name forms `monthName` `dayName`; elapsed counts `daysBetween` `monthsBetween` `secondsBetween` and friends |
| math | `abs` `round` `roundTo` `floor` `ceil` `sqrt` `cbrt` `exp` `ln` `log2` `log10` `logBase` `power` `sign` `greatest` `least` |
| aggregates | `count` `countOf` `countDistinct` `sum` `avg` `min` `max` `arrayAgg` `arrayAggBy`, modified by `filtered` `distinctAgg` `over` |
| nulls | `nothing` (literal) `just` `coalesce` `??` `nullIf` `isNull` `isNotNull` `isTrue` `eqMaybe` |
| casts | `toInt` `toFloat` `toBool` `toString` `toDecimal` and the `try*` forms that answer `maybe` |
| windows | `rowNumber` `rank` `denseRank` `lag` `lead` `firstValue` `lastValue` `ntile` `percentRank` `cumeDist`, and any aggregate under `over` |
| conditionals | `ifThenElse` (alias `caseWhen`), and `case { … }` |

Two things the table cannot show. Every aggregate also accepts a `maybe` column —
`countOfMaybe` and `countDistinctMaybe` are aliases kept for older queries. And
`arrayAgg` has no order of its own, so its list is whatever the engine produced; use
`arrayAggBy [asc .ts] .id` when the order matters.

Positions are 1-based, as in SQL. `addWeeks` and `addQuarters` are defined in Cagara
as 7 days and 3 months, so the date units the prelude spells are `DAY`, `MONTH` and
`YEAR` (plus `HOUR`/`MINUTE`/`SECOND`, and `WEEK`/`QUARTER` for the `trunc*` helpers).
String literals widen to `date` and `timestamp`, so comparisons read naturally:

```cagara-fragment
recent = orders & where (.created_at >= "2024-01-01")
```

Section 13 is a working reference for the string and date halves: argument order, the
types each function accepts, and the traps the signatures alone do not tell you about.

---

## 13. String and date functions in practice

The lists in [section 12](#12-functions-types-and-the-prelude) say what exists.
This section says how to *use* it. All of these examples share one table:

```cagara
orders : query { id = int, email = string, name = string, amount = float, status = string, created_at = timestamp, due = date } =
  table "public" "orders"
```

### Strings

Every string function takes the string it operates on **last**, which is what
makes partial application work. The argument order is therefore:

| Call | Meaning | Emitted |
|---|---|---|
| `upper s`, `lower s` | case conversion | `UPPER(s)` |
| `trim s`, `ltrim s`, `rtrim s` | strip whitespace | `TRIM(s)` |
| `length s` | number of characters, as `int` | `LENGTH(s)` |
| `substring start len s` | `len` characters from `start` | `SUBSTRING(s, start, len)` |
| `left n s`, `right n s` | first / last `n` characters | `LEFT(s, n)` |
| `lpad n fill s`, `rpad n fill s` | pad to width `n` with copies of `fill` | `LPAD(s, n, fill)` |
| `replaceAll from to s` | every occurrence of `from` | `REPLACE(s, from, to)` |
| `strpos sub s` | 1-based position of `sub`, `0` if absent | `POSITION(sub IN s)` |
| `contains sub s` | is `sub` in `s`? | `POSITION(sub IN s) > 0` |
| `startsWith prefix s`, `endsWith suffix s` | prefix / suffix test | `LEFT` / `RIGHT` comparison |
| `like pattern s`, `ilike pattern s` | `LIKE` / case-insensitive `LIKE` | `s LIKE pattern` |
| `concat a b` / `a <> b` | concatenation | `a \|\| b` |

The order is the reverse of the SQL spelling, deliberately: `substring 1 3 .s`
reads "three characters from position 1 of `.s`", and because the subject is
last, `substring 1 3` is itself a reusable function.

```cagara-fragment
clean = orders & select {
  .id,
  slug = replaceAll " " "-" (trim .name),
  initial = left 1 .name,
  tail = right 3 .name,
  n = length .name,
  local = left (strpos "@" .email - 1) .email,
  domain = lower (substring (strpos "@" .email + 1) 99 .email)
}
```

```sql
SELECT id, REPLACE(TRIM(name), ' ', '-') AS slug, LEFT(name, 1) AS initial,
       RIGHT(name, 3) AS tail, LENGTH(name) AS n,
       LEFT(email, (POSITION('@' IN email) - 1)) AS local,
       LOWER(SUBSTRING(email, (POSITION('@' IN email) + 1), 99)) AS domain
FROM public.orders;
```

Splitting an email on `@` is the canonical example because it shows the pattern
you will reuse constantly: `strpos` gives a 1-based position, arithmetic on it is
ordinary `int` arithmetic, and `substring` is a normal function that takes the
result. There is no dedicated `split`; a long `len` is the usual way to say "to
the end of the string".

#### `contains` is not `like`

These two are easy to reach for interchangeably, and they are not the same:

```cagara-fragment
a = orders & select { .id, has_at = contains "@" .email, plain = like "a%b" .name }
```

```sql
SELECT id, POSITION('@' IN email) > 0 AS has_at, name LIKE 'a%b' AS plain FROM public.orders;
```

`like` takes a **pattern**, where `%` matches any run of characters and `_`
matches exactly one. `contains`, `startsWith`, and `endsWith` are plain substring
tests built on `strpos`, so `%` and `_` are literal characters there — which is
what you want when testing for text a user typed:

```cagara-fragment
-- Finds a literal percent sign; like "%100%%" would need escaping.
a = orders & where (contains "100%" .status)
```

Note the argument order on `like` too: **the pattern comes first** —
`like "paid%" .status` — because `.status` is the subject. And `strpos` returns
`0` for "not found", never `NULL` and never a negative number, so on a miss
`strpos "@" .email - 1` is `-1` rather than a null; guard with `contains` first
when a miss is possible.

#### Positions and counts are 1-based

`substring`, `left`, `right`, and `strpos` all count from 1, as in SQL. A `start`
of `0` or a negative `len` is passed through to the engine rather than clamped,
so the prelude does not hide the dialect's behaviour there — keep positions and
lengths positive. `length` counts characters, and trailing spaces count, since it
is a character count rather than a trimmed one.

### Dates and timestamps

Two types are involved, and the prelude is strict about which function accepts
which. A `date` is a calendar day; a `timestamp` is a point in time. String
literals widen to *either*, depending on what the surrounding context expects.

| Function | `date` | `timestamp` | Result |
|---|---|---|---|
| `currentDate`, `yesterday` (no argument) | — | — | `date` |
| `now` / `currentTimestamp` (no argument) | — | — | `timestamp` |
| `yearOfDate`, `quarter`, `monthOfYear`, `dayOfMonth`, `dayOfWeek`, `dayOfYear`, `weekOfYear` | ✓ | ✓ | `int` |
| `hour`, `minute` | ✗ | ✓ | `int` |
| `truncYear`, `truncQuarter`, `truncMonth`, `truncWeek` | ✓ | ✓ | same type in |
| `truncDay`, `truncHour`, `truncMinute` | ✗ | ✓ | `timestamp` |
| `addDays`, `addWeeks`, `addMonths`, `addQuarters`, `addYears` | ✓ | ✓ | same type in |
| `addHours`, `addMinutes`, `addSeconds` | ✗ | ✓ | `timestamp` |
| `daysBetween start end` | ✓ | — | `int` |
| `toDate` / `toTimestamp` | converts | converts | see below |
| `parseDate fmt s` | — | — | `date` (see below) |
| `parseTimestamp fmt s` | — | — | `timestamp` (see below) |
| `formatDate fmt d` | ✓ | — | `string` |
| `formatTimestamp fmt t` | — | ✓ | `string` |
| `toString` | ✓ | ✓ | `string` |

The asymmetry is the point: a calendar day has no hour, and adding two hours to a
`date` has no answer that is still a `date`. Asking anyway is a type error that
names the fix:

```cagara-fragment
bad = orders & select {.id, h = hour .due}
```

```
error: field `due`: type mismatch: expected timestamp, found date
```

Convert first with `toTimestamp` when you genuinely want the time:

```cagara-fragment
t = orders & select {.id, h = hour (toTimestamp .due)}
```

#### Widening: what a string literal can and cannot become

A string literal widens to `date` or `timestamp` where one is expected, which is
why comparisons read naturally:

```cagara-fragment
recent = orders & where (.created_at >= "2024-01-01" && .created_at < "2025-01-01")
```

But widening is driven by the **expected type**, and a bare literal passed to an
overloaded function gives the checker nothing to go on. That split explains two
results that look inconsistent until you see the rule:

```cagara-fragment
ok   = orders & select { x = daysBetween "2024-01-01" "2024-02-01" }  -- both widen to date
ok2  = orders & select { x = .due > "2024-01-01" }                    -- widens for the comparison
bad  = orders & select { x = addDays 7 "2024-01-01" }                 -- error: string, not date
bad2 = orders & select { x = yearOfDate "2024-01-01" }                -- error: string, not date
```

`daysBetween` has a single overload whose parameter is `date`, so the literal
widens. `addDays` and `yearOfDate` are each overloaded across `date` and `timestamp`,
so a bare literal is ambiguous and stays a `string`. The fix is to say which one
you mean, with `toDate` / `toTimestamp`:

```cagara-fragment
ok = orders & select { x = addDays 7 (toDate "2024-01-01") }
```

```sql
SELECT CAST((DATE '2024-01-01' + 7 * INTERVAL '1' DAY) AS DATE) AS x FROM public.orders;
```

#### `toDate` / `toTimestamp` / `toString` / `toBool`

Conversions are explicit, in both directions:

| Call | From | To |
|---|---|---|
| `toDate x` | `timestamp` or `string` | `date` |
| `toTimestamp x` | `date` or `string` | `timestamp` |
| `toString x` | `int`, `float`, `date`, or `timestamp` | `string` |
| `toBool x` | `int` or `float` | `bool` |

```cagara-fragment
t = orders & select {
  .id,
  day = toDate .created_at,
  midnight = toTimestamp .due,
  stamped = toTimestamp "2024-01-01 08:30:00",
  label = toString .due,
  ts_label = toString .created_at
}
```

```sql
SELECT id, CAST(created_at AS DATE) AS day, CAST(due AS TIMESTAMP) AS midnight,
       TIMESTAMP '2024-01-01 08:30:00' AS stamped,
       CAST(due AS TEXT) AS label, CAST(created_at AS TEXT) AS ts_label
FROM public.orders;
```

#### `parseDate` / `formatDate`: one format, every dialect

`toDate` and `toString` fix the spelling (ISO). When the input or the output has
another shape — an `YYYYMMDD` column, a `%Y-%m` bucket — give the format, and
write it once: the language reads strftime's `%Y %m %d %H %M %S` (plus `%%`), and
`formatDate` also takes the names — `%b`/`%B` for a month, `%a`/`%A` for a weekday,
`%j` for the day of the year. The backend translates all of them to whatever the
target wants; a C-style `%M` means *minutes*, so passing the string through
untranslated would turn a month name into a number. A *parse* format refuses the
formatting-only specifiers: a name has no fixed width, and a day of the year carries
no year, so accepting either would make whether a program compiles depend on
`--dialect`.

```cagara-fragment
t = orders & select {
  .id,
  parsed = parseDate "%Y%m%d" .packed,          -- "20240131" -> date
  label = formatDate "%Y-%m" .due               -- date -> "2024-01"
}
```

| target | `parseDate "%Y%m%d"` | `formatDate "%Y-%m"` |
|---|---|---|
| PostgreSQL, ANSI, Snowflake | `TO_DATE(s, 'YYYYMMDD')` | `TO_CHAR(d, 'YYYY-MM')` |
| DuckDB | `CAST(STRPTIME(s, '%Y%m%d') AS DATE)` | `STRFTIME(d, '%Y-%m')` |
| Trino, MySQL | `CAST(DATE_PARSE(s, '%Y%m%d') AS DATE)` | `DATE_FORMAT(d, '%Y-%m')` |
| Spark | `TO_DATE(s, 'yyyyMMdd')` | `DATE_FORMAT(d, 'yyyy-MM')` |
| BigQuery | `PARSE_DATE('%Y%m%d', s)` | `FORMAT_DATE('%Y-%m', d)` |
| SQLite, T-SQL | *compile error* (no format parser) | `STRFTIME` / `FORMAT` |

Two rules keep that honest. The format must be a **literal** — it is compiled in,
and a column's value could not be. And only the specifiers above are translated:
`%M` is the minute here, so it becomes `%i` on Trino and MySQL, where `%M` would
mean the month's *name* — a format the language does not define is a compile
error rather than a different meaning on another target.

`parseDate` raises on a value that is not a date, exactly as the target's own
parser does. For input that may not be a date, use `tryDate`, which yields
`nothing` instead. It is `TRY_CAST` on the targets that have it — DuckDB, Trino,
Snowflake, Spark and BigQuery — and emulated on the two that do not:
**PostgreSQL** with `pg_input_is_valid` (16+), **SQLite** by validating the text
before casting it, since SQLite's `CAST` answers `0` for `'abc'` rather than
failing. Both emulations are in the prelude, so `tryDate` works everywhere; it is
the *template* form `sql "TRY_CAST(...)"` that is refused on those two, with a
message pointing here.

#### `lift`: one way to feed a `maybe` to a function

Every function above is written for a present value, and none has a nullable
overload. `lift` is the one combinator that bridges the gap. The function comes first, as in `map`, so it can be reused on its own:

```cagara-fragment
t = orders & select {
  .id,
  packed = lift (parseDate "%Y%m%d") .packed_date,   -- maybe string -> maybe date
  size = lift listLength .maybe_items                -- maybe (list int) -> maybe int
}
```

`nothing` stays `nothing` and `just v` becomes `just (f v)`; the SQL is
`CASE WHEN x IS NULL THEN NULL ELSE f(x) END`, so `f` never sees the NULL. `x`
appears twice, so bind an expensive expression with `let` first.

Note that `toString` on a `date` and on a `timestamp` both render the value's
text form directly; wrapping one in the other first is only about *which* form
you want, not about what the cast accepts. If you want the date part of a
timestamp as text, `toString (toDate .created_at)` still says that explicitly.

#### Adding, truncating, and bucketing

`add*` functions shift a value by a signed count — negative goes back — and
`trunc*` functions return the start of the containing period:

```cagara-fragment
t = orders & select {
  .id,
  next_month = addMonths 1 .created_at,
  back_30 = addDays (-30) .created_at,
  month_start = truncMonth .created_at,
  week_start = truncWeek .created_at,
  q = quarter .created_at,
  dow = dayOfWeek .created_at,
  overdue = .due < currentDate,
  age_days = daysBetween .due currentDate
}
```

```sql
SELECT id, CAST((created_at + 1 * INTERVAL '1' MONTH) AS TIMESTAMP) AS next_month,
       CAST((created_at + (-30) * INTERVAL '1' DAY) AS TIMESTAMP) AS back_30,
       CAST(DATE_TRUNC('MONTH', created_at) AS TIMESTAMP) AS month_start,
       CAST(DATE_TRUNC('WEEK', created_at) AS TIMESTAMP) AS week_start,
       CAST(EXTRACT(QUARTER FROM created_at) AS INT) AS q,
       CAST(EXTRACT(DOW FROM created_at) AS INT) AS dow,
       due < CURRENT_DATE AS overdue, (CURRENT_DATE - due) AS age_days
FROM public.orders;
```

Three details worth remembering:

- **`dayOfWeek` is 0 for Sunday**, matching Postgres' `DOW` rather than ISO.
  **`truncWeek` starts the week on Monday**, matching ISO. Those two conventions
  differ from each other, so check which one a given report needs.
- **`daysBetween start end`** is positive when `end` is later, and its argument
  order follows subject-last like everything else, so `daysBetween .created_at`
  is a function of the end date. It takes `date`, not `timestamp`; use `toDate`
  on a timestamp first.
- **`addWeeks` and `addQuarters` are defined in Cagara** as 7 days and 3 months,
  not as dialect primitives — visible in the generated SQL as the
  `INTERVAL '1' DAY` / `MONTH` spellings. `addHours`, `addMinutes`, and
  `addSeconds` exist only for `timestamp`.

Truncation is what makes date bucketing work, because the result is still a date
you can group and sort by:

```cagara-fragment
monthly = orders & agg {
  month_start = group (truncMonth .created_at),
  orders = count,
  revenue = sum .amount
}
```

```sql
SELECT CAST(DATE_TRUNC('MONTH', created_at) AS TIMESTAMP) AS month_start,
       COUNT(*) AS orders, SUM(amount) AS revenue
FROM public.orders GROUP BY CAST(DATE_TRUNC('MONTH', created_at) AS TIMESTAMP);
```

Use `group` on the truncated expression rather than grouping the raw timestamp:
`group .created_at` would give one row per instant, not one per month.

### Partial application and composition

Because the subject is last, these functions are all reusable transformations,
which is the idiomatic way to name a cleaning step once:

```cagara-fragment
normalize = trim >>> lower              -- a function of a string
clean = orders & select {.id, email = .email & normalize}
half = substring 1 2                    -- a function of a string
week_ago = addDays (-7)                 -- a function of a date
```

Only `clean` is a query, so it is the only one that emits SQL:

```sql
SELECT id, LOWER(TRIM(email)) AS email FROM public.orders;
```

### Naming a reusable stage

Because a stage is just a function from a query to a query, a definition that
is *any* such function can be used as a stage. The body may apply a single
stage, or thread the query through several:

```cagara-fragment
no_id  = omit "id"                        -- point-free: the body is the stage
big    = q => where (.age > 18) q         -- a lambda naming its parameter
adults = q => where (.name != "") (where (.age > 18) q)   -- stages in sequence

a = users & no_id
b = users & big
```

A stage's own parameters come **before** the query, following subject-last, so
a helper may be partly configured at the use:

```cagara-fragment
byAge = n => q => where (.age > n) q
grown = users & byAge 21
```

An inline lambda works the same way, wherever a stage is expected:

```cagara-fragment
users & (q => where (.age > 18) q)
```

A parameter can carry its own annotation, in parentheses, and it is checked
rather than merely noted: the body is typed with the parameter at that type,
and every call site has to supply it.

```cagara-fragment
onlyAdults = (q : query {id = int, name = string, age = int}) =>
  q & where (.age > 18)

a = users & onlyAdults
```

The brackets are required — `q : query {...} =>` does not parse. A type
variable in the annotation is filled in by the argument, so
`(least : expr ?g ?r int) => q => where (.age > least) q` is accepted wherever the
row it is given has a readable `age`: it is the same `r` as the query's, not a
promise the helper works at every row.

Because a stage is any function from a query to a query, stages also **compose**
with `>>>` (and its mirror `<<<`) like any other function:

```cagara-fragment
public_ids = select {.id} >>> where (.id > 1)
t = users & public_ids
u = users & (select {.id} >>> where (.id > 1) >>> select {.id})   -- chains
```

`>>>` binds tighter than everything, so a composed stage is one operand of `&`.
`f >>> g` applies `f` first, then `g`; `f <<< g` applies `g` first. A
composition may be given a name and used as a stage, composed again, or passed
to a helper — it is an ordinary value, so nothing special applies to it.

### Why these are not plain SQL

Every date operation above, and every string operation whose spelling or *meaning*
differs across engines, calls a `CAGARA_*` intrinsic rather than spelling ANSI SQL
directly, so that
[`crates/cagara-sql/src/intrinsics.rs`](../crates/cagara-sql/src/intrinsics.rs) can
emit the right thing per dialect. That set is larger than it looks, because a name
is not safe to pass through just because every engine has it: `like` is
case-insensitive on SQLite and case-sensitive everywhere else, so it is an intrinsic
too. The names that *are* plain templates are the ones no engine disagrees about —
`upper`, `lower`, `trim`, `ltrim`, `rtrim`, `substring` and `replaceAll`.

The same expression therefore lowers differently depending on `--dialect`:

```cagara-fragment
t = orders & select {.id, y = yearOfDate .created_at, d = dayOfWeek .created_at}
```

```sql
-- ansi / postgres
CAST(EXTRACT(YEAR FROM created_at) AS INT), CAST(EXTRACT(DOW FROM created_at) AS INT)

-- mysql: DAYOFWEEK is 1-based from Sunday, so 1 is subtracted to keep 0 = Sunday
EXTRACT(YEAR FROM created_at), (DAYOFWEEK(created_at) - 1)
```

Note that MySQL adjustment specifically: it exists so that `dayOfWeek` means the
same thing on every engine. This is the reason to check the
[dialect reference](SQL-DIALECTS.md) before trusting a lightly tested engine —
the *semantics* are supposed to be constant across dialects, and where a dialect
needed adjusting, that document says so. `ilike` is another example: SQLite has no
`ILIKE`, so it lowers to `LOWER(s) LIKE LOWER(pattern)` — and `like` itself becomes a
`GLOB`, because SQLite's `LIKE` folds case.

No *function* is refused: each one has a spelling for every target, even where the
engine has neither the builtin nor an obvious equivalent. `lpad`/`rpad` on SQLite build
their padding from `ZEROBLOB`, `reverse` there is a recursive CTE, `random` is the
engine's integer masked and scaled, and `monthName`/`dayName` are a `CASE` over the
month number. What *is* refused is a `list` on a target with no array type — a type-level
gap, not a spelling one: JSON text wearing an array's name would change the type without
saying so.

---

## 14. Writing your own SQL with `sql` templates

When the prelude does not have what you need, a `sql` template drops down to
SQL text with `$1`, `$2`, ... placeholders:

```cagara
myUpper : expr ?g ?r string -> expr ?g ?r string = sql "UPPER($1)"
```

**The type signature is required.** It gives the template its arity (from the
arrows) and its phase (from the result head, `expr` / `agg` / `win`):

```
error: `bad` needs a type signature: a `sql` template takes its arity and phase
       from it, e.g. `bad : expr ?g ?r string -> expr ?g ?r string = sql "UPPER($1)"`
```

Placeholders are validated at the definition: they must be exactly `$1` through
`$n`, each standing alone. `$0`, a gap such as `$1` and `$3`, a bare `$`, and a
`$n` glued to a name are all reported there rather than reaching the backend.

A template can also name one of its signature's variables as a **type hole**:
`$name`, where the signature writes `?name`. The hole is replaced with the SQL
spelling of the type that variable got **at that use** (`BIGINT`,
`DOUBLE PRECISION`, `VARCHAR`, `BOOLEAN`, `DATE`, `TIMESTAMP`, `DECIMAL(p, s)`,
or a digit for a `decimal` parameter), so one definition can mean different SQL
at different types:

```cagara-fragment
castAs : expr col ?r ?a -> expr col ?r ?b = sql "CAST($1 AS $b)"

users = ...   -- a query
report = users & select { as_int = castAs .id, as_date = castAs .id }
```

`$name` is a *read* of the checker's own instantiation, not a second inference:
the type was chosen when the definition was used, and the hole is written out at
that point. A row, phase, or mapper variable has no spelling, and neither does
`maybe` or `list`; naming one is reported at the template.

Templates are parsed and rewritten for the target dialect, so dialect-specific
spellings do not survive intact. For that reason the prelude's date and string
operations call `CAGARA_*` intrinsics that the backend spells per dialect; an
unrecognized intrinsic is a compile error rather than SQL passed through. See
[SQL dialect support](SQL-DIALECTS.md) for the full explanation.

---

## 15. Modules

Imports are relative to the importing file. The prelude is always available.

```cagara-fragment
import "schema.cagara" as schema

public_users = schema.users & select {.id, .name}
```

`as` is optional and decides how the module's definitions are reached. With an
alias they stay behind it, and the bare name is not in scope:

```cagara-fragment
import "sch.cagara" as s
x = users & select {.id}     -- error: unknown name `users`
y = s.users & select {.id}   -- the aliased spelling
```

Without one, the module's definitions join the importing module's scope
directly, so `import "sch.cagara"` also lets you write `users`. That is
convenient and easy to misread: a later import with a colliding name shadows an
earlier one, and the module's own definitions shadow both. Prefer the alias when
a module contributes more than one name.

Relative paths resolve against the importing file, so a module can be imported
from anywhere. Cycles and duplicate definitions are reported.

Modules are also how you share table declarations:

```cagara-fragment
-- schema.cagara
users : query { id = int, name = string, age = int, active = bool, password_hash = string } =
  table "public" "users"

-- public.cagara
import "schema.cagara" as s
public_users = s.users & select { .id, display_name = .name }
```

---

## 16. What the compiler emits

You do not write subqueries, but the compiler does, and knowing when helps you
read the output.

**Stages fuse** into one `SELECT` when that is safe. Filters, projections, and
sorts on the same source become clauses of one query:

```cagara-fragment
t = orders & where (.status == "paid") & select {.id, .amount} & order [asc .id]
```

```sql
SELECT id, amount FROM public.orders WHERE (status = 'paid') ORDER BY id NULLS LAST;
```

**A filter over an aggregate wraps a derived table.** The predicate is written
against the aggregate outputs, so the grouped `SELECT` is lowered into a
subquery and the filter sits outside it:

```cagara-fragment
t = orders & agg { user_id = group .user_id, total = coalesce 0.0 (sum .amount) } & where (.total > 100.0)
```

```sql
SELECT user_id, COALESCE(SUM(amount), 0.0) AS total
FROM public.orders GROUP BY user_id HAVING COALESCE(SUM(amount), 0.0) > 100.0;
```

The filter is `HAVING`: it reads the group's own values.

**A derived table appears** after a window, after `limit`/`offset`, after a
`distinct`, and after an aggregate when a later stage still has to read the
grouped rows and something that runs after grouping sits in between — a second
`agg`, a `limit`, a `distinct`:

```cagara-fragment
u = orders & select {.id, rn = rowNumber { order = [asc .id] }} & where (.rn <= 3)
v = orders & agg { u = group .user_id, n = count } & limit 5 & where (.n > 5)
```

```sql
SELECT id, rn FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY id NULLS LAST) AS rn FROM public.orders) AS t1 WHERE (rn <= 3);
SELECT u, n FROM (SELECT user_id AS u, COUNT(*) AS n FROM public.orders GROUP BY user_id LIMIT 5) AS t1 WHERE (n > 5);
```

**Order is preserved across derived tables.** SQL does not guarantee a derived
table's order, so when a stage is wrapped the `ORDER BY` moves to the outer
query (the inner one keeps it only if a `LIMIT` needs it). A sort key that is
not an output column is carried out as a hidden column.

**Join inputs are inlined** when they only project or filter a table, and only
for `innerJoin`: a filter under an inner join is hoisted into the query's `WHERE`
(`... INNER JOIN public.orders AS t2 ON t1.id = t2.user_id WHERE (t2.status =
'paid')`). An outer join's inputs are never inlined — the nullable side keeps a
derived table (`LEFT JOIN (SELECT … WHERE …) AS t2 ON …`), because moving that
filter into `ON` or into the outer `WHERE` would change which rows are
null-extended.

**Repeated relational subtrees become CTEs** automatically.

`--optimize` additionally runs sqlglot's optimizer (constant folding, boolean
simplification, pushdown). It is opt-in, and it preserves filters outside window
and `LIMIT` boundaries.

---

## 17. Command line

```
cagara <file.cagara> [--dialect NAME] [--only DEF] [--arg VALUE]…
                     [--param NAME=VALUE]… [--bind] [--pretty] [--optimize]
                     [--types] [--list] [--no-config]
cagara fmt [--check] <files...>
cagara doc <path...|-> [--json]
cagara doc --prelude
cagara doc <path...> --check
cagara check [--json] [path]...   # default: the working directory
cagara build [--json] [--out DIR] [--param NAME=VALUE]… [--bind] <path>...
cagara lsp
cagara --version
```

| Flag | Effect |
|---|---|
| `--dialect NAME` | target a SQL dialect (`postgres`, `mysql`, `sqlite`, `duckdb`, `tsql`, `bigquery`, `snowflake`, `trino`, `spark`, ...) |
| `--only DEF` | compile the named definition instead of `main`; `alias.DEF` reads one through an import alias |
| `--arg VALUE` | supply a definition's argument, repeatable and applied in order |
| `--param NAME=VALUE` | supply the value for a `(param "NAME" : t)` use, as a literal |
| `--bind` | emit the target's placeholders instead of the values, and report the parameter list |
| `--no-config` | ignore `cagara.toml` for this run |
| `--types` | print inferred types instead of SQL |
| `--pretty` | pretty-print the generated SQL |
| `--optimize` | run the SQL optimizer |
| `--list` | print every root query instead of only the entry point |

The full description of each flag — the literal forms `--arg` and `--param`
accept, what `--only alias.DEF` reaches, and the exit codes of `check` — is in
[the reference](../CAGARA.md#86-tooling).

A file is compiled for its **entry point**, the definition named `main`:
that is the one statement printed, so helpers do not bury the answer, and a
module of table declarations does not dump its whole schema. `main` must be a
query; a scalar definition named `main` is an error rather than a silent
no-output success. `--only DEF` reads a different definition, which must be a
query: only queries compile. `--types` is the report for a definition's type.

### Parameters

`(param "name" : t)` is a value supplied when the file is compiled or run:

```cagara
orders : query { id = int, amount = float, created_at = date } = table "public" "orders"

main =
  orders
  & where (.created_at >= (param "since" : date))
  & where (.amount > (param "floor" : float))
```

A literal-mode compile substitutes the values the flags give, so the SQL is
finished and needs no host support:

```sh
cagara q.cagara --param since=2024-01-01 --param floor=10.5
```

`--bind` leaves them to the host, emitting the target's placeholders and
reporting the list above the statement:

```sh
cagara q.cagara --bind --dialect postgres
-- params: $1 since : date, $2 floor : float
```

A parameter's type is the ascription at the use, so `--param` carries only a
value and a value that does not fit is a compile error. One name takes one type.
A literal can spell `int`, `float`, `bool`, `string`, `date` and `timestamp`;
`list`, `json`, `maybe` and `decimal` need `--bind`. A target whose only
placeholder spelling is positional `?` refuses `--bind`, and a parameter cannot
be the `limit`/`offset` count under `--bind` because SQL needs a literal
there.

A file with no `main` is a library: it prints nothing and exits 0, because
compiling it succeeded. It is still checked as a whole — a broken helper in a
library is still a broken file, and is reported with a non-zero exit even
though nothing was printed.

Diagnostics are printed as `file:line:col` with the offending source line
underlined, and the process exits non-zero when there are errors.

Dialect support varies in *depth*, and the distinction matters. Some dialects
have Cagara's date, string, and integer-arithmetic operations rewritten and are
executed against real engines in CI (SQLite, DuckDB, PostgreSQL through PGlite); others can be targeted but
their intrinsic spellings use the ANSI/Postgres fallback. Comparing `int`
division is instructive:

```sql
-- ansi / postgres / sqlite
(amount / 2)
-- mysql: exact integer division, and NULLs-last emulated with a CASE key
CAST(((amount - (amount % 2)) / 2) AS SIGNED)
-- duckdb
DIVIDE(amount, 2)
-- bigquery
DIV(amount, 2)
```

Check the [dialect reference](SQL-DIALECTS.md) before trusting an untested
engine, especially around dates, string functions, integer division, and null
ordering.

`cagara fmt` formats source in place (`-` reads stdin and writes stdout).
`--check` reports whether files are already formatted without rewriting them,
and an unparseable file is left alone.

`cagara doc` prints the documentation a file carries. Given a file whose
definitions are documented like this:

    --! The reporting file.
    --- Adults only, with `name` relabelled for display.
    adults = users & where (.age >= 18) & select { id = .id, label = upper .name }

`cagara doc q.cagara` prints:

    -- q.cagara

    The reporting file.

    --- `adults`

    ```text
    adults : query { id = int, label = string }
    ```

    Adults only, with `name` relabelled for display.

The signature is the inferred one, so documenting a definition cannot disagree
with the checker, and an undocumented one still shows its type. A file's
definitions are grouped by name, so an overload set is one section with one
explanation and every signature.

A table's columns are fields of one definition, so each is documented one level
down — a `---` block above the field inside the signature that names it:

    users : query {
        --- The primary key.
        id = int,
        --- Display name; two people may share one.
        name = string
      } = table "public" "users"

`cagara doc` then prints those notes under the table, as a `Fields:` list. The
field has to be on a line of its own to carry a block, so a record type written
on one line documents no fields; `cagara doc --check` points at the ones a
partly documented record leaves out.

Hovering a column (`age` in `.age >= 18`, `.<id` in a join predicate) shows that
text as well: the language server follows the row back to the signature that
named it, through the stages that keep their columns and through aliases that
declare no row of their own (`t = aam.users`). A column that a `select`
computed, that `prefix` renamed, or that a join merged has no declaration to
point at, and the hover shows only the type.

`cagara doc --check` lists the top-level definitions that have no `---` block and
exits **0** — a missing doc comment is not a compile error, and this is the
report that says what is left to write rather than a gate that stops a build.
`--json` prints the same content for a tool, `--prelude` documents the built-in
prelude, and `-` reads stdin.

The language server, `cagara lsp`, provides diagnostics, hover with inferred
types, go-to-definition, find-references, document symbols, and completion
(including column completion after `.`, `.<`, and `.>`). Hovering a column shows
the expression type it has there — `expr ?g ?r string`, or `expr ?g (join r s) int` for
a side-qualified one — because that is the shape a parameter of type `expr ?g ?r a`
accepts; `r` stands for the input row of the enclosing stage. Editor
integrations are in [`editors/vscode`](../editors/vscode) and
[`editors/nvim`](../editors/nvim).

---

## 18. Errors you will meet

Cagara's diagnostics are a feature: they name the column, the fix, or both. The
common ones, with the fix:

| Message | Meaning and fix |
|---|---|
| `no column \`x\`; available: ...` | typo or wrong stage; the list is the actual row |
| `uses a column that is not grouped` | add `group` or aggregate it |
| `aggregates cannot nest` | use an earlier `agg` stage |
| `is an aggregate; aggregates belong in \`agg\`, not \`select\`` | move it into `agg` |
| `this argument contains a window function; windows cannot nest` | `select` the window, then filter the new column |
| `type mismatch: expected int, found float` | convert explicitly with `toFloat` / `toInt` |
| `only one side is nullable` | wrap with `coalesce`, or use `just` |
| `expected a non-null value, found a \`maybe\`` | handle it; for an aggregate input the nullable overload of `sum`/`avg`/`min`/`max` already takes it |
| `a line starting with an identifier in column 0` | indent the continuation, or terminate the previous item with `;` |
| `a lambda parameter's type annotation is written \`(x : ty) => body\`` | put the parameter and its type in parentheses |
| `\`main\` must be a query` | make `main` a query, or omit it for a library |
| `helper does not match its signature` | use a field-tail row: `query { id = int \| r }` |
| `join predicates must say which input a column comes from` | use `.<x` / `.>x` |
| `` `.<x` and `.>x` ... only be used in a join predicate `` | refer to `.x` on the joined row instead |
| `sort and partition keys must be plain column expressions` | compute it in an earlier stage |
| `integer literal is too large` | the limit is `9223372036854775807` |
| `needs a type signature` | a `sql` template needs an annotation |

Two habits prevent most of the rest: give every table an accurate annotation,
and when something will not type-check, ask *which phase* the value belongs to
(row, aggregate, or window) — almost every phase error is answered by moving
the computation one stage earlier.

---

## 19. Style guide

- Put one stage per line in a pipeline, and let the first stage have its own
  line: the name stays alone on the `=` line, so the stages share one column.
  `cagara fmt` will do this for you.
- Prefer `select` when you are deciding what to publish and `update` when you
  are recomputing or renaming in place.
- Keep table declarations in their own module (`schema.cagara`) and import them.
  An annotation written once cannot drift out of sync with itself.
- Name intermediate stages. A window that is filtered later deserves its own
  definition (`ranked`, then `top3`), for the same reason the compiler requires
  it.
- Name each stage. A long pipeline is easier to read when every line says what
  the operation is (`where`, `select`, `agg`) rather than hiding it in
  punctuation; there is one spelling per stage, so the name is always available.
- Annotate helper functions' types when they are not obvious; signatures are
  what make overloading work predictably.

---

## 20. Where to go next

- [`examples/report.cagara`](../examples/report.cagara) — filtering, aggregation,
  windows, joins, and nulls in one file; compiled and executed
  against SQLite, DuckDB and PostgreSQL by the test suite.
- [`examples/public.cagara`](../examples/public.cagara) and
  [`schema.cagara`](../examples/schema.cagara) — modules.
- [`examples/errors.cagara`](../examples/errors.cagara) — a file of
  deliberate mistakes; run it to see the diagnostics.
- [Nullability reference](NULLABILITY.md) — outer joins and nullable aggregates
  in depth.
- [SQL dialect support](SQL-DIALECTS.md) — what each target guarantees, and why
  the date and string intrinsics are spelled in Rust.
- [`prelude/`](../prelude) — the whole standard library, in Cagara, with
  comments, written by topic: [`core.cagara`](../prelude/core.cagara) for the
  combinators, then [`query.cagara`](../prelude/query.cagara),
  [`join.cagara`](../prelude/join.cagara),
  [`aggregate.cagara`](../prelude/aggregate.cagara),
  [`scalar.cagara`](../prelude/scalar.cagara),
  [`text.cagara`](../prelude/text.cagara),
  [`math.cagara`](../prelude/math.cagara),
  [`cast.cagara`](../prelude/cast.cagara) and
  [`date.cagara`](../prelude/date.cagara) for the SQL vocabulary.
- [`docs/PLAN.md`](PLAN.md) — design and architecture, including the type
  system and the lowering rules.
