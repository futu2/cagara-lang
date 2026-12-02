# The Cagara effect calculus

> This document is a **definition**. It states the formal structure of Cagara's
> type system, and then asks whether the implementation is a model of it. The
> division of labour with `TYPE-SYSTEM-SPEC.md`: that one describes **how the
> implementation works**; this one describes **what it should be**. Where the two
> disagree this document wins, and `TYPE-SYSTEM-SPEC.md` §13 lists the divergences.
>
> | Document | Question it answers |
> |---|---|
> | This one | What **is** the type system? |
> | `TYPE-SYSTEM-SPEC.md` | **How** does the implementation realise it? |
> | `CORE-CALCULUS-V2.md` | Why **this** and not something else? (arguments and measurements) |
>
> §11 records the judgements this document **overturned** while being written.
> They are not part of the definition, but deleting them would let the same
> mistakes be made again.

---

## 0. In one sentence

**HM + row polymorphism + one applicative effect index.**

- A **row** is a record type, extended with row polymorphism in the PureScript
  style.
- The **grade** is `Phase`: it says at which stage of a query an expression may be
  used.
- The constraint system is HM's qualified types, not a separate type layer.
- `Expr` is an applicative functor indexed by both a grade and a row; `Query` is
  indexed by a row.
- `&` is **function application** (`x & f = f x`), not a bind (§4.6).

The eleven implicit coercions in `coerce` are **four essentially different things**
sitting in one table (§5). Separated, each finds its place: a functor, a
subeffecting rule, one SQL-semantics bridge, and a group of implementation details.

---

## 1. Kinds

```text
K ::= Type | Row | Phase | KeyMap | ValueMap
```

| Kind | Inhabitants | Role |
|---|---|---|
| `Type` | scalars, `maybe`, `list`, `Expr`, `Query`, functions | values |
| `Row` | `⟨⟩`, `⟨l:T, … \| r⟩`, row variables | sets of columns |
| `Phase` | `const`, `col`, `agg`, `win` | **effect grade** |
| `KeyMap` | `id`, `prefix s`, `suffix s`, `compose f g` | column renaming |
| `ValueMap` | `nullable`, `nonnull` | value wrapping |

`Phase` is a kind rather than a type: it **indexes** `Expr` and cannot appear as a
value. A grade is not a first-class object of this language, in the same way that
there is no `IO` value meaning "I have already run".

---

## 2. Types

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s                  p, s ∈ Nat
       | maybe A | list A
       | Expr g r A                   g : Phase, r : Row
       | Query r                      r : Row
       | A -> B

r, s ::= ⟨⟩
       | ⟨l₁:A₁, …, lₙ:Aₙ | r⟩
       | merge r s                    right-biased union
       | joinOverlay r s              join output: collisions renamed on the right
       | mapValue w r                 w : ValueMap
       | removeKey k r                k : Sym
```

### 2.1 `Expr g r A` has three orthogonal indices

```text
Expr : Phase → Row → Type → Type
```

| Slot | Meaning | What decides it |
|---|---|---|
| `g` | at which stage it is evaluated | where it is used (`select` / `agg` / …) |
| `r` | which row it reads | which columns it refers to |
| `A` | what value it produces | its operation |

**`g` and `r` are orthogonal**: `g` says *when*, `r` says *what it reads*. Merging
them into one index would lose the ability for several expressions in a `select` to
share a row but differ in grade.

**`agg` and `win` are not types**: there is no `Agg A`. An aggregate *is*
`Expr agg r A`.

### 2.2 One spelling for `Expr`

`Expr`'s three indices are all written, in order:

```text
expr  col   ?r                     int      -- a column read
expr  agg   ?r                     (maybe int)  -- a sum
expr  win   ?r                     int      -- a row number
expr  const {}                     int      -- a literal
expr  ?g    ?r                     int      -- a helper: the phase is the caller's
```

There is no second spelling. The phase used to be **implicit** — a signature wrote
`expr ?r a` and the phase was recovered from the signature's shape, with
`agg (expr ?r a)` / `win (expr ?r a)` for the other two. That gave one type two
forms, and the nested form carried the same information as the outer one, so it was
deleted: `agg` and `win` are now **phase literals** that appear only as `expr`'s
first argument.

Two consequences are worth stating because they were the reason the change was
worth making:

* the internal representation was *always* `Con("expr", [phase, row, value])`, so
  the surface no longer says something the representation does not;
* `agg`/`win` take **no arguments**. `agg (int)` is a type error ("takes 0 type
  arguments"), which removes a shape that could be mistaken for an application.

---

## 3. Grade: an effect system

### 3.1 From effects

| grade | Meaning | What it reads |
|---|---|---|
| `const` | reads no row | a literal |
| `col` | reads one row | `.col` |
| `agg` | reads a whole group | `sum .v` |
| `win` | reads one partition | `over … count` |

This is the same notion as "which effects does this computation perform" in an
effect system, except that the effect is a **stage**.

### 3.2 Composition is the union of effects

```text
mix : Phase → Phase → Phase ⇀ Phase
```

**Why is it partial?** Not because it "has not been defined", but because **two
effects cannot occur at once**:

| Not composable | Why |
|---|---|
| `row ⊔ agg` | an aggregate consumes a whole group; a row expression reads one row |
| `agg ⊔ win` | a window computes over rows that **already exist**; the aggregate is still producing them |

Both are **semantic**, not syntactic restrictions. `mix` being partial is not a
defect.

### 3.3 A partial function ⟺ a partial order

**Proposition 3.1**: `mix` is the partial least upper bound of a partial order `≤`.

```
          win
           │
          row        agg
           ╲        ╱
           const
