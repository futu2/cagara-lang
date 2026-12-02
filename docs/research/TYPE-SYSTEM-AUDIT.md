# Type-system audit: implementation vs theory

> Goal: before writing the paper, write down **the rules that actually run in the
> implementation**, one by one, mark where they diverge from the `CORE-CALCULUS.md`
> draft, and judge whether each divergence is an "implementation defect" or a
> "draft that is too ideal". This is the factual basis for the theory-first refactor.
>
> Method: record only the rules readable from the code, never "how it ought to be".
> Every number/rule is traceable to a file and a line number.

---

## 0. The conclusion in one sentence

The implementation infers with **Hindley–Milner + row polymorphism + one implicit
phase parameter**. The first two have a clean theory; the third does not: the phase
of `expr` is a **type parameter inferred from context and invisible in the syntax**,
which makes "the same surface type mean different things in different positions".

That is the source of the "what a mess" feeling, and it is the formalisation gap the
paper must close first.

---

## 1. Type representation (`check/ty.rs:10`)

```rust
enum Ty {
    Var(u32),                 // unification variable
    Rigid(u32, String),       // a rigid variable from a signature; unifies only with itself
    Poly(u32, String),        // ??r -- instantiated separately at each use
    Gen(u32),                 // a quantified variable of a scheme
    Con(&'static str, Vec<Ty>),
    Nat(u32),                 // precision/scale of `decimal`
    Fun(Box<Ty>, Box<Ty>),
    Row(Vec<(String, Ty)>, Box<Ty>),
    Empty,
    MapKey(Box<Ty>, Box<Ty>),
    KeyAffix(&'static str, String),
    Merge(Box<Ty>, Box<Ty>),
    MapValue(Box<Ty>, Box<Ty>),
    RemoveKey(Box<Ty>, Box<Ty>),
    Sym(String),              // a string literal used as a type
}
```

[Superseded: the last three row-operation variants are gone. They became one
neutral-term variant, `Stuck(RowOp, Vec<Ty>)`, so `merge`, `joinOverlay`,
`mapValue` and `removeKey` share a single shape instead of one `Ty` case each --
which is what let `zonk` reduce only `merge` and leave the others stuck forever.
See EFFECT-SYSTEM.md §7.2 and TYPE-SYSTEM-SPEC.md §2.3.]

### 1.1 The inconsistency with `Kind`

`Kind` has only four variants (`check/ty.rs:321`):

```rust
enum Kind { Type, Row, KeyMap, ValueMap }
```

But `Ty` has **15 variants**, of which `Nat`, `Sym` and `KeyAffix` belong to no kind
at all, while the kind of `Fun`/`Row`/`Empty` depends on their arguments. **The
implementation has no general kind-checking mechanism**, only one special case
(`infer.rs:1187`, `expected_kind == Kind::KeyMap`).

The draft §1 defines:

```text
K ::= Type | Row | Phase | Card | Dialect | Weight
```

By contrast: the draft has a `Phase` kind, the implementation does not -- phase is
encoded as the first argument of `Con("expr", ..)`. **This is the first design point
that needs a decision.**

---

## 2. Surface type → internal type (`conv`, `infer.rs:846`)

`conv(t, phase, names)`'s `phase` argument comes from the context. Its handling of
`expr` (`infer.rs:975-1000`) is:

```rust
"expr" => {
    let r = self.conv(&args[0], phase, names)?;
    // expr ?g ?r (row ?s) is a special case; it goes through record_expr ?g if is_row_app(&args[1]) { return Ok(record_expr(phase, r, fresh_row(), output)); }
    let a = self.conv(&args[1], phase, names)?;
    Ok(expr(phase.clone(), r, a))   // ← inserts the third argument the user never wrote
}
```

Where the phase comes from (`infer.rs:836-843`):

| surface shape | `phase` passed in |
|---|---|
| `expr ?r a` | **`self.fresh()`** -- a fresh unification variable |
| `expr agg ?r a` | `con("agg")` |
| `expr win ?r a` | `con("win")` |

