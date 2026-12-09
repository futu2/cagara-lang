# Diagnostics: kinds, fields, and exit codes

A diagnostic is the same object in every command and in the editor. It carries

- a **severity** — `error` fails the run, `warning` is reported and the run succeeds;
- a **kind** — the stable, machine-readable identity of the mistake (`unknown-column`,
  `type-mismatch`, …), which is independent of the wording of the message;
- a **position** — path, one-based line, and one-based character column;
- the **message** a reader acts on, and
- the **fixes** the compiler knows, when a fix is mechanical.

The message is language and may be reworded at any time. The **kind** is a contract: a
script that filters, groups or links diagnostics must use the kind, not text.

## Where a diagnostic appears

| Surface | Shape |
|---|---|
| `cagara file.cagara` (human) | `path:line:col: error: message` on stderr, plus `  fix: …` lines |
| `cagara check` (human) | the same, one per line, deduplicated across the tree |
| `cagara check --json` | one JSON object **per line** (JSONL), so a truncated run still yields what it got to |
| `cagara build --json` | one document: `{"version": 1, "dialect", "files", "diagnostics"}` |
| the language server | `textDocument/publishDiagnostics`, with `code` set to the kind's slug and `source` set to `cagara` |

A JSON diagnostic from `check`/`build` is:

```json
{
  "severity": "error",
  "kind": "unknown-column",
  "path": "reports.cagara",
  "line": 12,
  "column": 18,
  "message": "no column `amount`; available: id, total",
  "fixes": [{"title": "rename to `total`", "edit": "amount → total"}]
}
```

`build --json`'s document shape is versioned (`"version": 1`). Adding a field keeps the
version; removing one or changing its meaning bumps it. Each query carries
`{"name", "sql", "out", "params"}`: under `--bind`, `params` lists
`{"name", "type", "placeholder"}` in host order, and a literal build leaves it empty because
the values are already in the SQL.

## Kinds

| Kind | What it means | The usual fix |
|---|---|---|
| `unknown-column` | the row has no column with that name | fix the name (the message lists the columns and a nearest match) |
| `unknown-name` | a definition, type or builtin the module does not have | fix the spelling; `import` a module or drop the name |
| `type-mismatch` | two types that cannot be unified | follow the message; `maybe` is usually the cause |
| `overload` | no candidate fits, or a use fits several | annotate the argument (a literal or a parameter), or cast |
| `not-a-condition` | a non-`bool` where a predicate belongs | compare it, or wrap with `isTrue`/`isNotNull` |
| `aggregate-placement` | an aggregate or window where it cannot go | compute it in `agg`, or in a `select` field, then filter/sort later |
| `join-overlap` | a join whose two inputs use one column name | rename one side, or use the `right_` column the join produces |
| `join-side` | `.<x` / `.>x` where the predicate does not have two sides | read the column without a side, or fix the join's shape |
| `syntax` | a token the grammar does not accept | the message names what was expected |
| `recursion` | a definition that refers to itself | break the cycle; Cagara has no recursion |
| `lowering` | the relation is well typed but the target cannot spell it | another `--dialect`, or restructure the stage |
| `limit` | a **documented compiler limit** was reached (depth, work, size) | split the definition, or simplify the pipeline |
| `error` | none of the above — the catch-all | read the message |

`limit` is not a bug in the query and not a crash in the compiler: it says the compiler's
budget is smaller than the program. `lowering` is about the target, not the language: the
same query can compile for another dialect.

## Exit codes

| Command | `0` | `1` | `2` |
|---|---|---|---|
| `cagara file.cagara` | compiled (or a library with no `main`) | a diagnostic | a usage error |
| `cagara check` | every file checks (warnings allowed) | at least one error | a usage error |
| `cagara build` | every root query compiled | at least one error | a usage error |
| `cagara fmt --check` | already formatted | formatting would change a file | a usage error |

## In CI

A pre-commit hook is one line:

```sh
cagara check src
```

A script that groups failures by kind reads the JSONL and keys on `kind`:

```sh
cagara check --json src | jq -r '"\(.kind)\t\(.path):\(.line)"' | sort | uniq -c
```

A build system consumes `cagara build --json` and never parses SQL text:

```sh
cagara build --json --out build/sql src > build/manifest.json
```

Warnings do not fail a run. There is no per-diagnostic suppression syntax yet; a
documented `---` block silences the "has no doc comment" warning only, because that
warning exists to be satisfied rather than to be ignored.