```

`const ≤ row ≤ win`, `const ≤ agg`. **Proof**: check all 16 cells; `const` as unit
gives reflexivity and a bottom; `mix p q = q ∧ mix q p = p` holds only when
`p = q`, giving antisymmetry; associativity is checked cell by cell. ∎

**There is no unique maximum**: `agg` and `win` are both maximal. That is the same
fact as the two undefined joins.

**A common misreading**: `over : winspec ?r -> expr agg expr ?r a -> expr win expr ?r a`
is a **function** that turns an `agg` into a `win`. It is not an edge `agg ≤ win`.
See §10.

### 3.4 Subeffecting is the only grade rule

**(Sub)**: if `g ≤ g'` then `Expr g r A ⟹ Expr g' r A`.

Intuition: an expression that reads no row is legal where one that reads a row is
expected (it simply reads nothing); an expression that reads a row is legal in a
`win` position (a window's partition keys *are* row expressions).

Every question of the form "which grades does this position accept" is an instance:

| Position | `cap` | Accepts |
|---|---|---|
| `where` / keys / join predicates | `col` | `{const, col}` |
| `select` | `win` | `{const, col, win}` |
| `agg` | `agg` | `{const, agg}` |

`col` does not accept `agg` because `agg ≰ col`, not because of another rule. The
eight `place` branches in the old eleven-rule table are the 20 instances of (Sub).

---

## 4. `Expr` is **applicative**, not a monad

### 4.1 Why not a monad

A monad needs

```text
join : Expr g r (Expr g' r A) → Expr (mix g g') r A
```

whose **value slot holds another `Expr`**. Cagara cannot express that. Measured:

```text
q : query { x = expr ?g ?r int } = u & select { x = .a }
-- error: field `x`: type mismatch: expected expr ?g ?r int, found int
```

The value slot of `Expr` holds **scalar values** only (`int`, `float`, `string`,
…, `decimal`). It holds neither `Expr` nor `row`. So `join` has no inhabitant and
the monad laws have nothing to be about.

**An over-strong claim that used to be here, retracted**: an earlier version of
this document called `Expr` a graded monad and used `join`'s grade `mix g g'` as
the formal source of "an aggregate cannot sit in a row expression". That
**conclusion is right** (`mix agg row` is undefined), but it follows from (Sub) and
(App); it does not need `join` to exist. Making an unnecessary structure
foundational is over-formalisation.

### 4.2 The right structure: pointwise composition

`Expr` is an **applicative functor**: each operand may depend on the environment,
but the **shape** of the computation does not depend on the values read. That is
weaker than a monad, and it is exactly enough — arithmetic, comparison, scalar
function calls and projection records are all pointwise.

```text
(App)  op : (A, B) → C
       x : Expr p r A     y : Expr q r B     mix p q is defined
       ─────────────────────────────────────────────────────────
       op(x, y) : Expr (mix p q) r C
```

**The repeated `r` does all the work**: both operands must read **the same** row.
That is not a restriction but the semantics — an expression is evaluated against
one row (§4.5).

`Expr` is a functor over the value index:

```text
map : (A → B) → Expr g r A → Expr g r B
```

`g` and `r` are indices, and a functor cannot change its own indices. So "class A
preserves the grade" is not a theorem; it is the type of `map`.

### 4.3 Three operations must be kept apart