**Conclusion**: the surface `expr ?r a` actually means `expr g ?r a`, where `g` is a
**variable still to be unified**. The user cannot see it, but it takes part in
unification, and the error on failure comes from it.

### 2.1 Correction (measured, round 3)

**The judgement in this section is wrong.** The phase is not "inherited from the
context"; it is **decided by the shape of the signature itself** (`infer.rs:820-843`):

| signature shape | phase |
|---|---|
| `expr ?r a` | **fresh variable → quantified by `generalize_with`** |
| `expr agg expr ?r a` as a parameter | `agg` |
| `expr win expr ?r a` as a parameter | `win` |
| both an agg and a win parameter | error |

That is, `expr ?r a` is the HM form of `∀ (g : Phase). expr g ?r a` -- **it is
already explicit quantification, only not written out in the syntax** (the standard
HM approach).

Measured:

- `expr ?r int -> expr ?r int` **works** in both a row and an agg position
- `expr agg expr ?r int -> ...` **only** works in an agg position

The comment on `scheme_result_expr` (`ty.rs:610`) confirms it: "A variable phase in a
polymorphic signature: the call site's own phase is what matters".

So this is not an implementation defect but **missing documentation**: the user
cannot see that the shape `expr agg expr ...` pins the phase down. See
`CORE-CALCULUS-V2.md` §11.

The real remaining problems:
1. `scheme_result_expr` always reports `Phase::Row` for a variable phase (an approximation, not exact)
2. the user cannot **explicitly** demand a particular phase (only express it indirectly through `expr agg expr ...`)
3. `expr agg ?r` does not exist syntactically (`expr` takes only 2 type arguments)

**The way out** (see §7) applies only "if explicit syntax is to be added"; it is not a bug fix.

---

## 3. The phase algebra (`rules.rs:96`)

```rust
mix(a, b) -> Result<Phase, String>
```

The full truth table derived:

```
            Const      Row      Agg      Win
Const       Const      Row      Agg      Win
Row         Row        Row      ERR      Win
Agg         Agg        ERR      Agg      ERR
Win         Win        Win      ERR      Win
```

Properties (**measured**, all 16 cells run, 0 asymmetries, 0 non-associativities):

- **commutative**: `mix(a,b) == mix(b,a)`
- **associative**: `mix(mix(a,b),c) == mix(a,mix(b,c))` (where both sides are defined)
- **`Const` is the unit**
- **`Row` is the zero of `Agg`**: `mix(Row, Agg) = ERR`
- **`Win` absorbs `Row`**: `mix(Row, Win) = Win` -- but `mix(Agg, Win) = ERR`

### 3.1 Algebraic structure: not a lattice, a partially ordered forest

Read `mix` as a partial operation, with `ERR` meaning undefined. The defined part
gives a partial order:

```
Const ≤ Row ≤ Win
Const ≤ Agg
```

`Agg` is **incomparable** with both `Row` and `Win`, therefore:

- `Row ⊔ Agg` is undefined
- `Agg ⊔ Win` is undefined

**So `(Phase, mix)` is not a join-semilattice**, but "a partial semilattice on four
points with two undefined joins". This characterisation is far more precise than
"Phase: Row|Agg|Win"; the paper should say this, and explain why `Agg` and `Row` have
no join (semantically: an aggregate consumes a row, so it cannot coexist with a row).

There is one more rule (`rules.rs:120`):

```rust
fn nested(what, p): Const | Row => Ok, Agg => Err, Win => Err
```

that is, aggregates/windows cannot nest.

**These three things (mix, nested, and the phase inference of §2) together are the
implementation's phase system; the draft §1 only says "Phase: Row | Agg | Win", giving
no algebra.**

---

## 4. Implicit coercions (`coerce`, `infer.rs:2705`)

**Correction (round 7): there are actually 11 rules, not 4.** At the time I had only
grepped the arms starting with `Ty::Con` and missed `Row`/`Empty`/`list` and the
catch-all at the end. The full list is in `CORE-CALCULUS-V2.md` §15.

[Superseded: `coerce` is now four functions plus a fallback -- `coerce_record_slot`,
`coerce_value`, `coerce_sql_bridge`, `coerce_stage_entry` -- not one flat match over
eleven arms. See EFFECT-SYSTEM.md §5, §9.]

