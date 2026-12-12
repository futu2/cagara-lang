# Type inference audit, 2026-12

A focused audit of inference around `?`/`??` index variables, following reports of
helpers whose printed type was `expr ?g ??r string -> …` and of failures that
appeared when one parameter was used at several places inside nested helpers. Every
finding below was reproduced with the binary built from the tree at the time, reduced
to the smallest program that shows it, and — where the section says so — fixed with a
regression test.

The audit's shape: *one parameter, many mentions*. `?r` is one row per use of the
definition; `??r` is one row per mention inside the body. Everything that went wrong
involved the boundary between those two.

---

## 1. A second mention of a rank-2 parameter met the first marker — FIXED

```cagara-fragment
two = (p : expr col ??r string) => users & where (.name == p)
h   = q => two q                      -- q : expr col ??r string
w   = q => (two q) & leftJoin (h q) (.<id == .>id)
                                       -- error: `??r` (written twice) cannot unify
```

`h`'s inferred type is rank-2, so `q` is bound to a type containing the marker. The
second mention of `q` went through `freshen_poly`, which matched the *unbound
variable* rather than the type it was bound to, so no fresh row was made and the two
markers met. The error quoted text the reader never wrote, and the shape is exactly
"one parameter, several nested helpers".

Fix: `freshen_poly` resolves the head before matching, so every mention of a
rank-2 parameter is a mention. Regression:
`a_parameter_used_at_two_rank_two_arguments_is_freshened_each_time`.

## 2. A definition's signature could not describe a rank-2 parameter — FIXED

```cagara-fragment
two : expr col ??r string -> query { id = int, pt_dt = string } =
  (p : expr col ??r string) => x & where (.pt_dt == p)
  -- error: `??r` (written twice) cannot unify
```

The body is inferred first and coerced against the signature afterwards, so the two
parameter types met in `unify` with no notion of position. But a function's
*parameters* are a binder position: the signature's `??r` and the body's are one
promise written twice (alpha-equivalence). A *result* position has no mention to
freshen, so a marker there is still meaningless.

Fix: a scoped `marker_meet` permission, set only while function parameters are
compared (in either direction), and explicitly dropped before results are compared.
Definition-level rank-2 signatures and aliases of rank-2 helpers now typecheck; the
result-position rejection is unchanged. Regression:
`a_signature_can_describe_a_rank_two_parameter`.

A bare parameter still does not become rank-2 because the signature says so — a
signature describes the body, it does not type it. The diagnostic now says to repeat
the annotation on the lambda parameter. Bidirectional checking of the body against
the signature would remove that step, but it also moved four unrelated signature
diagnostics when tried, so it is left as a separate decision.

## 3. Marker diagnostics spoke about the wrong index — FIXED

`??g` failures were reported with the `??r` sentence, and a column argument could
surface as "a column expression cannot have phase ??g" from the variable binding,
naming neither the argument nor the rule. The rule is one rule: a marker accepts an
*index-free* value —

| argument | `??r` | `??g` |
|---|---|---|
| literal / expression built from literals | ✅ | ✅ |
| empty row / `const` phase | ✅ | ✅ |
| uncommitted variable (rank-2 inference) | ✅ | ✅ |
| another marker's mention | ✅ | ✅ |
| column read, concrete row, column/aggregate expression | ❌ | ❌ |

— and the message now says which index the argument carries and which sigil means
one index. The check happens before the variable binding, so a column argument is
reported at the argument instead of at a column read or a row equation one level
away. Regression: `a_double_question_phase_argument_is_explained_as_a_phase`.

Consequence, measured and documented: `??g` is only usable with phase-free arguments
(a literal, or another marker's mention). It is **not** a way to say "take the
caller's phase": a column or an aggregate is refused. `??r` remains the marker with a
real use, because a row-free value does not change with the row.

## 4. A `?g` a stage body specialises was reported as an equation — DIAGNOSED

```cagara-fragment
byId : expr ?g ?r int -> query ?r -> query ?r = i => q => where (.id == i) q
-- error (before): type mismatch: expected col, found ?g
```

`?g` in a signature is universal, so the definition promises to accept every phase;
a body that wraps a `where`/`select`/`agg` only works at that stage's phase. That is
correct to refuse, but the message named neither the cause nor either edit. The
diagnostic now names the phase the body pins and the two edits: write that phase in
the signature, or annotate the parameter `(p : expr ?g ?r t)` so the body chooses it.
Regression: `a_signature_phase_the_body_specialises_names_the_edits`.

The same helper written with `col` still needs its row named (`{ id = int | ?r }`)
before `.id` can be read; that is a separate rule and already documented.

## 5. A projection field that was a bare parameter lost the whole stage — FIXED

```cagara-fragment
n = p => q => q & select { v = p }
-- before: ?a -> query ?b -> query ?c
-- now:    expr win ?a ?b -> query ?a -> query { v = ?b }
```

`step_expr_row` waits while a field is an unresolved variable, because a use site can
still resolve it. At the definition's own final solve there is nothing left to wait
for, and waiting anyway dropped the row, the value and their connection from the
definition's type. That is the "type is just `-> ?c`" shape, and it made a signature
impossible to check against the body. At the final solve the field is now bound to
the expression the position requires. Regression:
`a_bare_parameter_in_a_projection_field_keeps_the_stage_row`.

## 6. A reused parameter was named in a column error but not a row error — FIXED

```cagara-fragment
f = pd => (users & where (.name == pd)) & leftJoin (orders & where (.status == pd)) (.<id == .>id)
-- before: no column `name`; available: id, name, age, active
-- now:    … If `pd` is the lambda parameter reused here, its row was fixed by its first use;
--         annotate it — `(pd : t)` … or `(pd : expr ?g ??r t)` …
```

`step_field` already appended that advice; a mismatch between two *tables'* rows is a
row equation, and it said only "no column", naming a column of a table the reader
never mentioned. `unify_rows` now appends the same note. Regression:
`a_reused_parameter_is_named_in_a_row_mismatch`.

---

## Open items, recorded rather than changed

* **`query ??r` is a footgun.** A query is a fixed set of columns, so a per-use row
  for it has no use, and the resulting definition cannot be instantiated
  (`f : query ??r -> …` rejects every argument). It should probably be refused at
  the declaration with "a query's columns are fixed; write `query ?r`", but that is
  a new surface restriction and needs its own decision.
* **A marker can be inferred and then appears in a printed type.** `h = q => two q`
  prints `expr col ??r string -> …` although `??r` was never written. The type is
  honest — callers must pass a row-free value — but a reader cannot tell an inferred
  marker from a written one. The printer has no distinction to show; the document
  (`CAGARA.md` §4.1) now explains the inference.
* **A normalization error could point into the prelude — FIXED in the diagnostics
  pass that followed this audit.** The known-limit case `inc : expr ?g ?r int ->
  expr agg ?r int` applied to `coalesce 0 (sum .age)` used to be refused at
  `<prelude>`'s `x ?? fallback`; the same happened to a bad `sortKey` direction,
  which blamed `prelude/aggregate.cagara`. A failure raised while a prelude body
  is being reduced is now re-attributed to the caller (`Normalizer::rebase_prelude`
  around `apply` and definition inlining), so the caret lands on the call or the
  label the reader wrote. The node's own origin is deliberately left stable: it is
  part of a relation's identity, and two uses of one query must still share a CTE.
* **Overloads and rank-2 meet only through the argument rule.** A marker argument is
  checked when the marker is bound; an unresolved overload inside the same expression
  can still defer, and the definition may print `[unresolved overload …]`. No wrong
  acceptance was found, but the printed type can be less informative than a resolved
  one.