The word "lifting" hides three different things:

| Operation | Example | Rule |
|---|---|---|
| **Introduce a column read** | `.amount` | synthesise an expression with an **open-row requirement**; no implicit lambda is inserted |
| **Embed a literal** | `"paid"` in `.status == "paid"` | where a scalar expression is expected, embed a SQL value at grade `const` |
| **Combine pointwise** | `.price * .quantity` | resolve the scalar operation, share the row, combine the grades |

**Do not** add the fallback "if `f x` fails to type-check, try lifting `f` over
`x`". `upper` takes an `expr`; `sum` consumes an expression and **changes** the
phase; `where` consumes an expression and **builds** a query stage. The three look
alike but mean different things. A fallback would make overload resolution
responsible for discovering which language construct the programmer intended.

### 4.4 `map` preserves the grade — because it is `map`'s type

Class A of `coerce` (`A ⟹ B` gives `Expr g r A ⟹ Expr g r B`) looks like an
independent rule. It is the functor law:

```text
map f (pure a) = pure (f a)
map f (join e)  = join (map (map f) e)
```

`g` is literally the same on both sides, because `map` rewrites only the **value**
position. The value position is the functor's parameter; `g` and `r` are indices,
and **a functor cannot change its own indices**.

So "class A preserves the grade" is not a theorem, it is the type of `map`.

Measured: `toFloat .a` has the same grade as `.a`.

### 4.5 `r` is a Reader environment

The discriminator:

```text
u & select { x = .a + .b }        -- two columns of one query: accepted
u & select { x = .a + v.b }       -- columns of two queries: refused
```

If `r` recorded "which rows were read", the second would compose by union. It does
not, so `r` is a **single environment**: an expression is evaluated against
**exactly one** row. That is the reason both operands in (App) share one `r`.

**But that is as far as it goes**: this is not an ordinary Reader monad — there
`local` can change the environment, and here it cannot.

**`maybe` belongs to the value index, not the environment**: a **missing column**
is a schema error; a **present column containing NULL** is a value. A Reader lift
must never silently choose a null policy.

### 4.6 `&` is application, not a bind

`prelude/core.cagara`:

```text
_&_ : ?a -> (?a -> ?b) -> ?b = x => f => f x
```

**This is not `bind`**, it is application. The discriminator: `&` works for *any*
value, whereas a bind requires a `Query` on the left.

```text
q = 1 & (x => x + 1)              -- accepted; a bind could not do this
```

Pipelines compose because a stage's **output schema matches the next stage's input
schema** — `where`, `select`, and why a projected-away field is unavailable
downstream all follow from that, with no monad needed.

**A claim that used to be here, retracted**: an earlier version called `Query` an
indexed monad and `&` syntactic sugar for its bind. The signature of `&` refutes
the second half.

**The join point still holds** (it just does not need the language of monads):

```text
select : Query r → Expr row r (Row s) → Query s
```

`Expr win` can also be given to `select` (because `row ≤ win`); `Expr agg` cannot
(`agg ≰ row`).

---

## 5. Implicit coercions: four classes

The problem with the original table was not "too many rules" but that **four
things of different kinds were mixed together**.

### 5.1 The classification

| Class | What it is | Rule |
|---|---|---|
| **A** | `Expr` is a functor over values | `A ⟹ B` gives `Expr g r A ⟹ Expr g r B`; likewise `list`/`maybe` |
| **B** | unit and subeffecting | `A ⟹ Expr const r A`; `g ≤ g'`; and the inverse at `const` |
| **C** | the SQL three-valued-logic bridge | `Expr row (join r s) (maybe bool) ⟹ Expr row (join r s) bool` |
| **D** | implementation machinery | `record_expr` slots, `sortkey`, `winspec` |

Eleven rules become four classes. Old rules 3 and 5 are **the same rule**: `list a`
is just a value, so `list a ⟹ Expr g r (list a)` is (Unit) applied to `list`. Old
rule 6 is the inverse of B.

### 5.2 Class A: the functor

`Expr` is a functor over the **value index**, and it preserves the grade (§4.4).
That explains why `1 + 2.5` gets `float`: the numeric types of two `Expr g r`s are
lifted to a common upper bound.

**The boundary**: `Expr`'s parameter is a **value**, so it does not accept a
function (`A -> B` is not a SQL value). That is the boundary of the category, not a
restriction.

### 5.3 Class B: unit, (Sub), and the inverse