Four places, all around `expr`:

| from | to | condition |
|---|---|---|
| `Row` / `Empty` | `record_expr` | `ea.len() == 4` |
| `record_expr` | `expr` | `ra.len() == 4` |
| scalar `s` | `expr` | `s ∈ SCALARS` (6 of them) |
| `list a` | `expr` | `ea.len() == 3`, and `a` unifies with `ea[2]` |

`SCALARS = ["int","float","string","bool","date","timestamp"]`
(`check/reduce.rs:215`).

**This is "a scalar automatically promoted to an expression"**, equivalent to one
subsumption:

```
s ∈ {int,float,string,bool,date,timestamp}
────────────────────────────────────────── (scalar→expr)
Γ ⊢ e : s    ⟹    Γ ⊢ e : expr ?g g r s
```

Note that there is **no reverse rule** (`expr` cannot be demoted to a scalar) --
except rule 6 of V2 §15, which applies to **row-free** expressions.

`decimal p s` is not in `SCALARS`. Verified in round 9: this is **design
consistency**, not a gap -- `lift` promotes **literals** only, and `float → decimal`
may lose precision, so `toDecimal 18 2 x` is required explicitly. The only thing
actually wrong was the wording of `lift`'s comment, which has been fixed. See
V2 §15.7-15.8.

---

## 5. The two row-polymorphism variables (`Ty::Poly` vs `Ty::Rigid`)

| notation | variant | unification behaviour |
|---|---|---|
| `?r` | `Var` or `Rigid` | ordinary unification / only with itself |
| `??r` | `Poly(u32, String)` | **never unifies**; the use site is replaced by a new variable via `freshen_poly` |

Why `Poly` exists (comment at `ty.rs:15-27`): a helper takes a row; with `?r` the two
sides of a join would be two different rows, and unification would report an error;
`??r` lets each use be instantiated separately.

**This is a real design with a theoretical counterpart** (it corresponds to the
difference between ∀ and a skolem in row polymorphism), but the implementation
realises it as "never unify + refresh at the use site" rather than as standard
∀-elimination. The paper needs to spell out the equivalence.

---

## 6. Constraints (`Cons`, `ty.rs:329`)

There are 13 kinds of deferred constraint: `Overload`, `Filter`, `Project`, `Update`,
`JoinOn`, `Set`, `Lit`, `Ascribe`, `Within`, `Omit`, `Merge`, `MapValue`, `JoinOut`.

[Superseded: `Cons` now has 12 variants -- `Merge` was removed. See EFFECT-SYSTEM.md
§6.2.]

They are dispatched to `step_*` by `solve()`. **This deferred-constraint machinery
does not appear in the typing rules of draft §4** -- the draft gives only inference
rules, not the "generate constraints + solve them" mechanism.

This may be the most valuable part of the paper: **expressing SQL's semantic
constraints (an aggregate must be grouped, the rows on both sides of a join predicate
must match) as a decidable constraint system**, rather than as special cases inside
inference.

---

## 7. The list of divergences from the draft

| # | draft | implementation | nature |
|---|---|---|---|
| 1 | `K ::= Type \| Row \| Phase \| ...` | `Kind` has only 4, no Phase | **needs a decision**: put phase into the kinds, or use a `g` position parameter |
| 2 | `Expr (g :: Phase) r a` explicit | the phase of `expr ?r a` is quantified | **the original "defect" verdict is wrong** (see §2.1) |
| 3 | `Query r s` (indexed monad) | no `Query` in `ty.rs`, uses `Con("query", [row])` | needs a decision: introduce the index or not [Superseded: the index was not adopted as a monad; `&` is function application, not a bind. See EFFECT-SYSTEM.md §4.6.] |
| 4 | no constraint system | 13 kinds of `Cons` + `solve` [Superseded: 12 now; `Merge` was removed. See EFFECT-SYSTEM.md §6.2.] | **missing from the draft**: should go into §4 |
| 5 | no `??r` semantics | `Poly` never unifies | **missing from the draft**: should go into §2 |
| 6 | no implicit coercions | **11** `coerce` rules (originally recorded as 4) [Superseded: four functions plus a fallback. See EFFECT-SYSTEM.md §5.] | **missing from the draft**: now written as subsumption (V2 §15) |
| 7 | `Maybe A` is a built-in type | `Con("maybe", [a])` | consistent |

