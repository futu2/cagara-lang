# Core calculus v2: starting from kinds

> This file **replaces** part of `CORE-CALCULUS.md` (not all of it: the design
> principles, laws and extension list in that document still hold). The
> difference is that this one **starts from the implementation audit**
> (`TYPE-SYSTEM-AUDIT.md`): every rule records which mechanism in the
> implementation it corresponds to, or is a **correction** of the implementation.
>
> The style follows the Haskell tradition: kinds first, then types, then terms,
> then typing; each step introduces only the concepts it needs.
>
> **Status**: the proposal in §0 and §7 was **adopted**. `expr` now takes its phase
> as the first argument and the nested `agg (expr …)` / `win (expr …)` spellings are
> gone, so the `expr ?r a` forms quoted below are the *pre-change* syntax this
> document argued against. They are kept as the record of that argument, not
> corrected in place; `EFFECT-SYSTEM.md` is the definition and it writes the phase.

---

## 0. Why rewrite

The typing rules of the existing draft are idealised: it writes
`Γ ⊢ e : Expr g r a` with `g` explicit. But in the implementation **`g` is an
implicit type parameter** (audit §2): `expr ?r a` becomes `expr g ?r a`
internally, and `g` is inferred from context.

If the paper's rules differ from the implementation, the paper is not describing
this language. So this calculus settles one thing first: **make `g` syntactically
visible**. The remaining rules stay as close to the implementation as possible.

---

## 1. Kinds

```text
K ::= Type
    | Row
    | Phase
    | KeyMap
    | ValueMap
    | Nat
```