```text
──────────────  (Unit)
A ⟹ Expr const r A

g ≤ g'
──────────────────  (Sub)
Expr g r A ⟹ Expr g' r A
```

Together they give "a literal is usable in any position": first (Unit) lifts to
`const`, then (Sub) lifts to an arbitrary grade.

**The inverse rule (Drop)**:

```text
──────────────────────────  (Drop)
Expr g r A ⟹ A     if g ≤ row and r is not yet bound
```

**The condition is not `g = const`, it is "reads no row". Both halves are needed**:

| Case | `g` | `r` | May drop? |
|---|---|---|---|
| `1 + 1` | `const` | unbound | yes |
| `yearOfDate currentDate` | `col` | unbound | yes |
| `.a` | `col` | `{ a = int }` | no — it read a row |
| `sum .v` | `agg` | unbound | no — not a value |

Looking only at `g` would admit `sum .v` (its `g` is `agg`, stopped by the first
half); looking only at `r` would admit `.a` (its `r` is bound, stopped by the
second half).

**The `r` condition is "not yet bound", not "is empty"**: an expression whose `r`
has been bound to a concrete row **read** that row, even if the row happens to be
empty. Measured: `(1 : expr {} int)` cannot be used as `int`, while
`(x : expr ?r int)` can.

**This once failed on one path** (§11.2).

### 5.4 Class C: the SQL three-valued-logic bridge

```text
Expr row (join r s) (maybe bool)
────────────────────────────────
Expr row (join r s) bool
```

**The value does not change; only the type is loosened.** SQL itself says
`NULL = anything` is never true, so the loosening is semantically **correct**;
without it a three-table left join could not be written. The alternative, `?? 0`,
emits `COALESCE(key, 0)`, which matches a NULL-extended row to a real row whose key
is 0 — **wrong semantics**.

This is the only rule where the type system is looser than the underlying logic,
which is why it is a **theorem** rather than a convention.

### 5.5 Class D: implementation machinery, except one

**The test**: would a different implementation still need this? (Unit), (Sub) and
the SQL bridge would.

By that test the four items in D **split into two kinds**, which used to be
conflated:

| Item | Carries type information? | Verdict |
|---|---|---|
| `sortkey`, `winspec` | no, they are syntax entry points | not type rules (but removing them is not worth it) |
| the fallback `unify` | no, it is the default | not a rule |
| `record_expr` | **yes** (two rows) | **it is a type rule**, see below |

#### 5.5.1 `record_expr` carries real information

`record_expr(g, r, fields, out)` has **two rows**:

```text
select : expr ?g ?r (row ?s) -> query ?r -> query ?s
```

`?s` names the **output** row. The argument literal's own type is the **field
expression record**:

```text
u : query { a = int } = table "s" "u"
q = u & select { x = .a }
```

`?s` is `{ x = int }`; the literal `{ x = .a }` has type
`{ x = expr { a = int } int }`.

The two rows **differ**, and that is measurable: writing `select`'s signature as
`row { x = int }` accepts `{ x = .a }`, while writing it as
`row { x = expr … int }` **refuses** it ("expected int, found expr …"). So `?s`
names the output row, not the field record.

The third slot holds the field record itself: it is `fresh_row()` when the
signature is parsed, and `coerce` writes the argument's actual type into it.

**Their relationship is determined, not independent**: `output = strip_expr(fields)`
— strip `expr g r _` from every field. So the fourth slot is **computable** from
the third; it is redundant.

Why keep both? Because the signature `expr ?r (row ?s)` **writes** `?s`, so the
user must be able to name the output row, while the field record is **inferred**
from the argument. Constraints flow in both directions and `coerce` handles each
separately. **Merging them into one slot would make the signature unable to name
its own result.**

---

## 6. Constraints: HM's qualified types

### 6.1 Why HM is not enough

`select { x = .a }`: the output row is decided by the field expressions, and the
field names decide the **labels** of the output row. A type arrow cannot say "the
label is decided by the field name".

### 6.2 The solution

```text
σ ::= ∀a. C a => τ
```

Isomorphic to `show :: Show a => a -> String`. **The key point**: `Scheme` carries
both `τ` and `C`, and instantiation substitutes through both. So a deferred
constraint is not dropped; it is **quantified along with the type**.

There are 12 kinds of `Cons`, each recording something a stage's typing rule needs
to know but inference does not know yet:

```text
C ::= Overload(name, cands, target)   |  Filter(pred, row)
    | Project(fields, in, out)        |  Update(fields, in, out)
    | JoinOn(l, r, pred)              |  Set(kind, l, r)
    | Lit(literal, target)            |  Ascribe(expr, type)
    | Within(fields, row)             |  Omit(row, key)
    | MapValue(mapper, row, out)      |  JoinOut(side)
```

### 6.3 Solving

```text
solve : loop
  for each pending c:  step(c) ∈ {Solved, Wait, Fail}
  no Solved → return (fixed point)
```

**Proposition 6.1**: `solve` terminates.

**Proof**: the measure is `|pending|`. All 12 `step_*` functions push no new
constraints (enumerated over their bodies: `pending.push` occurs 0 times), so each
pass either settles one or returns. ∎

**This proof depends on an architectural decision**: constraints are all generated
during inference and the solver only eliminates them. If a future `step_*` needs to
generate constraints, the proof must be redone.

### 6.4 Principal types

**Proposition 6.2**: qualifiers do not break principality — `generalize` and
`instantiate` act on `τ` and `C` together. This is standard: Wright's coherence
result for qualified types applies.

**Unproven**: globally unique principal types. No counterexample was found, but
Wright's proof was not carried out.

### 6.5 Completeness

**The question**: "does the solver miss solutions" cannot be answered while the
three outcomes are conflated. They are:

| Outcome | Meaning | Is it a failure |
|---|---|---|
| `Solved` | the constraint is settled | — |
| `Wait` | more is needed; it **stays** | **no**: it travels in the scheme and the caller solves it |
| `Fail` | no solution | yes |

So the only completeness claim worth making is:

> **`Fail` is never given where a solution exists.**

**This is checkable**, because it is a property of the **shape of the code**, not
of what the solver computes: each `step_*` may fail only once its operands can no
longer change.

**Checked for all 12**: 8 have an `Err` branch beside a `Wait` exit, and the
remaining 4 (`step_lit`, `step_ascribe`, `step_within`, `step_join_out`) never
fail at all.

| `step_*` | `Err` | `Wait` |
|---|---|---|
| `overload` | 1 | 2 |
| `filter` | 3 | 3 |
| `project` | 6 | 3 |
| `join_on` | 2 | 2 |
| `set` | 1 | 1 |
| `lit` | 0 | 1 |
| `ascribe` | 0 | 0 |
| `within` | 0 | 1 |
| `update` | 5 | 3 |
| `omit` | 1 | 2 |
| `map_value` | 1 | 2 |
| `join_out` | 0 | 2 |

**The point is not the counts, it is the pattern**: the boundary between `Wait`
and `Fail` is exactly §3's "when can a neutral term still reduce" — an unknown
label or an open row means the term can still reduce, so it must wait; only when
both are settled is the judgement final. **The reducer's discipline is itself the
reason the solver is complete**; no separate argument is required.

**Unproven**: "no constraint set has a solution yet fails". A directed search found
no counterexample, but no proof was attempted.

---

## 7. Rows: a closed set of functions on maps

### 7.1 Four functions

A `Row` is a finite representation of `Label ⇀ Type`.

| Function | Meaning | On collision |
|---|---|---|
| `merge r s` | union, the right wins | the left column **disappears** |
| `joinOverlay r s` | union, both kept | the right is renamed `right_<l>` |
| `mapValue w r` | wrap every field | — |
| `removeKey k r` | drop `k` | — |

**Only `joinOverlay` is a join's output.** Neither is commutative:

```text
merge {id=int} {id=string} = {id=string}     -- the right wins
merge {id=string} {id=int} = {id=int}        -- order changes the result
```

`update` wants overwriting; `join` wants to lose no column. Writing `join`'s
signature with `merge` would silently lose a colliding column. `removeKey` is the
one that really is order-independent (for distinct keys).

### 7.2 Neutral terms

```text
Neutral ::= stuck(op, [args])
```

**One shape, not one per operation.** A function applied to the unknown is a
neutral term; once the operands are known it reduces. This is isomorphic to weak
head normal form in the lambda calculus.

### 7.3 Index polymorphism: `??` is about indices, not rows

Standard row polymorphism: `∀r. Query ⟨a | r⟩ -> …`.

**What HM cannot give**: generalisation happens at `let`, not at `λ`.

```text
two = (p : expr ?g ?r date) => (x & where (.d == p)) & leftJoin (y & where (.d == p)) …
-- error: no column `id`                                ← standard HM, correct
two = (p : expr ?g ??r date) => …                          ← accepted
```