---

## 8. Recommended refactoring order

1. **Settle the kinds first**: give every variant of `Ty` a kind, write the
   kind-checking rules. This step decides whether `Phase` is a kind.
2. **Then settle the surface shape of `expr`** (§7 item 2): three options below.
3. **Write `coerce` as subsumption rules**, and prove them decidable.
4. **Write `Cons` as a constraint language**, with generation rules and a solving
   algorithm.
5. Only then touch the implementation.

### §8.1 The three possibilities for `expr`

**A. Write the surface out in full**: `expr row ?r a` / `expr agg ?r a` / `expr win ?r a`.
- Advantage: syntax is semantics; `conv` becomes a pure syntactic translation.
- Drawback: every signature gains a word; the whole prelude has to change.

**B. Drop the internal phase and use an outer constructor**: `expr ?r a`, `expr agg expr ?r a`, `expr win expr ?r a`.
- Advantage: `expr` has only one meaning; the phase is structure.
- Drawback: `_+_` and friends would have to accept both `expr` and `agg (expr)`, needing overloading or subtyping.

**C. Quantify the phase explicitly as a kind variable**: `expr (g : Phase) ?r a`, so a signature can write `∀g.`.
- Advantage: closest to the draft; can express `_+_`'s phase polymorphism.
- Drawback: needs a kind system and explicit quantification; the most work.

> Leaning towards **C**: it is the only option that explains "`_+_` holds for both row
> and agg", while A/B are either redundant or need overloading. The price is really
> implementing kinds, which is exactly the rigour the paper needs.

---

## 9. Literal promotion (`lift`, `infer.rs:2812`)

```
int    → int          (reflexive)
int    → float
int    → decimal p s
string → date
string → timestamp
int/string → Var       (recorded as Cons::Lit, solved later)
other      → ordinary unification
```

`Cons::Lit` is deferred: when `int` and `string` meet an unknown variable they do
**not decide immediately**, but hang a constraint and wait for more information. That
is how "polymorphic literals" are implemented.

**Note that `bool` is not in the promotion table**: `true` cannot be used as an `int`.

---

## 10. Overload selection (`overload.rs`)

Three steps (`overload.rs:85`, `121`):

1. `fitting(m, cands, target)` -- try unification, keep what unifies (roll back afterwards)
2. `prefer(...)` -- score when there is more than one candidate
3. the score comes from `match_score` → `param_score` + `value_score`

The score table (`overload.rs:229`, `260`, **heuristic, not declarative**):

| candidate parameter | argument | score |
|---|---|---|
| `expr ?r T` | `expr ?r T'` | `4 + value_score` |
| `expr ?r T` | `Var` | 1 |
| `maybe T` | `Var` | −1 |
| `expr ?r T` | `Con` | −4 |
| `Con` | `expr ?r T` | −2 |
| `Con` | `Var` | 0 |

`value_score` then gives −3…+3 by the maybe/variable combination.

**Correction (round 6): that judgement was too heavy.** Three pieces of evidence show
it is not an unprincipled scorer:

1. **it only takes effect once the argument types are resolved** (`prefer`'s third
   layer, `ranked_on_resolved_arguments`). While they are unresolved the whole
   decision is **deferred** to the arbitration phase, with no guessing.
2. **equal scores = ambiguity** (`winners.len() > 1` → `ambiguous use`); it never
   silently picks one because of declaration order.
3. each score reads out its intent: an `expr` parameter with an `expr` argument gets
   +4 (a row expression wants a row-index parameter), a `maybe` candidate with an
   unknown argument gets −1 (the language is non-null by default).

**Transitivity**: for a fixed argument each candidate gets a scalar, and comparison of
scalars is necessarily transitive. So there is no non-transitivity -- still less any
need to replace it with a partial order.

