# Overturned judgements

A record, not part of the definition. Every entry is a judgement the effect
calculus made and later overturned; they live here so `EFFECT-SYSTEM.md` stays a
specification rather than a specification plus an errata list.

**The shared lesson**: a symptom that looks like a defect may be a **correct
check** with **bad wording**.

Judgements this document made and then overturned. They are not part of the
definition, but deleting them would let the same mistakes be repeated.

**The shared lesson**: a symptom that looks like a defect may be a **correct
check** with **bad wording**.

## 11.1 `default_lits` breaks principality — wrong

I claimed `default_lits` gave up principality, with the counterexample
`d : decimal 10 2 = k` (where `k = 1`).

The error was real; the diagnosis was wrong. The cause was the (Drop)
implementation defect (§11.2). Once fixed, the example compiles. `k = 1` prints as
`int` because that is what it defaults to **with no context**, but `Cons::Lit`
travels in the scheme and is re-decided at each use — the same `k` serves `int`,
`float` and `decimal`.

## 11.2 (Drop) needs only the grade condition — wrong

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

## 11.3 `??r` is theoretically redundant — wrong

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

## 11.4 That `infinite type` reported the wrong class — wrong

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

## 11.5 `1 + sum .a` is a message-ordering defect — wrong

I claimed nullability was masking a grade error.

Measured: `sum .a` in a `select` gives the **correct** grade message; `.a + count`
does too; only `1 + sum .a` reports nullability — because `sum` returns
`maybe int`, and `1 + maybe int` **really is** a nullability error. **Two
independent faults, one reported.**

## 11.6 `record_expr` is an implementation detail — wrong

I claimed `record_expr` in class D was "slot coordination" and should disappear.

Wrong. It has **two rows**, and `select`'s input (the field expression record) and
output (the value record) are **different by construction**. Merging the two slots
would make "the field's expression type" and "the result's value type" one type.
It carries real information and should be **promoted**, not removed. See §5.5.1.

**This is the same mistake as 11.2**: treating "I have not yet seen why this is
necessary" as "it is unnecessary".

## 11.7 `Expr` is a graded monad — too strong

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

## 11.8 `&` is a bind — wrong

I called `Query` an indexed monad and `&` sugar for its bind.

`&`'s signature is `?a -> (?a -> ?b) -> ?b = x => f => f x` — **application**. The
discriminator: `1 & (x => x + 1)` is accepted, and a bind requires a `Query` on the
left.

Pipelines compose because "the output schema matches the next stage's input
schema"; no monad is needed.

## 11.9 Higher-order helpers need full rank-2 — wrong

I claimed `both = k => a => b => (k a) & (k b)` needed rank-2.

It is lambda-parameter monomorphism: `k` can have only one type inside the body, so
`a` and `b` must be the same type. rank-1 HM behaving as specified, nothing to do
with rank-2.

## 11.10 The phase can be recovered from a signature's shape — wrong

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

## 11.11 `??` is only meaningful in row positions — wrong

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

---

## Settled requests to the implementation

These were listed in `EFFECT-SYSTEM.md` as "what the theory asks of the
implementation". Each one is now decided, so they are recorded here rather than
kept in the definition.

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