`p` is a lambda parameter, and its type is **monomorphic inside the body**: the
first use binds `?r` to `x`'s row, and the second requires `y` to have that same
row. To accept it, the parameter must be **rank-2** quantified:

```text
two : (∀r. expr ?g r date -> …) -> …
```

**`??r` is the hand-written form of that rank-2 quantification**: `Ty::Poly` never
unifies, and each use site replaces it with a fresh variable.

**It only makes the row rank-2**: `(p : expr ??r date)` cannot be used as `date` in
one place and `string` in another. The value type is not quantified.

**The result position is not "missing support", it is meaningless**: `??r`'s
mechanism is "a fresh variable per **use**", and a result position has no use. A
result-position rank-2 would need `∀r. expr r A -> expr r A` — the same variable
round-tripping — which is a different kind of quantification.

**`??` applies to either index.** The mechanism is "a fresh variable per *use*",
which is a statement about **mentions**, not about rows — so a phase has it too:

```text
sum : expr ??g ?r int -> expr agg ?r (maybe int)
```

`??g` means the argument's phase is chosen at each call. `Ty::Poly` carries the
`Kind` it quantifies (`Kind::Row` for `??r`, `Kind::Phase` for `??g`), and
`freshen_poly` gives the fresh variable that kind.

**A marker quantifies only its own index.** `??r` and `??g` are independent, and a
signature that writes a marker on both sides of the arrow is refused, because two
markers never unify with each other:

```text
toF : expr ??g ?r float -> expr ??i ?r (maybe float)   -- `??g` and `??i` cannot unify
```