**The remaining real problem**: the criterion for "resolved"
(`any_resolved_argument` checks whether the value type is `Var`) is an approximation,
not a genuine information-sufficiency criterion. The paper should make it precise.

See `CORE-CALCULUS-V2.md` §14.

---

## 11. Recursion, forward references and checking order

Three rules (`infer.rs:115-147`, with the `active` stack at `206`/`261`):

| case | handling |
|---|---|
| defined **above** and already checked | use its memoized scheme (`self.schemes`) |
| defined **below** (forward reference), but not on the stack | use `i < self.current`: use the cache or check inline |
| being **checked right now** (on `active`) | **error**: `refers to itself; recursion is not supported`, then give a fresh type and carry on |

The key soundness fix (recorded in a comment): earlier, "give a fresh type" let
`q = q` pass checking and fail only in the normalizer. Now it is reported at the
**cycle-closing point**, and the message says explicitly that recursion is unsupported.

`freshen_poly` (`infer.rs:1492`): replaces `Ty::Poly` with a new
`fresh_with(false, true, Kind::Row)` variable, recursing into every constructor. This
implements §5's "instantiated separately at each use".

**The paper needs to state clearly**: this is not general recursive types but
**explicit rejection of recursion** (no `fix`, no `letrec`). That keeps type checking
at HM's decidability.

---

## 12. The four arguments of `record_expr`

`record_expr(phase, row, fields, output)`:

- `phase`: the same phase as `expr`
- `col`: the input row
- `fields`: a row of field expressions (each field is an `expr`)
- `output`: the output row

The surface shape `expr ?r (row ?s)` is translated into it. This is the parameter type
of `select`/`update`.

**Why `output` has to be separate from `fields`**: each field has a value type, and
the output row has to be verified and computed by a stage constraint
(`Cons::Project`).

---

## 13. The complete list of divergences (updated)

| # | draft | implementation | nature |
|---|---|---|---|
| 1 | `K ::= Type \| Row \| Phase \| ...` | `Kind` has only 4, no Phase | **needs a decision** |
| 2 | `Expr (g :: Phase) r a` explicit | the phase of `expr ?r a` is quantified | **the original "implementation defect" verdict is wrong**; it is standard HM practice (§2.1) |
| 3 | `Query r s` (indexed monad) | no `Query`, uses `Con("query", [row])` | needs a decision [Superseded: `&` is function application, not a bind. See EFFECT-SYSTEM.md §4.6.] |
| 4 | no constraint system | 13 kinds of `Cons` + `solve` [Superseded: 12 now; `Merge` was removed. See EFFECT-SYSTEM.md §6.2.] | **missing from the draft** |
| 5 | no `??r` semantics | `Poly` never unifies | **missing from the draft** |
| 6 | no implicit coercions | **11** `coerce` rules [Superseded: four functions plus a fallback. See EFFECT-SYSTEM.md §5.] | **missing from the draft** | ✅ V2 §15 |
| 7 | `Maybe A` is built in | `Con("maybe", [a])` | consistent |
| 8 | no phase algebra | `mix` is a partial semilattice forest | **missing from the draft, and it is this round's measured conclusion** |
| 9 | no literal promotion | 5 rules + `Cons::Lit` | **missing from the draft** |
| 10 | no overloading | heuristic scoring | **missing from the draft, and the hardest to formalise** |

---

## 14. Three hard conclusions the paper can use immediately

1. **`(Phase, mix)` is a commutative semilattice with two undefined points** (§3.1,
   measured over 16 cells: 0 counterexamples to commutativity, 0 to associativity).
   This explains why `Agg` and `Row` cannot mix.

2. **`expr`'s phase is an implicit type parameter** (§2); this is the only place where
   "the surface type's shape is not the internal type's shape".

3. **The constraint system is deferred and decidable** (13 kinds of `Cons`, dispatched
   by `solve`), which turns SQL's semantic checks (an aggregate must be grouped,
   join-predicate rows must match) into part of type checking rather than post-hoc
   validation. **This is probably the part most worth writing up.**
   [Superseded: 12 kinds of `Cons` now, `Merge` having been removed. See
   EFFECT-SYSTEM.md §6.2.]