One more than the implementation: `Phase` (in the implementation `Kind` has only
4 variants, and phase is stuffed into argument 0 of `Con("expr")`), and `Nat` (the
implementation's `Ty::Nat` has no kind).

### 1.1 The residents of each kind

| Kind | Residents | Correspondence in the implementation |
|---|---|---|
| `Type` | `int` `float` `string` `bool` `date` `timestamp` `decimal p s` `maybe A` `list A` `expr g r a` `agg χ` `win χ` `query r` | `Con`，`Fun` |
| `Row` | `{ l₁ : T₁, …, lₙ : Tₙ }`, row variable `r` | `Row`, `Empty`, `Var` with `Kind::Row` |
| `Phase` | `const` `col` `agg` `win` | the implementation's `Ty::Con("const"/"row"/"agg"/"win", [])` |
| `KeyMap` | `id` `prefix "s"` `suffix "s"` `compose f g` | `MapKey`, `KeyAffix` |
| `ValueMap` | `nullable` `nonnull` | `MapValue`, `Ty::Sym` |
| `Nat` | `0` `1` `2` … | `Ty::Nat` |

**Criterion**: the first argument of `expr` must have kind `Phase`, the second
must have kind `Row`, the third must have kind `Type`. This check is missing in
the implementation (audit §1.1).

### 1.2 The key decision: `Phase` is a kind, not a type

Reason: a phase is not the type of a value, it **indexes** a type. `expr` is a
three-argument constructor with two indices (phase, row) and one content (the
value type).

If phase were a resident of kind `Type`, then `expr row r int` and
`expr int r int` would both be well formed, but the latter is meaningless.
Putting it in kind `Phase` lets the kind check rule it out.

**This corresponds directly to option C of audit §8.1.**

---

## 2. Types

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s              p, s ∈ Nat
       | maybe A
       | list A
       | expr ?g g r A               g : Phase, r : Row
       | agg A                    A must be expr-shaped
       | win A                    A must be expr-shaped
       | query r                  r : Row
       | A -> B
```

Rows:

```text
r, s ::= ⟨⟩                     empty row
       | ⟨l₁ : T₁, …, lₙ : Tₙ | r⟩   row extension, r is the tail (Empty or a variable)
```

### 2.1 `expr`'s phase is an index, not a parameter

The three positions mean different things:

- `g` — at which stage the value is available (`const`/`col`/`agg`/`win`)
- `r` — which row is read
- `A` — the type produced by evaluation

This agrees with the implementation (`expr` is internally `Con("expr", [g, r, a])`);
the only difference is that **the syntax makes `g` visible**.

### 2.2 `agg`/`win` as separate constructors (a correction)

In the implementation `agg`/`win` are phase values of `expr`, and
`Con("agg", [inner])` also exists (`ty.rs:608`). To stay compatible with the
implementation, this calculus stipulates:

```text
agg ⟨ e : expr ?g row r A ⟩  ⟹  expr agg r A      (merge)
```

That is, `agg` is sugar for `expr agg`. **But both can be written on the surface**,
because
the `agg` form is used heavily in the constructor signatures of the prelude
(`_&*_ : query ?r -> expr agg expr ?r (row ?s) -> query ?s`).
[Superseded: "the prelude" here means the SQL vocabulary, which now lives in
`prelude/std.cagara`; `prelude/core.cagara` holds only the calculus base and the
general combinators. See EFFECT-SYSTEM.md §8.]

The paper should put it this way: `agg` is not a separate type but an intuitive
alias for one phase of `expr`. This aligns with item 7 of audit §7.

---

## 3. The phase algebra

Define `mix` as a **partial** function (audit §3.1, measured):

```text
mix : Phase × Phase ⇀ Phase

mix const p = p
mix p const = p
mix row row = row
mix agg agg = agg
mix win win = win
mix row win = win
mix win row = win
-- everything else is undefined
```

### 3.1 Structural theorems

**Proposition 1**: `(Phase, mix)` is commutative and associative (where defined),
and `const` is the unit.

**Proposition 2**: the partial order on the defined part

```
  const ≤ row ≤ win
  const ≤ agg
```

`agg` is **incomparable** with `col` and `win`, so `row ⊔ agg` and `agg ⊔ win` are
**undefined**.

**Proof**: read directly off the table for `mix`; commutativity/associativity are a
finite enumeration over the 16 cells (audit §3.1, measured: 0 asymmetric, 0
non-associative).

### 3.2 The semantic explanation of the undefined cases

`mix row agg` being undefined is **not** implementation laziness; it is a semantic
fact:

> An aggregate consumes a whole group, while a row expression reads a single row.
> One expression cannot read both "this row" and "the whole group" — that would
> require deciding first which one to read.

So the undefined points of `mix` are exactly where the language's **type errors**
come from. This explains why `.amount + sum .amount` is an error, and why the
report is "aggregates cannot nest or mix with ungrouped columns".

**How to write it in the paper**: take this semantic fact as an axiom, of which
`mix` is the formalisation.

### 3.3 The table agrees with the implementation (measured)

Four representative cases, all run on `cagara 0.5.1`:

| Expression | `mix` | Implementation |
|---|---|---|
| `.a + sum .a` (row + agg) | undefined | `error: aggregates cannot mix with ungrouped columns` ✅ |
| `coalesce 0 (sum .a) + rank {..}` (agg + win) | undefined | `error: mixes an aggregate with a window function` ✅ |
| `coalesce 0 (sum .a) + 1` (agg + const) | `agg` | generates `COALESCE(SUM(a), 0) + 1` ✅ |
| `ifThenElse true 1 2` (const + row) | `col` | generates ✅ |

**Note the second row**: the `agg + win` error is deliberately different from
`row + agg` ("use `agg` first, then `select` the window" vs "wrap columns in
`group`"). This shows that the two undefined points have **different suggested
fixes**, so the paper should present them as two distinct error classes rather than
a vague "phase conflict".

---

## 4. Terms and typing

### 4.1 Expressions

```text
Γ, (r.l : A) ⊢ e : expr ?g g r A
────────────────────────────── (Field)
Γ ⊢ .l : expr ?g g r A

Γ ⊢ e₁ : expr ?g g r A     Γ ⊢ e₂ : expr ?g g r A     A has Num
──────────────────────────────────────────────────────────── (Arith)
Γ ⊢ e₁ + e₂ : expr ?g g r A

Γ ⊢ p : expr ?g g r bool    Γ ⊢ a : expr ?g g r A    Γ ⊢ b : expr ?g g r A
───────────────────────────────────────────────────────────────── (If)
Γ ⊢ if p then a else b : expr ?g g r A

Γ ⊢ e : expr ?g row r A
───────────────────── (Agg)
Γ ⊢ agg e : expr agg r A
```

**`(Agg)` is new**: in the implementation it is enforced by `Cons` at the phase
boundary; here it is written as a rule.

### 4.2 Implicit conversions (subsumption)

The four `coerce` rules of audit §4 are written as two rules:

```text
s ∈ {int, float, string, bool, date, timestamp}
────────────────────────────────────────────── (ScalarToExpr)
Γ ⊢ e : s   ⟹   Γ ⊢ e : expr ?g g r s

Γ ⊢ e : expr ?g row r A     g ≤ row
──────────────────────────────────── (PhaseSub)
Γ ⊢ e : expr ?g g r A
```

The second rule uses the partial order of §3: `const ≤ row ≤ win`, `const ≤ agg`.

**Note whether `const ≤ win` holds**: by transitivity of `const ≤ row ≤ win`, it
does. The implementation's `mix const win = win` agrees with it.

### 4.3 Literal widening

```text
──────────────────────────── (LitInt)
Γ ⊢ n : int        (n is an integer literal)

Γ ⊢ n : int  ⟹  Γ ⊢ n : float
Γ ⊢ n : int  ⟹  Γ ⊢ n : decimal p s
Γ ⊢ s : string ⟹ Γ ⊢ s : date        (s is a date-shaped string literal)
Γ ⊢ s : string ⟹ Γ ⊢ s : timestamp
```

**No rule for `bool`** (measured: `q : expr ?r int = true` reports
`expected int, found bool`).

Widening `int`/`string` to an unknown type is a deferred constraint in the
implementation (`Cons::Lit`); here it is written as one pending rule:

```text
  Γ ⊢ n : int    τ unknown
  ───────────────────────── (LitDefault)
  n : τ  ⟹  solve τ = int   (if τ is still unknown when constraint solving ends)
```

This is an instance of HM defaulting; the paper can file it under "literal
polymorphism".

### 4.4 Queries

```text
Γ ⊢ q : query r
Γ ⊢ e : expr ?g row r s
──────────────────────── (Select)
Γ ⊢ q & select e : query s

Γ ⊢ q : query r
Γ ⊢ p : expr ?g row r bool
────────────────────────── (Where)
Γ ⊢ q & where p : query r

Γ ⊢ q : query r     Γ ⊢ f : expr ?g row r (row s)
──────────────────────────────────────────────── (Update)
Γ ⊢ q & update f : query (merge r s)
```

These three correspond to `_&=_`, `_&?_`, `_&+_` in the prelude.

[Superseded: these query-stage combinators are defined in `prelude/std.cagara`
(the SQL vocabulary), while `prelude/core.cagara` holds only the calculus base and
the general combinators (`_&_`, `$`, `>>>`, `<<<`). See EFFECT-SYSTEM.md §8.]

---

## 5. The constraint system (the implementation's kinds of `Cons`)

[Recorded when there were 13 kinds. There are 12 now: the `Cons::Merge`
constraint was removed. See EFFECT-SYSTEM.md §6.2.]

This is the part the audit judged **most publishable**, and the part the existing
draft lacks entirely.

### 5.1 Why constraints are needed

The parameter type of `select` is `expr ?r (row ?s)`: every field is an
expression, and the output row must be computed from the fields. HM's type arrow
cannot express "the field name decides the label of the output row".

The implementation's solution is **deferred constraints**: inference only
generates constraints, and they are solved together at the end.

### 5.2 The constraint language

```text
C ::= Overload(name, cands, target)
    | Filter(pred, row)
    | Project(fields, input, output)
    | Update(fields, input, output)
    | JoinOn(left, right, pred)
    | Set(kind, left, right)
    | Lit(literal, target)
    | Ascribe(expr, type)
    | Within(fields, row)
    | Omit(row, key)
    | Merge(left, right, output)
    | MapValue(mapper, row, output)
    | JoinOut(side)
```

### 5.3 Generation and solving

```text
Γ ⊢ e : τ  ⇝  (τ', C)          inference produces a type and constraints
C is satisfiable  ⟹  Γ ⊢ e : τ'         successful solving means the type is right
```

Solving is **dispatch** (`step_*`): each `Cons` has a corresponding resolution
rule, and resolution may produce new constraints, until a fixed point. **This
guarantees decidability** (no recursive unfolding, no free generation).

### 5.4 Theorems the paper can claim

**Theorem (decidability of constraints)**: constraint solving terminates in
finitely many steps.

**Reasoning** (needs a careful proof): each `step_*` either eliminates one
constraint or reduces it to a smaller one; the candidate set of `Overload` is
finite; `Merge`/`MapValue` act on finite rows.

[Superseded: `Cons::Merge` no longer exists — `merge` computes a row *type* for
`update` and is not a query-level primitive; there are 12 variants now. See
EFFECT-SYSTEM.md §6.2.]

**This is where the most rigour is needed** — the implementation's `solve` is a
loop, and the paper must give a measure to prove termination.

---

## 6. Divergences from the implementation and the plan to correct them

| # | Calculus | Implementation | Action |
|---|---|---|---|
| 1 | `Phase` is a kind | not a kind | add the kind check |
| 2 | `expr g r a` explicit | `expr ?r a` inferred implicitly | **change the syntax** (see §7) |
| 3 | subsumption rules | 4 `coerce` rules | align, add the missing `decimal` rule |
| 4 | formal constraint language | 13 kinds of `Cons` | write a termination measure for `solve` |
| 5 | overloading as a heuristic (audit §10) | scoring | **needs a deterministic replacement** |

[Superseded: row 4 — there are 12 kinds of `Cons` now, `Merge` having been
removed. See EFFECT-SYSTEM.md §6.2.]

### 6.1 The concrete proposal for item 5

The implementation's scoring cannot be formalised. The calculus proposes:

```text
prefer(p, q)  ⟺  p is more specific than q (a partial order)

The specificity partial order:
  expr ?g ?r A  <:  expr ?g ?r (maybe A)      (non-null is more specific)
  A          <:  expr ?g ?r A              (a value is more specific than an expression)
  expr ?g ?r A  <:  expr ?g ?r B   if A <: B
```

**Theorem (uniqueness of overloading)**: if `C` contains a candidate that is
strictly most specific, choose it; otherwise report ambiguity.

This **changes existing behaviour** (currently the highest score wins, and equal
scores silently pick one). The paper must be honest about this and give the
classes of programs affected.

---

## 7. The syntax of `expr`: three options

(See audit §8.1; the complete form is given here.)

### A. Explicit phase

```cagara-fragment
f : expr ?g row ?r int
g : expr agg ?r int
```

- Pro: the syntax is the semantics.
- Con: the whole prelude has to change; `_+_` would need three groups of
  overloads (it is inferred implicitly now).

[Superseded: the SQL-vocabulary prelude is `prelude/std.cagara`; the calculus
base and general combinators are in `prelude/core.cagara`. See
EFFECT-SYSTEM.md §8.]

### B. An outer constructor

```cagara-fragment
f : expr ?g ?r int
g : expr agg ?r int
```

- Pro: `expr` has a single meaning.
- Con: `_+_` would have to accept both forms, which needs subtyping or
  overloading.

### C. Explicit kind quantification

```cagara-fragment
_+_ : ∀ (g : Phase). expr ?g g ?r int -> expr ?g g ?r int -> expr ?g g ?r int
```

- Pro: **the only explanation of "`_+_` works for both row and agg"**, and it
  matches the implementation's behaviour.
- Con: needs kinds and explicit quantification (the most work).

**Choose C.** Reason: it requires no change to what users write (`expr ?r int` is
still writable, with `g` quantified by default); it only makes `g` a real type
variable rather than an implicit unification variable.

**Implementation path**:
1. add `Kind::Phase` and the kind check (low risk, only adds a check)
2. interpret the surface `expr ?r a` as `expr ?g ?r a`, where `?g` is a fresh
   kinded variable
3. the phase variable takes part in unification, but **is quantified in the
   signature** (no longer decided by the context)

Step 3 is the key one: today `conv`'s `phase` argument comes from the caller;
change it so that **every `expr` annotation carries its own binding**.

---

## 8. To do

1. the termination measure for `solve` (§5.4)
2. which program behaviours change once the overload partial order replaces
   scoring (§6.1)
3. a proof that row polymorphism `??r` is equivalent to standard
   row-polymorphism (audit §5)
4. align this file with the laws chapter of `CORE-CALCULUS.md`

---

## 9. The first implementation correction: `const` has no substance

### The current state (measured)

Calculus §1.1 says `const` is a resident of kind `Phase`, written `con("const")`.
**In the implementation that is not so.**

`grep '"const"' crates/cagara-hir/src/check/` has exactly one hit
(`infer.rs:2958`), inside `is_row_free`:

```rust
matches!(self.resolve(&ea[0]),
         Ty::Con("row", _) | Ty::Con("const", _) | Ty::Var(_))
```

And `con("const")` **is never constructed**. What really represents "constant" is
the **`None`** returned by `value_phase` (`infer.rs:2978`):

```rust
fn value_phase(&self, t: &Ty) -> Option<Ty> {
    match self.resolve(t) {
        Ty::Con("expr", ea) => Some(ea[0].clone()),   // has a phase
        Ty::Con("agg", _)   => Some(con("agg")),
        Ty::Con("win", _)   => Some(con("win")),
        _ => None,                                     // ← constants go here
    }
}
```

The comment says it plainly: *"A constant has none, which is why `None` here is
fine: constants are allowed at every place."*

### Choosing between two representations

**Representation A (what the implementation does now)**: `const` is `None`,
meaning "no phase".

- Pro: `mix` need not handle `const`, because `pure` values take no part in the
  phase check.
- Con: `Phase` is not a complete kind — it has only 3 residents, and the fourth is
  represented by `Option`'s `None`. **Then neither "6 kinds" in calculus §1.1 nor
  "`const` is the unit" in §3 holds**.

**Representation B (what the calculus argues for)**: `const` is `con("const")`,
standing alongside the other three.

- Pro: `Phase` is a complete 4-element kind, and the algebraic properties of `mix`
  (§3.1) really hold.
- Con: every `None` branch of `value_phase` must become
  `Some(con("const"))`, and `place`/`nested`/`mix` all have to handle it.

### Why this matters

The propositions of calculus §3.1 (`const` is the unit, `(Phase, mix)` is a
commutative semigroup) have **no object at all** under representation A — `const`
does not exist, so it makes no sense to ask whether it is the unit.

A paper cannot state properties of a resident that does not exist. Therefore:

> **To keep the theorems of calculus §3, representation B must be adopted.**

### Implementation steps (low risk)

1. change `value_phase`'s `_ => None` into `_ => Some(con("const"))`
2. `mix` already has `(Const, p) | (p, Const) => Ok(p)` (`rules.rs:98`), so the
   algebraic part needs no change
3. in `place`, every special case for `None` becomes a special case for
   `con("const")`
4. run the full test suite and confirm no behaviour changes

Step 4 is the key one — if the tests are all green, this was a change of
representation, not of semantics.

---

## 10. Attempt and rollback: kind enforcement for `expr`

### The attempt

Add kind checks to `expr`'s two visible arguments:

```rust
let r = self.conv_with_kind(&args[0], phase, names, Kind::Row)?;
let a = self.conv_with_kind(&args[1], phase, names, Kind::Type)?;
```

Expectation: forms like `expr ?r (list int)` — a row in the value position —
would be rejected.

### The result: **a regression, rolled back**

Two failures, both showing that `conv_with_kind` is not a strict version of
`conv`:

1. **`??r` lost its poly semantics.** `conv_with_kind` had no branch for
   `TypeExpr::App { poly }` (only `conv` has one), so `??r` went through
   `rigid_with_kind` and was downgraded from `Ty::Poly` to an ordinary rigid row.
   The test `a_polymorphic_row_parameter_is_fresh_at_each_use` caught it.

2. **Bare type variables were accepted again.** `rigid_with_kind` accepts any
   name, so `expr r int` (the old style, without the `?` sigil) went from
   **rejected** to **accepted**. The "old signature" example at
   `docs/research/DESIGN-REVIEW.md:5` suddenly compiled, and the `docs_are_true`
   test caught it.

### Conclusion

`conv_with_kind` is equivalent to `conv` only for `Kind::KeyMap`; for the other
kinds it is a **looser** path, because it bypasses `conv`'s `?` sigil check and its
`poly` handling.

**To add kind enforcement, `conv_with_kind` must first handle `poly` and the sigil
rules completely**, otherwise:
- poly is silently downgraded (soundness degrades)
- old-style bare variables come back (the language rules are loosened)

### What was kept

- the `Kind::Phase` variant (`ty.rs`)
- `kind_of`'s classification of the four phase constants (`reduce.rs`)
- two fixes to FRAGMENTS (these were wrong already, unrelated to this work)

These are pure additions; 854 tests pass.

### Follow-up: done in the right order (commit `36e2d7f`)

Steps 1 and 2 are both done; step 3 remains:

1. ✅ `conv_with_kind` now handles `??r` first, like `conv` (building a `Ty::Poly`
   and registering it), then `?a` (`rigid_with_kind`), then requires a known
   constructor.
2. ✅ `expr`'s two visible arguments are kind-checked: `Kind::Row` in the row
   position, `Kind::Type` in the value position. `expr ?r (list int)` is now
   rejected instead of turning into broken SQL.
3. ⬜ making `expr`'s phase explicit.

Step 1 incidentally turned up an omission: the test
`aggregate_nullability_is_explicit` wrote `expr ?r (maybe a)` — bare `a`. `conv`
had long rejected bare names (the comment says "type names are closed", because
the old "a single lower-case letter is a variable" rule turned both
`amount = decimal` and plain typos into implicit variables), and `maybe`'s
argument was the last position where a bare name could still slip through.

**Lesson**: `conv` and `conv_with_kind` are two parallel implementations, and the
second covered only one kind, `KeyMap`. Any change that "adds a check to the second
one" loosens things elsewhere because of its gaps — so filling the gaps must come
**before** adding checks.

---

## 11. Correction: `expr`'s phase **already is** option C

Audit §2 says "`expr ?r a` becomes `expr g ?r a` internally, with `g` inherited
from the context". This round's measurements show that claim is **half wrong**.

### The actual rule (`infer.rs:820-843`, confirmed by measurement)

The phase is not decided by the call site; it is **decided by the shape of the
signature itself**:

```rust
let phase = match res {
    // the return type is `agg (...)` or `win (...)` → the inner expr ?g is row phase
    TypeExpr::App { head, .. } if head == "agg" || head == "win" => con("row"),
    _ => match wrapped.as_slice() {
        []          => self.fresh(),          // ← bare `expr` → a polymorphic variable
        ["agg"]     => con("agg"),            // ← the arguments contain `agg (...)`
        ["win"]     => con("win"),
        _ => return Err(clash(Agg, Win)),
    },
};
```

`wrapped` is the set of `agg`/`win` wrappers collected by scanning the signature's
arguments.

### Three measurements

| Signature | phase | Behaviour |
|---|---|---|
| `expr ?r int -> expr ?r int` | **fresh variable** | **usable** in both row and agg positions |
| `expr agg expr ?r int -> ...` | `agg` | agg only; using it in a row reports "aggregates cannot mix" |
| both `agg` and `win` arguments | — | an error (`Agg ⊔ Win` is undefined in `mix`) |

### Why this is option C

The phase in `expr ?r int` is a fresh variable, and `generalize_with`
(`infer.rs:1623`) **quantifies it into the scheme**; each use site instantiates it
to a fresh variable, which is then unified by the position of use.

This is exactly the HM implementation form of `∀ (g : Phase). expr g ?r int` —
**the standard treatment of a polymorphic variable**. The comment on
`scheme_result_expr` (`ty.rs:610`) confirms it too:

> A variable phase in a polymorphic signature: the call site's own phase is what
> matters and it is not knowable here

### Conclusion: the syntax does not need to change

- option A (writing `expr row ?r` out in full on the surface) is unnecessary: a
  phase variable can already express polymorphism
- option B (an outer constructor) is already in use: `expr agg expr ?r ...` has
  exactly this shape, and it **decides** the phase
- option C **is already the status quo**

**So the audit's §7 item 2, "an implementation defect", is a wrong judgement** and
should be downgraded to "a documentation gap": users cannot see that the shape
`expr agg expr ...` pins the phase, but that is only a missing explanation, not an
inconsistent type system.

### What really remains

1. `scheme_result_expr` reports `Phase::Row` for any "variable phase"
   (`ty.rs:620`), with the comment "report row phase, which is the one every
   context accepts". This is an **approximation**: a caller that needs agg cannot
   read that out of the scheme.
2. Users cannot **explicitly** require a phase (e.g. "this helper only accepts agg
   arguments"); the only route is the indirect shape `expr agg expr ...`.
3. `expr agg ?r` does not exist syntactically (`expr` takes only 2 type
   arguments), so of the three options in §8.1, the **syntactic forms** of A and C
   do not exist.

**If the paper wants explicit phases, new syntax is needed**; but that is not a
bug fix, it is a feature.

---

## 12. The formal structure of constraint solving (corresponding to `solve`/`step`)

Audit §5 calls this "the most publishable part". This section writes the
implementation's loop in an arguable form.

### 12.1 The solving loop (`infer.rs:3768`)

```rust
loop {
    let mut progress = false;
    let mut keep = Vec::new();
    for (c, sp) in take(&mut self.pending) {
        match self.step(&c, sp) {
            Ok(true)  => progress = true,      // solved, discard
            Ok(false) => keep.push((c, sp)),   // not ready, keep
            Err(msg)  => return Err(...),      // failure
        }
    }
    keep.append(&mut self.pending);   // step may produce new constraints
    self.pending = keep;
    if !progress { return Ok(()) }    // fixed point
}
```

Formalised:

```
C₀ = the initial constraint set
C_{n+1} = { c ∈ C_n | step(c) = Wait } ∪ { new constraints | step(c) = Solved }
Termination condition: C_{n+1} = C_n
```

**Key property**: `progress = false` means no constraint was solved in this pass.
If `C ≠ ∅` at that point, solving **returns success** (leaving the unsolved
constraints to a later stage) rather than reporting an error — this is the core of
deferred constraints: `Cons::Overload` may need more information, and if it cannot
get it, it is left to the caller.

### 12.2 The three-valued result of `step`

| Result | Meaning | Effect on the constraint set |
|---|---|---|
| `Ok(true)` | solved | removed |
| `Ok(false)` | not ready | kept |
| `Err` | failure | the whole thing fails |

The 13 `step_*` functions (`infer.rs:3813-3826`) return one of these three values.

[Superseded: there are 12 `step_*` functions now — `step_merge` was removed along
with `Cons::Merge`. See EFFECT-SYSTEM.md §6.2.]

### 12.3 The conditions for a termination argument

**Proposition**: if every `step` satisfies the two conditions below, solving
terminates.

1. **Finiteness**: the constraints `step` produces are bounded by some function of
   the number of rows/fields that can occur in a signature.
2. **Monotonicity**: `step` acts only on terms that are already "more
   determined" — that is, it does not turn one constraint
   into a structurally larger constraint of the same kind.

**These two cannot be read off the code directly**; each `step_*` has to be
verified individually. This is work the paper must do, and it is also where I do
not know whether they hold — **if one of them fails, solving may not terminate**.

The audit did not measure this. It is what the next round should measure:

> Construct a program that triggers "a constraint repeatedly generating
> constraints of the same kind" and see whether solving loops.

The known suspicious point: `step_overload` pushes the candidate's constraints
when it resolves an overload (the comment in `solve` says "Resolving an overload
may have added the candidate's constraints"). If those constraints produce another
overload, a loop is theoretically possible — whether the signature size or the
finiteness of the candidates blocks it in practice needs measuring.

### 12.4 What the paper can claim

**What can be claimed now**:

- solving is a **fixed-point iteration**, and each iteration either solves at least
  one constraint or terminates.
- the structure is **standard**: it is equivalent to an instance of constraint
  handling rules.

**What cannot be claimed yet**:

- termination (needs the two conditions of §12.3)
- completeness (whether there are constraints that have a solution but cannot be
  solved)
- the relation to HM's principal types (do deferred constraints break the
  uniqueness of the "most general type"?)

These three are the paper's **open questions** and should be listed honestly
rather than avoided.

### 12.5 Termination: measured evidence (this round)

Construct `n` nested levels of `+` (each level produces one `Cons::Overload`) and
measure the solving time:

| Levels | Time |
|---|---|
| 10 | 21 ms |
| 20 | 31 ms |
| 40 | 69 ms |
| 60 | 132 ms |

**Linear growth**: 6× the input → 6.3× the time. No sign of constraints being
generated repeatedly.

100 levels cannot be tested, but that is not the solver's problem — the parser
rejects it first: `this operator chain is more than 128 links long`.

**Conclusion**: within the measurable range (≤60 overloads, limited by the parser's
128-link cap), solving time is linear in the number of constraints, which
**supports** the finiteness assumption of §12.3 but **does not constitute a
proof**:

- only one kind of constraint, `Cons::Overload`, was measured
- only chain-shaped structures were measured, not nesting of `Merge`/`MapValue`
- linear ≠ terminating (although linear growth strongly suggests a measure exists)

**The paper should write**: give the measure (the sum of the candidate-set sizes
plus the number of pending constraints), and prove that every `step_*` makes the
measure strictly decrease or keeps it constant without generating constraints of
the same kind. The measured data serves as corroboration.

---

## 13. The formal semantics of `??r` (divergence list, item 5)

### 13.1 The problem it solves

If a helper's parameter is `expr ?r string`, then `?r` is **one** row: every use of
it shares the same row. When this parameter is fed into both sides of a join, the
two sides have different rows, and unification fails.

`??r` says "each use instantiates its own row", so the same parameter can be used
at different rows.

**Measured** (the shape at `crates/cagara-hir/src/check/tests.rs:4712`):

```cagara-fragment
q = (p : expr ?g ??r string) =>
  (x & where (.pt_dt == p))
  & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)
```

| Annotation | Result |
|---|---|
| `??r` | passes: `p` is read once at `x`'s row and once at `y`'s row |
| `?r` | fails: one row cannot be both `x`'s row and `y`'s row |

### 13.2 How it is implemented (`ty.rs:15-27`, `infer.rs:1492`)

```rust
Ty::Poly(u32, String)   // ??r
```

- **never unified** (`unify` has no rule for it)
- at each use site `freshen_poly` replaces it with a new variable from
  `fresh_with(false, true, Kind::Row)`
- the same name in one annotation means the same variable (`names` isolates the
  namespace with the `"??r"` prefix)

### 13.3 Correspondence with standard row-polymorphism

The standard approach is ∀-elimination:

```
∀r. τ  ⟹  τ[r := ρ]  (ρ is arbitrary; each instantiation is independent)
```

`??r` implements its HM variant:

```
??r  ⟹  a fresh variable ρ_i  (the i-th use)
```

**The difference**: standard ∀ allows the instance to be given explicitly
(`f @Row`); `??r` relies on inference alone.

### 13.4 A limitation that must be recorded: `??r` cannot appear in result position

Measured:

```cagara-fragment
f : expr ?g ??r int -> expr ?g ?r int = x => x
-- error: expected ?r, found ??r
```

Because the returned `x` carries the parameter's `??r`, while the result position
wants `?r` — **the two are never unified**.

**So `??r` is for parameters only**, and the return type cannot refer to it again.
This is an implementation limitation, and the paper should put it as:

> `??r` is meaningful only in negative position (parameters); in positive position
> it unifies with no type at all.

### 13.5 The relation to §2

`??r` (row polymorphism) and `expr`'s phase polymorphism (§11) are **two
independent dimensions of polymorphism**:

| | Mechanism | Where it is quantified |
|---|---|---|
| row | `Ty::Poly` + `freshen_poly` | parameters |
| phase | a fresh variable + `generalize_with` | anywhere |

Phase goes through standard HM quantification (it can be collected into `gens` by
`generalize_with`), whereas `??r` does not — it is "a marker written in an
annotation and refreshed at the use site". **These are two mechanisms, and the
paper needs to describe them separately.**

---

## 14. Overload selection: the status quo, whether it can be formalised, and alternatives

### 14.1 The three-layer structure of the status quo (`overload.rs:85-260`)

**The first layer, `fitting`**: try to unify, keep what unifies. This is
**exact** — `fits` does a trial unify and then rolls back, with no heuristic.

**The second layer, `prefer`**: when there is more than one candidate, score them
and the highest wins.

**The third layer (the key one)**: `winners.len() == 1` is **not enough**. It also
needs `ranked_on_resolved_arguments` to be true — that is, **all the argument types
taking part in the comparison are resolved**. Otherwise the whole decision is
**deferred**, leaving the constraint to the arbitration stage
(`arbitrate_pending`).

### 14.2 The scoring table (exported in full)

`param_score(cand, arg)`:

| Candidate parameter | Actual argument | Score |
|---|---|---|
| `expr ?r T` | `expr ?r T'` | `4 + value_score(T, T')` |
| `expr ?r _` | `Var` | 1 |
| `maybe _` | `Var` | −1 |
| `expr ?r _` | `Con _` | −4 |
| `expr ?r _` | anything else | −3 |
| `Con _` | `expr ?r _` | −2 |
| `Con _` | `Var` | 0 |
| anything else | | 0 |

`value_score(cand, arg)` (compares the value types inside `expr`):

| cand maybe | arg maybe | cand var | arg var | Score |
|---|---|---|---|---|
| – | – | true | true | 1 |
| – | true | true | – | 0 |
| – | false | true | – | 2 |
| true | – | false | true | −1 |
| false | – | false | true | 3 |
| c == a | | | | 3 |
| otherwise | | | | −3 |

### 14.3 This scoring scheme is **not** an arbitrary heuristic

My earlier judgement (audit §10) was too harsh. Three pieces of evidence:

1. **It applies only when the types are resolved** (§14.1, third layer). When they
   are not, it defers rather than guessing.
2. **Equal scores mean ambiguity** (`winners.len() > 1` → `ambiguous use`); it
   never silently picks one because of "declaration order".
3. The purpose of every entry can be read off: an `expr` parameter with an `expr`
   argument (+4) — a row expression wants a row-indexed parameter; a `maybe`
   candidate with an unknown argument (−1) — the language defaults to non-null.

**So it is a heuristic that "stays neutral when information is lacking and leans
towards the syntactic default when information is sufficient", not a scoring
device without principles.**

### 14.4 Can it be replaced by a declarative partial order?

**The candidate proposal**: define a specificity partial order

```
expr ?g ?r T   ≺  expr ?g ?r (maybe T)        non-null is more specific
Con T        ≺  expr ?g ?r T                a value is more specific than an expression
expr ?g ?r T    ≺  expr ?g ?r T'   if T ≺ T'
```

Rule: if exactly one candidate is strictly most specific, choose it; otherwise it
is ambiguous.

**Analysis of equivalence with the status quo**:

| Situation | Status quo | Partial-order proposal | Agree? |
|---|---|---|---|
| `expr` vs `Con` candidate, the argument is an `expr` | `expr` wins (4 vs −4) | `Con ≺ expr`, so `expr` wins | ✅ |
| `expr` vs `Con` candidate, the argument is a literal | `Con` wins (0 vs −3) | the same | ✅ |
| `maybe T` vs `T` candidate, the argument is resolved to `maybe` | `maybe` wins (3 vs −3) | `T ≺ maybe T`, so `maybe` wins | ✅ |
| `maybe T` vs `T` candidate, the argument is unresolved | **deferred** | the partial order cannot decide either | ✅ both defer |
| two incomparable candidates | the scores may be equal → ambiguous | ambiguous | ✅ |

**Conclusion: in the resolved case, score ranking and the partial order agree.**
Because every row of the score table is a quantitative form of "the more specific
candidate scores higher", and the **absolute differences** in score (4/−4, 3/−3) do
not affect the winner, only the comparison with a third candidate — and those
comparisons preserve order too.

**On transitivity — my earlier worry was wrong.** For a **fixed argument**,
`match_score` computes a **scalar** for each candidate (the scores for the
individual positions added up), and comparisons between scalars are necessarily
transitive. Summing over several parameters does not introduce intransitivity:
`A = (expr, Con)` and `B = (Con, expr)` on `(expr, expr)` score
`4 + (−2) = 2` and `(−2) + 4 = 2` respectively — **equal** — so the result is
ambiguity rather than a silent choice.

So scoring and the partial order give the same winners in the **resolved** case;
the only difference is that the partial order can explain *why* (more specific),
while the score only gives a number.

**Conclusion: there is no need to replace scoring with a partial order.** What is
needed is to **record** the intuition behind each score, which §14.3 has already
done. What is really missing is a precise version of the "resolved" criterion
(§14.5).

### 14.5 What the paper should write

**Can be claimed**:
- `fitting` is exact (trial unification)
- ambiguity is well defined (equal scores → an error, not a silent choice)
- it defers when unresolved, and does not guess

**Should be admitted**:
- the scoring is **integer addition** and may be non-transitive; the partial-order
  version is more rigorous but equivalence has not been measured
- the definition of "resolved" (`any_resolved_argument`) is an approximation — it
  checks whether the value type is a variable, which is not a real criterion of
  informational sufficiency

**Open questions (revised after the sixth round of measurements)**:

- There is **no need** to switch to a partial order: transitivity holds (§14.4),
  and every scoring entry can be explained.
- Making the "resolved" criterion precise is still a real problem:
  `any_resolved_argument` (`overload.rs:187`) checks whether the `expr` value type
  is a `Var`, but the right criterion for "information is sufficient" should be
  "whether the constraint set after unification already separates the candidates".
- These measurements turned up no wrong acceptance caused by it: `coalesce 0 .a`
  (value resolved) decides correctly; the rejection of the nested
  `coalesce 0 (coalesce 0 .a)` comes from the inner call returning `int` rather
  than `maybe`, which is correct behaviour and unrelated to that criterion.

---

## 15. The complete rules of `coerce` (correcting the audit's "4")

Audit §4 says there are four implicit conversions. **There are actually 11**
(`infer.rs:2705`, read one by one). The reason for the underestimate is that I
only grepped the arms beginning with `Ty::Con` at the time, and missed
`Row`/`Empty`/`list` and the fallback arm at the end.

### 15.1 The complete list

Notation: `a` is the argument type and `e` is the expected type, both after
`resolve`.

| # | Rule | Precondition | Effect |
|---|---|---|---|
| 1 | `Row r ⟹ record_expr` | `record_expr` has 4 slots | unify `a` into the field slot `ea[2]` |
| 2 | `record_expr ⟹ expr` | 4/3 slots each | unify phase, row and output row separately |
| 3 | scalar `s` ⟹ `expr` | `s ∈ SCALARS`, no parameters | `lift(s, ea[2])` |
| 4 | scalar `s` ⟹ scalar `e` | `s ∈ SCALARS`, no parameters | `lift(s, e)` |
| 5 | `list x` ⟹ `expr` | `ea.len()==3` | unify `ea[2]` with `list x` |
| 6 | `expr` ⟹ scalar | **row-free** and the target is a scalar | unify the value slot with the target |
| 7 | `expr (maybe bool)` ⟹ `expr bool` | the expected-side row is `join` | unify only phase and row, **not the value** |
| 8 | `expr` ⟹ `sortkey` | — | error: a sort key must state a direction |
| 9 | `Row` ⟹ `winspec` | — | convert to `winspec` |
| 10 | `list x` ⟹ `list y` | — | recurse `coerce(x, y)` |
| 11 | fallback | — | check for a nullability conflict first, then `unify` |

### 15.2 Each one written as a subsumption rule

```
──────────────────────────────────── (1) RowToRecord
Γ ⊢ r : Row     record_expr ?g g r' fields out
Γ ⊢ r : record_expr  ⟹  r' = r