That is not a gap: it is what the marker *is*. A signature cannot say "take any
phase and return the one you were given" — the same restriction `??r` already has,
and for the same reason (§7.3's note on result positions).

### 7.4 No full rank-2

**Conclusion**: full rank-2 has no payoff in this language. The reason is not that
it is impossible:

1. A rank-2 parameter must hold for **every** instantiation, so the argument may
   not depend on the caller's row. Measured: `f 1.0` is accepted and `f .amt` is
   refused — the latter binds the caller's row. **So `??r`'s real job is "let a
   row-free expression serve several rows"**, which is narrower than its name
   suggests.
2. Applying the same condition to **value** types leaves only `∀a. a -> a` — the
   identity function — because anything else needs a type class, and Cagara has
   none. The identity function has no use in SQL.
3. The cost is high: constraint inference needs level discipline, and
   principality would have to be re-proved.

**The value of a theory includes crossing work out.** If a real use case appears,
design it by condition 1.

---

## 8. Correspondence with the implementation

| Theory | Implementation | Agrees? |
|---|---|---|
| §1 kinds | `Kind` + `kind_of` | ✅ |
| §2 three slots | `Ty::Con("expr", [g,r,a])` | ✅ |
| §3.1 `mix` | `Phase::join` | ✅ |
| §3.3 partial order | `Phase::is_below` | ✅ |
| §3.4 (Sub) | `Place::cap` + `place` | ✅ |
| §4 applicative | no explicit `join` | ✅ none needed |
| §5.2 functor | `coerce_value` | ✅ grouped |
| §5.3 (Drop) | `coerce_value` + `is_row_free` | ✅ grouped |
| §5.4 SQL bridge | `coerce_sql_bridge` | ✅ |
| §5.5 class D | `coerce_record_slot`, `coerce_stage_entry` | ⚠ not type rules |
| §5.5.1 two rows | `record_expr` four slots | ✅ carries real information |
| §6.3 termination | has a proof | ✅ |
| §6.4 principal types | unproven | ⚠ |
| §6.5 completeness | invariant checked | ⚠ unproven |

---

## 9. What the theory asks of the implementation

1. ~~**§4's graded monad should be explicit.**~~ — **withdrawn** (§11.7):
   `Expr`'s `join` has no inhabitant; it is not a monad.
2. ~~**§5's eleven rules should be regrouped as A/B/C/D.**~~ — **done**. `coerce`
   is now a dispatch over four functions:

   | Function | Class | Contents |
   |---|---|---|
   | `coerce_record_slot` | D | `record_expr` slots (must run first) |
   | `coerce_value` | A, B | the functor, unit, (Drop) |
   | `coerce_sql_bridge` | C | SQL three-valued logic |
   | `coerce_stage_entry` | D | `sortkey`, `winspec` |

   The order is still part of the rule, but it is now **four named calls**, so a
   reader need not infer priority from match-arm order.
3. ~~**§5.5's class D should disappear.**~~ — **true only for
   `sortkey`/`winspec`**. `record_expr` carries two **different** rows, which is
   information `select`'s type already had. It should be **promoted**, not removed.

---

## 10. Open questions

1. **§6.4 globally unique principal types**: unproven. Needs Wright coherence or a
   qualified-type entailment argument.
2. **§6.5 the other half of completeness**: "no constraint set has a solution yet
   fails" is unproven.
3. **Should §1's `KeyMap` merge into `ValueMap`?** Both are "column-wise
   transformations of a row"; they differ only in whether they act on **names** or
   **types**. Merging would remove a kind, but would make `mapValue` and `prefix`
   share a type while their semantics differ (one changes types, one changes
   names). **Leaning towards not merging**, but it has not been argued.

---

## 11. Overturned judgements

Judgements this document made and then overturned. They are not part of the
definition, but deleting them would let the same mistakes be repeated.

**The shared lesson**: a symptom that looks like a defect may be a **correct
check** with **bad wording**.

### 11.1 `default_lits` breaks principality — wrong

I claimed `default_lits` gave up principality, with the counterexample
`d : decimal 10 2 = k` (where `k = 1`).

The error was real; the diagnosis was wrong. The cause was the (Drop)
implementation defect (§11.2). Once fixed, the example compiles. `k = 1` prints as
`int` because that is what it defaults to **with no context**, but `Cons::Lit`
travels in the scheme and is re-decided at each use — the same `k` serves `int`,
`float` and `decimal`.

### 11.2 (Drop) needs only the grade condition — wrong

I claimed `is_row_free` accepting `col` was a defect, since `col` means a row was
read.

Measurement refuted it: `f (count)` and `f (rowNumber)` are both **refused** —
their rows are free, but they are not constants. The grade half is what stops them.
**Both halves are needed.**

**A real hole found along the way**: (Drop) has **two** erasure paths, and only
one checked the condition.

| Path | Who decides the type | Then |
|---|---|---|
| `coerce` (argument to parameter) | the context | ✅ checked |
| **an ascription** `(e : ty)` | the annotation itself | ❌ **not checked** |

```text
u : query { a = int } = table "s" "u"
g = (x : expr ?g { a = int } int) => (x : int)
main : query { v = int } = u & select { v = g .a }
-- the type says v = int, the SQL still reads a:
SELECT a AS v FROM s.u;
```

**The value depended on a row and the type said it did not** — a soundness hole.
Fixed, with two ways out (ascribe to `expr ?r t`, or write a `select` field).

The ordinary `(.a : int)` inside a `select` is **unaffected**: there the ascription
takes the *checked* path, returns the expected type, and the result keeps its
`expr` shape, so nothing is erased. **The common spelling is the legal one, which
is why the hole survived.**

### 11.3 `??r` is theoretically redundant — wrong

I claimed standard row polymorphism could replace `??r`, and that it was only an
implementation lag.

The mistake was treating **HM's lambda-parameter monomorphism** as an
implementation defect. It is a defining property of HM. `??r` is how rank-2 is
implemented (§7.3), not a patch.

**A real hole found along the way**: `??` was once accepted in **value**
positions:

```text
apply2 = (f : ??a -> ??a) => x => f x     -- was accepted
apply2 : (??a -> ??a) -> ?a -> ?b         -- wrong semantics
```

It built a `Poly` whose `kind_of` is `Kind::Row` and then unified it against a
value type. Fixed: the converter now knows whether it is in a row position or a
value position (the same syntax `?r` names a row in one slot and a value in
another, and the text alone cannot tell). Zero effect on the port, which is what
closing a hole no legal program used should look like.

### 11.4 That `infinite type` reported the wrong class — wrong

I claimed `(k a) & (k a)` was an ordinary mismatch and that "infinite type" was
mislabelled.

**It really is an infinite type**: `&` is `?a -> (?a -> ?b) -> ?b`, so the second
`k a` must have type "the first `k a`'s type -> ?b", and `?a` must contain
`?a -> ?b`.

| Form | Result |
|---|---|
| `k => a => k (k a)` | ✅ `(?a -> ?a) -> ?a -> ?a` — same-type round trip |
| `k => a => (k a) & (k a)` | ❌ infinite type |

The class is right. The defect was that the message was unusable: it printed the
equation `(?a -> ?b)`, a variable that appears nowhere in the source. It now says
what the program does:

```text
this expression has no type: … An expression cannot be both a value and a
function of that value — check for a value applied to itself (`g g`), or for
`&`'s second operand (which must be a function, `x & f`) being a value
```

### 11.5 `1 + sum .a` is a message-ordering defect — wrong

I claimed nullability was masking a grade error.

Measured: `sum .a` in a `select` gives the **correct** grade message; `.a + count`
does too; only `1 + sum .a` reports nullability — because `sum` returns
`maybe int`, and `1 + maybe int` **really is** a nullability error. **Two
independent faults, one reported.**

### 11.6 `record_expr` is an implementation detail — wrong

I claimed `record_expr` in class D was "slot coordination" and should disappear.

Wrong. It has **two rows**, and `select`'s input (the field expression record) and
output (the value record) are **different by construction**. Merging the two slots
would make "the field's expression type" and "the result's value type" one type.
It carries real information and should be **promoted**, not removed. See §5.5.1.

**This is the same mistake as 11.2**: treating "I have not yet seen why this is
necessary" as "it is unnecessary".

### 11.7 `Expr` is a graded monad — too strong

I called `Expr` a graded monad and used `join`'s grade `mix g g'` to explain "an
aggregate cannot sit in a row expression".

**The conclusion is right, the structure is wrong.** A monad needs
`join : Expr g r (Expr g' r A) → …`, whose value slot must hold another `Expr`.
Measured: it cannot.

`Expr`'s value slot holds scalars only. So the construction has no inhabitant. The
right structure is **applicative** (§4.2), and "an aggregate cannot sit in a row
expression" follows from `mix agg row` being undefined — no `join` needed.

**Lesson**: making an unnecessary structure foundational is over-formalisation. It
makes the document look more principled while introducing a definition with no
instances.

### 11.8 `&` is a bind — wrong

I called `Query` an indexed monad and `&` sugar for its bind.

`&`'s signature is `?a -> (?a -> ?b) -> ?b = x => f => f x` — **application**. The
discriminator: `1 & (x => x + 1)` is accepted, and a bind requires a `Query` on the
left.

Pipelines compose because "the output schema matches the next stage's input
schema"; no monad is needed.

### 11.9 Higher-order helpers need full rank-2 — wrong

I claimed `both = k => a => b => (k a) & (k b)` needed rank-2.

It is lambda-parameter monomorphism: `k` can have only one type inside the body, so
`a` and `b` must be the same type. rank-1 HM behaving as specified, nothing to do
with rank-2.

### 11.10 The phase can be recovered from a signature's shape — wrong

`expr` took two arguments and the phase was **inferred from the signature**:

```text
where  : expr ?r bool      -> query ?r -> query ?r    -- the signature says `col`
sum    : expr ?r int       -> agg (expr ?r int)       -- the nested form says `agg`
```

This was a mistake on two counts.

**It gave one type two spellings.** The nested `agg (expr ?r a)` and the outer
`expr agg ?r a` denote the same `Con`, so `check::print` had to decide which to
emit and the answer depended on which one the reader had used.

**It made the shape carry information the type already had.** Recovering the phase
from "where does the `expr` appear" is a rule with no independent justification; the
phase is one of three indices and can simply be written.

The change also deleted a whole inference rule from `annotation`. What survived is
`declared_template_kind` reading the phase — and it still accepts the nested form,
so a file written before the change means what it meant.

### 11.11 `??` is only meaningful in row positions — wrong

I wrote this, and the reason given was that `??r`'s mechanism is "a fresh variable
per *use*", which a result position does not have.

**The mechanism is a fact about indices, not about rows.** A phase is an index and
has mentions, so `??g` is the same mode for it:

```text
sum : expr ??g ?r int -> expr agg ?r (maybe int)
```

`Ty::Poly` now carries the `Kind` it quantifies and `freshen_poly` gives the fresh
variable that kind.

**The limit I hit while wiring it is worth recording**, because it is the reason
`??g` did *not* fix the case that prompted it. A marker quantifies **one mention**
and never unifies — with another marker or with anything else — so a signature
cannot say "take any phase and return the one you were given":

```text
toF : expr ??g ?r float -> expr ??h ?r float    -- `??g` and `??h` cannot unify
```

That is the same restriction `??r` already had. The case that prompted the work —
passing an aggregate-phase result to a `?g` helper, `inc (coalesce 0 (sum .age))` —
is therefore **still refused**, and recorded as a known limit in
`check::tests::a_scalar_template_over_an_aggregate_is_an_aggregate` rather than
papered over. Fixing it needs a decision about whether a signature's `?g` is
specialisable by the use site, which is a separate question from `??`.