──────────────────────────────────── (2) RecordToExpr
Γ ⊢ x : record_expr ?g g r fields out
Γ ⊢ x : expr ?g g r out

──────────────────────────────────── (3) ScalarToExpr
s ∈ SCALARS
Γ ⊢ v : s   ⟹   Γ ⊢ v : expr ?g g r s

──────────────────────────────────── (4) ScalarToScalar
s ∈ SCALARS    Γ ⊢ v : s
Γ ⊢ v : t   ⟹   s ≤ t (defined by lift)

──────────────────────────────────── (5) ListToExpr
Γ ⊢ xs : list a
Γ ⊢ xs : expr ?g g r (list a)

──────────────────────────────────── (6) RowFreeExprToScalar
Γ ⊢ e : expr ?g g r a    r is a free variable (reads no row)
Γ ⊢ e : a            (discard the expr wrapper)

──────────────────────────────────── (7) JoinPredicateNullable
Γ ⊢ p : expr ?g row r (maybe bool)     r = join r₁ r₂
Γ ⊢ p : expr ?g row r bool             (value unchanged, see 15.3)

──────────────────────────────────── (10) ListMap
Γ ⊢ xs : list a    a ⟹ b
Γ ⊢ xs : list b
```

Rules 8/9 are entry points for phase constraints, not subsumption in the usual
sense.

### 15.3 The only suspected unsoundness: rule 6

Rule 6 says: **a row-free `expr` can be used as the value inside it**.

```
Γ ⊢ e : expr ?g g r a     r free
────────────────────────────
Γ ⊢ e : a
```

**This is not standard subsumption** — it discards the `expr` wrapper, and
therefore discards the fact that "this is an expression". Why is it justified?
Because `r` being free means this expression **reads no row**, so it degenerates
to a constant, and `expr g r a` and `a` are semantically equivalent.

**Measured** (the comment at `infer.rs:2755` says the same):

```cagara-fragment
-- the type of `year currentDate` is `expr ?g ?r int`, with r unconstrained
n : expr ?g ?r int = year currentDate
```

**The paper must argue** that the test for `r` being free (`is_row_free`) is
conservative — it fires only when `r` is an unbound variable, so it never
misjudges a genuinely row-reading expression as a constant.

### 15.4 Rule 7 is a "deliberate concession of the type system"

```
Γ ⊢ p : expr row (join r₁ r₂) (maybe bool)
────────────────────────────────────────────
Γ ⊢ p : expr ?g row (join r₁ r₂) bool
```

**The value is unchanged; only the type is relaxed**. The reason (a code
comment): SQL's join semantics already say that `NULL = anything` is never true,
so letting `maybe bool` through is **semantically correct**. Without the
relaxation, the second key of a three-table left join could not be written at all
once it became nullable.

The alternative, `?? 0`, generates `COALESCE(key, 0)`, which matches NULL extension
rows to rows whose real key is 0 — **the wrong semantics**. So rule 7 is more
correct than `coalesce`.

**This deserves a section of its own in the paper**: it is not a soundness hole but
the necessary bridge between "SQL's three-valued logic and the type system's
two-valued assumption".

### 15.5 `decimal` is not in `SCALARS` — a real gap

`SCALARS = ["int","float","string","bool","date","timestamp"]` (`reduce.rs:215`),
**not including `decimal`**.

Consequence: `decimal p s` cannot be widened or converted by rules 3/4; it can only
go through the fallback `unify`. Yet `lift` also has
`("int","decimal") => Ok(())` (`infer.rs:2838`), which shows that an integer
literal **can** be used as a decimal.

Measured (on `cagara 0.5.1`):

```cagara-fragment
q  : expr ?g ?r (decimal 18 2) = 1      -- passes (goes through lift's int→decimal)
q2 : expr ?g ?r (decimal 18 2) = 1.5    -- fails
q3 : expr ?g ?r (decimal 18 2) = "1.5"  -- fails
```

And:

```cagara-fragment
t : query { f = float, d = decimal 18 2 } = table "s" "t"
r : expr ?g ?r (decimal 18 2) = f-column   -- fails
```

### 15.6 The exact shape of this gap

The comment on `lift` (`infer.rs:2812`) says plainly:

> `decimal` belongs with `float`: an int is *exactly* representable as a
> decimal, so accepting `2` where `decimal 18 2` is expected is the same
> concession as accepting it where `float` is

But the implementation only has:

```rust
matches!((s, t), ("int", "float" | "decimal") | ("string", "date" | "timestamp"))
```

**`float → decimal` is missing, and a `float` literal cannot reach `decimal`
either.**

This is not "not allowed by design" but **the behaviour the comment describes not
being fully implemented**. The current state of the three paths:

| From | To `decimal` | To `float` |
|---|---|---|
| `int` literal | ✅ | ✅ |
| `float` literal | ❌ | ✅ (reflexive) |
| `float` column | ❌ | ✅ |

**This is the first inconsistency in the audit list that is both real and local.**

### 15.7 This is **design consistency**; only the wording of the comment is off

On closer inspection this gap is not a defect:

**`toDecimal` explicitly supports `float`** (`std.cagara:366`):

```cagara-fragment
toDecimal : expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r float -> expr ?g ?r (decimal ?p ?s)
```

Measured:

```cagara-fragment
q : expr ?g ?r (decimal 18 2) = 1.5                    -- fails
q : expr ?g ?r (decimal 18 2) = toDecimal 18 2 1.5     -- passes
```

So `float → decimal` is **allowed, but must be explicit**. This is the right
design:

| Conversion | Implicit (`lift`) | Explicit (`toDecimal`) | Reason |
|---|---|---|---|
| `int → decimal` | ✅ | ✅ | an integer is **exactly** representable as a decimal |
| `float → decimal` | ❌ | ✅ | converting a float to a decimal **may lose precision** |

`lift` is the implicit widening of **literals** (`infer.rs:2812`; all three call
sites handle literals only), and it tolerates exact conversions only. Requiring
`toDecimal` for a `float` forces the author to face the precision question.

### 15.8 The only thing to change is the comment

The comment on `lift` says:

> `decimal` belongs with `float`: an int is *exactly* representable as a decimal,
> so accepting `2` where `decimal 18 2` is expected is the same concession as
> accepting it where `float` is

**The sentence itself is incomplete**: it explains why `int → decimal` is allowed,
but not why `float → decimal` is not. A reader of the code will think something
was forgotten.

**The correct formulation**:

> `int` widens to `float` and to `decimal` because an integer is exactly
> representable in both. `float` does **not** widen to `decimal`: a binary float
> is not exactly representable in a base-10 type with fixed scale, so that
> conversion is `toDecimal`, where the author states the precision and scale.

This is the only implementation change worth making this round — **change the
comment, not the behaviour**.

---

## 16. Solver termination: the complete proof

§12.3 said termination was an open question. After reading all 13 `step_*`
functions this round, **it holds**.

### 16.1 The key fact: `step_*` generates no constraints

Checked function by function (a script enumerated the bodies of all `step_*`):

```
No step_* generates constraints or recursively calls solve
```

Among the 13 `step_*` functions, **`pending.push` occurs 0 times and
`self.solve()` occurs 0 times**.

All constraint generation happens **during inference**, not during solving:

| Generation point | Location | Stage |
|---|---|---|
| `overload_type` | `overload.rs:395` | inference |
| `prim_type` and its internals | `infer.rs:3385-3670` | inference |
| `cons` generation | `infer.rs:1506/1728/1792/2954` | inference |

### 16.2 The proof

**Proposition**: each iteration of `solve()`'s `loop` either reduces the size of
`pending` or terminates.

**Proof**: suppose there are `k` constraints at the start of round n.

1. The three outcomes of each `step(c)`:
   - `Ok(true)`: `c` is discarded → `k` decreases by 1
   - `Ok(false)`: `c` is kept → `k` is unchanged
   - `Err`: return immediately, terminate
2. By §16.1, `step` **generates no new constraints**, so at the end of the round
   `|pending| ≤ k`, and it equals `k` if and only if **every** constraint returned
   `Ok(false)`.
3. `progress` is set when any `Ok(true)` occurs. If `progress == false`, all
   constraints returned `Ok(false)`, and the loop terminates at the next line,
   `return Ok(())`.
4. If `progress == true`, at least one constraint was solved, so `|pending|`
   strictly decreases by 1.

So each iteration **either strictly reduces `|pending|` or terminates**. Since
`|pending|` is a non-negative integer, the loop runs at most `k₀ + 1` times. ∎

**The measure**: `|pending|` itself.

### 16.3 Why this proof is simpler than expected

In §12.3 I assumed a complicated condition like "every `step` makes the measure
strictly decrease or keeps it constant and generates no constraints of the same
kind". In fact **only one thing is needed**: `step` generates no constraints.

This property is not accidental — it comes from the architecture: constraints are
all generated at once during inference by `prim_type`/`overload_type`, and the
solver only does **elimination**. The solver is a pure *constraint solver*, not
*constraint propagation*.

**This is a design choice worth stressing in the paper**: it makes termination a
lemma rather than an assumption.

### 16.3.1 Confirmed by measurement

Instrumenting just before `solve`'s `keep.append(&mut self.pending)` and counting
the constraints pushed per round, then running the ported `corp_account.cagara`
(which contains several overloads):

```
CAGARA_TRACE_SOLVE=1 cagara check src/corp_account.cagara | grep -c 'step pushed'
0
```

**Not once.** `pending` is always empty during solving.

The misleading comment above `solve` was corrected at the same time:

> Resolving an overload may have added the candidate's constraints.

This sentence **does not hold** — `step_overload` only does `unify` and `record`,
and pushes nothing. The comment now states the real invariant, and explains that
`append` is kept so that if some `step_*` really does push in the future, the queue
can still be drained — at which point the termination argument must be redone.

### 16.4 An honest boundary

The proof covers only the loop in `solve()`. It does **not** cover:

- **the recursion in `check_def`** (forward references are checked inline, and the
  `active` stack detects cycles). Termination there comes from "definitions are
  checked in order" plus "cycles are explicitly rejected".
- **`unify`'s recursion depth limit** (`MAX_UNIFY_DEPTH = 512`). Exceeding it is an
  error, so that is terminating too — but by **rejection**, not by convergence.
- **`normalize`'s budget** (`MAX_DEPTH`/`MAX_WORK`), for the same reason.

All three are "explicit bound + rejection", not "proved convergence". The paper
should distinguish them: the solver **converges**; the other three are **bounded
and rejecting**.
