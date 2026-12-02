# Type System Research: `ReaderT rowShape`, Sugar-Free Expressions, and Checkability

> Goal: research how Cagara's type system should be designed. The constraints are:
>
> 1. **`.field_name` is implemented by the implicit automatic lift of a Reader/ReaderT
>    rowShape** (i.e. an expression is essentially a reader over a row environment);
> 2. **as little sugar as possible**: no second spelling such as
>    `summarize`/`window`/`select`/`update`, and no bespoke syntax for each SQL operator;
>    express things with type classes, functions, `do`/`fmap`;
> 3. keep pure FP's composability + type correctness (eliminate runtime errors as far as
>    possible).
>
> This document studies **the type system itself** only: the types of `Expr`/`ReaderT`,
> automatic lift, row types, phase grade, the parameter stage, NULL/totality, deep vs
> tagless, and the boundary of "sugar-free". It does not give formal proofs; only typing
> rules, law statements, design trade-offs and open questions.

---

## 0. Conclusions first

1. **`expr r a ≅ ReaderT r ExprM a` is right, but only as a "semantic" view.**
   `.field` = `asks`/`getField`; all operators with **the same result type** (`Num`,
   `Semigroup`, `Monoid`, `IsString`) can lift automatically via `Applicative`/type
   classes; **comparison/boolean operators** (`Eq`, `Ord`, `&&`, `||`, `not`) cannot use
   Haskell's classes directly, because their return type must become `Expr r Bool`, which
   needs **lifted classes** (`LiftEq`/`LiftOrd`/`LiftBool`) or explicit `liftA2`.
2. **ReaderT's semantics is not checkable syntax.**
   If `Expr r a` really is just `r -> a`, the SQL generator cannot see which column
   `.field` is. To generate SQL, `ExprM` must be a **checkable expression algebra**
   (free/initial algebra or tagless final), and `.field` must be a `Field` primitive;
   `ReaderT` is responsible for semantics, not for syntax.
3. **The query layer is better off not being an ordinary `Monad`, but a `Query r s`
   indexed by input/output rows** (indexed monad / relational category):
   `pure = the identity relation`, `>>=` is relational composition, and
   `filter`/`map`/`join` have clear types; an ordinary `Rel r` monad runs into the problem
   at `do`/`pure` of whether "`pure` takes a row value or a row expression".
   [Superseded: this is a design proposal, and it was not adopted. `Query` is not an
   indexed monad in the implementation, and `&` — the stage-pipeline operator — is plain
   function application; see the notes at §3.4 and §4.3. See EFFECT-SYSTEM.md §4.6 and
   §11.8.]
4. **The core of sugar-freedom**: `do`/`>>=`/`fmap`/`pure`, `field`/`HasField`,
   `liftA2`/lifted classes, `groupBy`/`foldMap`/`sortOn`/`take`;
   phases use **type-level grades**; parameters use **two Readers (Param/Row)**;
   `summarize`/`window`/`select/update`/symbolic shorthands all stay out of the core.
5. **Three type-theoretic problems that must be solved**:
   (a) the checkability of Reader (deep vs tagless);
   (b) lifted `Eq/Ord/Bool` and type-class consistency/defaulting;
   (c) inference and ambiguity for row polymorphism + `HasField`.

---

## 1. The ReaderT semantics of `.field`

### 1.1 Types

```cagara-fragment
type Expr (r :: Row) a = ReaderT r ExprM a
-- or: newtype Expr r a = Expr (ReaderT r ExprM a)

ask   :: Expr r r
asks  :: (r -> a) -> Expr r a
local :: (r' -> r) -> Expr r a -> Expr r' a
field :: HasField l r a => Label l -> Expr r a
field = asks (getField @l)
```

- `r` is the **row environment** (rowShape); `a` is the expression's result;
- `.field` is just `field @"name"`, an alias for `asks`/`getField`;
- `Expr` is `ReaderT`, so it automatically has `Functor`/`Applicative`/`Monad`.
- `local`/`reindex` change the row environment (used for re-indexing after
  join/alias/subquery/projection).

### 1.2 Automatic lift: what can and what cannot

**Can lift automatically (result type unchanged):**

```cagara-fragment
instance Num a       => Num (Expr r a)        -- (+) = liftA2 (+), fromInteger = pure . fromInteger
instance Fractional a => Fractional (Expr r a)
instance Semigroup a => Semigroup (Expr r a)  -- (<>) = liftA2 (<>)
instance Monoid a    => Monoid (Expr r a)     -- mempty = pure mempty
instance IsString (Expr r String)             -- fromString = pure . fromString
```

These are direct consequences of `Applicative`: `liftA2`/`pure`; no bespoke syntax is
needed.

**Cannot use Haskell's classes directly (the result type must change):**

```cagara-fragment
-- Haskell's Eq is a -> a -> Bool, and cannot become a -> a -> Expr r Bool
-- so a lifted class is needed:
class LiftEq a where
  (.==) :: Expr r a -> Expr r a -> Expr r Bool
class LiftOrd a where
  (.<), (.<=), (.>), (.>=) :: Expr r a -> Expr r a -> Expr r Bool
class LiftBool where
  (.&&), (.||) :: Expr r Bool -> Expr r Bool -> Expr r Bool
  lnot         :: Expr r Bool -> Expr r Bool
```

Or, without a class, write `liftA2 (==) :: Expr r a -> Expr r a -> Expr r Bool` directly.
**This is the key point of the type system: `Eq`/`Ord`/boolean operations cannot lift
automatically via `Applicative` to "an expression result"; a lifted class/function must be
provided explicitly.**

`ifThenElse`/`case` are similar: their result type is `Expr r a`, but the condition/branches
are expressions; a primitive/class is needed:

```cagara-fragment
ifThenElse :: Expr r Bool -> Expr r a -> Expr r a -> Expr r a
```

**`Maybe` is at the value layer, not at the `ReaderT` layer:**

```cagara-fragment
just, nothing :: a -> Expr r (Maybe a) / Expr r (Maybe a)
coalesce      :: Expr r a -> Expr r (Maybe a) -> Expr r a
isNull        :: Expr r (Maybe a) -> Expr r Bool
```

Do not stack `MaybeT` on top of `ReaderT` (that would make the whole expression possibly
fail); SQL NULL is a `Maybe` **per value**, not a failure of expression evaluation.

### 1.3 The type theory of ReaderT

- `ReaderT r m` is a **monad transformer**; `MonadReader r (ReaderT r m)`;
- `Reader r a = ReaderT r Identity a`; its semantics is `r -> a`;
- `ReaderT` is **contravariant** in `r` (`local`/`contramap`) and covariant in `a`;
  so `Expr` is a **profunctor** `(r ↝ a)`; `local` = `lmap`, `fmap` = `rmap`;
  `Strong`/`Profunctor` can be used for composition;
- `Reader` is a **monad**; the dual **Env/Coreader** (`Env r a = (r, a)`) is a
  **comonad**: `ask`/`extract`, `local`/`extend`. The expression layer uses Reader (it
  needs `ask` and `local`); the window/neighbourhood layer uses the Env/Store comonad
  (see §6);
- The laws of `ReaderT`:

```text
ask >>= k        = k ask                    -- or the reader law
local id         = id
local f . local g = local (g . f)
asks f           = fmap f ask
local f (pure x) = pure x
```

- `ReaderT` is pure; there are no effects; `ExprM` is just "a monad of expression effects"
  (Identity/AST/tagless), not IO.

---

## 2. Checkability: ReaderT cannot generate SQL directly

If `Expr r a = r -> a` (shallow) and `.field` is `asks`, the automatic lift is beautiful,
but **the SQL generator cannot see the expression's structure**: it only knows a Haskell
function, not "this is the `name` column, that is `+`, that is `SUM`". Three layers must
therefore be distinguished:

| Architecture | What `Expr r a` is | `.field` | Automatic lift | Checkable/SQL | Normalisation |
|---|---|---|---|---|---|
| **Shallow Reader** | `r -> a` (or `ReaderT r Identity`) | `asks`/`getField` | `Num`/`App` etc. | ✗ (opaque) | needs quotation/LID |
| **Deep Reader** | `Free ExprF` / `Fix ExprF` (reader-indexed) | a `Field` primitive | `App`/`Prim` classes | ✓ | ✓ |
| **Tagless final** | `forall m. ExprLang m => m r a` | the class method `field` | class methods | checkable per instance; no single AST | depends on the instance |
| **Hybrid (LID)** | host `Reader` + `Code (Expr)` | `asks`/quotation | host/classes | via quotation | ✓ |

### 2.1 Deep Reader (recommended for the compiler)

```cagara-fragment
data ExprF (r :: Row) a where
  Field :: HasField l r a => Label l -> ExprF r a
  Lit   :: a -> ExprF r a
  Prim  :: Prim a -> ExprF r a            -- +, ==, and, ...
  App   :: ExprF r (a -> b) -> ExprF r a -> ExprF r b
  If    :: ExprF r Bool -> ExprF r a -> ExprF r a -> ExprF r a
  Local :: RowMap r' r -> ExprF r a -> ExprF r' a   -- type-level reindex

newtype Expr (r :: Row) a = Expr (Free (ExprF r) a)
```

- `Field` carries a type-level label; the `HasField` constraint guarantees it exists;
- `Prim`/`App` supply the syntax for `Num`/`Semigroup` and so on;
- `Local` uses a **type-level row map** (not a host function), so the SQL generator can
  interpret scope/alias;
- semantics: `eval :: Expr r a -> r -> a` (or `r -> m a`), `toSQL :: Expr r a -> SQL`;
- `ReaderT` is the semantic interpretation, not the syntactic representation; `.field` is
  semantically `asks` and syntactically `Field`.

### 2.2 Tagless final (recommended for libraries/prelude libraries)

```cagara-fragment
class ExprLang (m :: Row -> Type -> Type) where
  field :: HasField l r a => Label l -> m r a
  lit   :: a -> m r a
  prim  :: Prim a -> m r a
  app   :: m r (a -> b) -> m r a -> m r b
  if_   :: m r Bool -> m r a -> m r a -> m r a
  local :: RowMap r' r -> m r a -> m r' a

newtype Expr r a = Expr (forall m. ExprLang m => m r a)
```

- Several interpreters: `SQL`, `Eval`, `Pretty`, `JSON`;
- there is no single AST, so normalisation is hard; good for prelude libraries/host
  embedding, bad for a compiler core that needs rewriting;
- `.field`/lift are all class methods; sugar-free.

### 2.3 Shallow Reader / LID

- `Expr r a = ReaderT r Identity a`; `.field` = `asks`; `Num`/lift via function instances;
- not checkable; SQL generation uses **quotation/normalization** (LID): write the query as
  a quoted term and normalise it into a single SQL;
- good for a host language/reference interpreter, bad for an independent SQL compiler core;
- the most natural for parameters/antiquotation (`~p`), and it can fix the "parameter lost
  through projection" bug.

**Recommendation:**

- **core = Deep Reader** (checkable, normalisable, SQL-generating);
- **prelude libraries/multiple backends = Tagless final** (the same set of classes, several
  interpreters);
- **parameters/host embedding = LID quotation** (two Readers: `Param` and `Row`);
- `.field` keeps "Reader semantics + `HasField` type" in every architecture, introducing
  no bespoke syntax.

---

## 3. The skeleton of the core type system

### 3.1 Kinds

```text
Kind:
  Type
  Row
  Phase          -- Row | Agg | Win
  Card           -- One | Many (optional)
  Dialect
  Semiring       -- Nat | Bool | Provenance (optional)
```

### 3.2 Types

```text
A, B ::= Int | Bool | String | Date | Decimal p s
       | Maybe A | A × B | { l : A, ... }
       | Expr r A
       | Rel r | Group k r | Ordered r | Win r A
       | Param A
       | Code (Expr r A)

r ::= { l : A, ... } | r1 ∪ r2 | r \ l | rho
```

- `Expr r A`: an expression over the row environment `r`;
- `Rel r`: a bag of rows `r` (or the indexed version `Query r s`, see §3.4);
- `Group k r`: a non-empty group;
- `Ordered r`: ordered presentation;
- `Win r A`: window/comonad;
- `Param A`: host/compile-time parameters;
- `Code (Expr r A)`: a quoted expression (LID).

### 3.3 Expression typing rules (schematic)

```text
Γ, l : A ∈ r
-----------------------------  (HasField)
Γ ⊢ field @l : Expr r A

Γ ⊢ e : Expr r A        A has a Num instance
----------------------------------------  (Num lift)
Γ ⊢ e + e' : Expr r A

Γ ⊢ p : Expr r Bool      Γ ⊢ a : Expr r A      Γ ⊢ b : Expr r A
---------------------------------------------------------------
Γ ⊢ if p then a else b : Expr r A

Γ ⊢ p : Expr r Bool       Γ ⊢ q : Expr r Bool
---------------------------------------------  (LiftBool)
Γ ⊢ p .&& q : Expr r Bool

Γ ⊢ x : Expr r A     Γ ⊢ y : Expr r A
--------------------------------------  (LiftEq)
Γ ⊢ x .== y : Expr r Bool
```

- `Num`/`Semigroup`/`Monoid`/`IsString` lifts are `Applicative`/class instances;
- `Eq`/`Ord`/`Bool` are lifted classes;
- `field` is `HasField`;
- `local` is a row map;
- there are no bespoke expression syntax nodes (besides the primitives
  `Prim`/`If`/`Field`).

### 3.4 Query layer: `Rel r` or `Query r s`?

This is a type-theory question that needs a decision.

**Candidate A: `Rel r` is an ordinary monad.**

```text
pure  : r -> Rel r
(>>=) : Rel r -> (r -> Rel s) -> Rel s
filter: Expr r Bool -> Rel r -> Rel r
map   : Expr r s -> Rel r -> Rel s
```

The problem: in `do x <- q; pure e`, `e` is a row expression `Expr r s`, but `pure` needs a
**row value** `s`, not an `Expr r s`; if `e` is a host function, the SQL is not checkable;
if `e` is an AST, `pure` cannot accept it.

**Candidate B: an indexed monad / relational category `Query r s`.**

```text
pure  : Query r r                    -- the identity relation
(>>=) : Query r s -> (s -> Query s t) -> Query r t
filter: Expr r Bool -> Query r r
map   : Expr r s -> Query r s
join  : Query r s -> Query s t -> Query r t
```

- `Query r s` is "the relation from input row `r` to output row `s`";
- in `do x <- q; k x`, `x : s` (a row) and `k : s -> Query s t`;
- `pure` is the identity; `map e` is projection/singleton; `filter`/`join` are composition;
- `Query () r` is a closed query; `Rel r` can be `Query () r`;
- this is an **indexed monad / parameterized monad** (Atkey) or a relational category;
- the typing rule for `do`:

```text
Γ ⊢ q : Query r s      Γ, x : s ⊢ k : Query s t
------------------------------------------------
Γ ⊢ do x <- q; k : Query r t

Γ ⊢ e : Expr r s
----------------
Γ ⊢ map e : Query r s
```

- benefits: `do`/`pure`/`>>=` all have precise types; `select`/`project` is `map`;
  `join` is `Query` composition; SQL generation has input/output rows;
- cost: it is not the standard `Monad` class (the indexing rules for `pure`/`>>=` differ),
  needing `IxMonad`/`Category`/custom `do` rules; `Rel r` is only a special case.
- this is more precise than "`Rel` monad + `Expr` reader"; recommended as the core type,
  with `Rel r` as sugar/a special case (`Query () r`).

[Superseded: Cagara's `Query` is not an indexed monad, and `&` is not its bind. `&` is
plain function application — `_&_ : ?a -> (?a -> ?b) -> ?b = x => f => f x` in
`prelude/core.cagara` — so `1 & (x => x + 1)` is accepted and a bind would require a `Query`
on the left; pipelines compose because a stage's output schema matches the next stage's
input schema. `Rel` is not a Cagara type. See EFFECT-SYSTEM.md §4.6 and §11.8.]

**Candidate C: `Rel r` + `Expr` reader + an explicit `select`.**

- `do x <- q; ...; select e` where `select : Expr r s -> Rel r -> Rel s`;
  `pure` is only for host row values/constants; `select` is for expressions;
- simple, but the "expression" semantics of `do`/`pure` are inconsistent; `select` is not a
  core monad operation;
- possibly the easiest compromise to implement.

> I lean towards **candidate B** (`Query r s` indexed monad): it separates "relational
> composition" from "reader expression", `do`/`pure`/`map`/`filter` are clearly typed, and
> it expresses join/subqueries naturally; `Rel r = Query () r` is the closed-query special
> case.
>
> [Superseded: this preference was not taken up. The implemented pipeline is `&` —
> application, not bind — and the query value is `query ?r`, with no `s` index. See
> EFFECT-SYSTEM.md §4.6.]

---

## 4. Automatic lift: type-class design

### 4.1 Lifts with the same result type (can use instances directly)

| Class/operation | Result | Implementation |
|---|---|---|
| `Num`/`Fractional` | `Expr r a` | `liftA2`/`fmap`/`pure` |
| `Semigroup`/`Monoid` | `Expr r a` | `liftA2 (<>)` / `pure mempty` |
| `IsString` | `Expr r String` | `pure . fromString` |
| `Field`/`HasField` | `Expr r a` | `asks`/the `Field` primitive |
| `local`/`reindex` | `Expr r' a` | `contramap`/row map |
| `ifThenElse` | `Expr r a` | primitive/class |

### 4.2 Lifts that change the result type (need lifted classes)

| Operation | Result | Design |
|---|---|---|
| `==`/`/=` | `Expr r Bool` | `LiftEq` |
| `<`/`<=`/`>`/`>=` | `Expr r Bool` | `LiftOrd` |
| `&&`/`||`/`not` | `Expr r Bool` | `LiftBool` |
| `isNull`/`isNotNull` | `Expr r Bool` | `LiftMaybe` |
| `coalesce`/`fromMaybe` | `Expr r a` | `LiftMaybe` |
| `sum`/`count`/... | `Fold1 m`/`Fold0 m` | `Semigroup`/`Monoid` |
| window functions | `Win ...` | a separate class/grade |

**Why Haskell's classes cannot be reused directly:**

- Haskell's `Eq a` has `(==) :: a -> a -> Bool`; if `a = Expr r Int`, `(==)` returns
  `Bool`, not `Expr r Bool`; SQL needs the latter;
- likewise `Ord`/`(&&)`/`not`;
- the fix: define new lifted classes whose methods return `Expr r Bool`; or use explicit
  `liftA2 (==)` (but that is "syntax", not a class; under the sugar-free principle a
  function is acceptable).

### 4.3 Literals, defaulting, ambiguity

- `fromInteger`/`fromRational`: `Num`/`Fractional` instances; `1` can be polymorphic;
- `IsString`: `"x"` can be polymorphic to `Expr r String`; date/timestamp literals need
  `fromString` + an expected type/defaulting;
- `Decimal p s`: `fromInteger`/`fromRational` need precision/scale; this may need
  `Num (Decimal p s)` or an explicit `decimal` constructor;
- defaulting: the `default` mechanism/type annotations; ambiguity
  (`IsString`/`Num`/overloaded) needs error messages;
- `forall`/visible type application: `field @l`, `fromString @...`;
- sugar-free: literals/operators are class instances; no bespoke `lit` syntax is
  introduced (beyond numbers/strings themselves).

### 4.4 Type-class consistency

- disable orphan/overlapping instances; row types are structural, and `HasField` is unique
  per field;
- `Expr` is a newtype, so it can have `Num`/`Semigroup` and other instances;
- lifted classes provide instances for each base type
  (Int/Float/Decimal/String/Date/...);
- users cannot define their own instances (closed for now), avoiding incoherence;
- class laws are tested with property tests (not formally proved).

---

## 5. Row types and inference

### 5.1 Row types

```text
Row ::= { l : A, ... } | { l : A | rho } | rho
```

- labels `l : Symbol`; `KnownSymbol`/`Label`;
- open rows `{ l : A | rho }` (row polymorphism);
- row operations (type families): `Merge`, `Disjoint`, `Remove`, `KeyMap`, `MapValue`;
- the `HasField l r a` constraint;
- merging the rows of a join requires `Disjoint`; a conflict = a type error;
- `local`/`reindex` use row maps (type-level, not host functions).

[Superseded: the row algebra is now four functions — `merge` (union, the right wins),
`joinOverlay` (union, both kept, the right renamed `right_<l>`), `mapValue` and `removeKey` —
plus `keyMap` for name rewriting; `Disjoint`, `Remove`, `KeyMap` and `MapValue` as they are
named here do not exist. `joinOverlay`, not `merge`, is a join's output, and a join
collision keeps both columns rather than being a type error. See EFFECT-SYSTEM.md §7.1 and
§8.]

### 5.2 Inference

- HM + row unification; `field @l` generates a `HasField l r a` constraint;
- `r` can be an open row variable; `Expr r a`'s `r` is inferred from the context/contexts'
  constraints;
- ambiguity: several possible `HasField`s, `Num`/`IsString` defaulting; annotations/defaults
  are needed;
- explicit `forall r.`/`forall a.`; avoid a misspelt implicit type variable becoming a free
  variable (an earlier Cagara P0: a misspelt `decimal` silently became polymorphic);
- unknown type name = error + did-you-mean; type variables must have a binder/convention;
- error messages: row mismatch, missing/conflicting fields, unsatisfied `HasField`, grade
  mismatch;
- type aliases/row aliases: `type Orders = { ... }`; signature readability;
- structural rows vs nominal row types: optional (`newtype` row aliases).

### 5.3 `HasField` and `.field`

- `.field` is syntax for `field @l`; `l` is determined by the label; `r`/`a` are inferred;
- open rows: `.field` is legal on `{ field : A | rho }`;
- closed rows: a missing field = a type error;
- several fields with the same name (an unqualified join) should be an error; solve it with
  row merge/qualified labels;

[Superseded: an unqualified duplicate from a join is not an error now — `joinOverlay`
renames the right-hand column `right_<name>`, so both stay readable. See EFFECT-SYSTEM.md
§7.1.]

- after `local`/`reindex` the field types change according to the row map;
- `.field` is not sugar: it is a `HasField` projection/a `Field` primitive; semantically it
  is `asks`.

---

## 6. Phase / grade

### 6.1 Types

```text
data Phase = Row | Agg | Win
Expr (g :: Phase) r a
type family Combine (g :: Phase) (h :: Phase) :: Phase
-- Row ⊗ Row = Row; Row ⊗ Agg = Agg; Agg ⊗ Agg = stuck;
-- Win ⊗ Win = stuck; Agg ⊗ Win = stuck
```

- `sum`/`count` and so on only in `Agg` (or in an expression context of `Agg`);
- `rowNumber`/`lag` and so on only in `Win`;
- `filter`/`map` need `Row`;
- a `Combine` table replaces the hand-written rules in `rules.rs`;
- `Expr` is a **graded monad**/`ReaderT` over `Grade`: `Expr g r a = ReaderT r (Grade g ExprM) a`;
- typing rules:

[Superseded: `Expr` is **applicative**, not a graded monad. `join : Expr g r (Expr g' r A) →
Expr (mix g g') r A` has no inhabitant, because the value slot of `Expr` holds scalars
only; the grade composition is (App) with `mix`, and the rule that an aggregate cannot sit
in a row expression follows from `mix` being undefined rather than from `join`. See
EFFECT-SYSTEM.md §4.1, §4.2 and §11.7.]

```text
Γ ⊢ e : Expr Row r a
---------------------  (group)
Γ ⊢ group e : Expr Agg r a

Γ ⊢ e : Expr Agg r a      op : AggOp
--------------------------------------
Γ ⊢ op e : Expr Agg r m

Γ ⊢ e : Expr Win r a
---------------------
Γ ⊢ window e : Expr Win r a
```

### 6.2 Interaction with the query layer

- `groupBy : Expr Row r k -> Query r (k, Group r)`;
- `agg : (r -> Fold1 m) -> Group k r -> ...`;
- `window : WindowSpec -> Query r (r, w)`;
- `sortOn`/`page` are `Ordered`/list, not `Expr`;
- windows cannot nest; aggregates cannot nest; filter/map are Row only;
- sugar-free: phase is a type index, not three syntaxes `expr/agg/win`.

---

## 7. The parameter stage: two Readers

### 7.1 Types

```text
Param a          -- host/compile-time value
Expr r a         -- row expression
Code (Expr r a)  -- quoted expression (LID)
```

- the parameter Reader and the row Reader are **two different environments**:
  `ReaderT Param (ReaderT Row ExprM) a`; do not merge them into one;
- `Param` values are substituted during normalisation; `~p` antiquotes; one SQL;
- parameters are never unified with row types; this fixes the "parameter lost through
  projection" and "one side of the same parameter lost across two joins" bugs;
- distinguished by type-level labels (`ParamEnv` vs `RowEnv`).

### 7.2 Rules

```text
Γ, p : Param A ⊢ e : Expr r B
--------------------------------
Γ ⊢ λp. e : Param A -> Expr r B

Γ ⊢ p : Param A      Γ ⊢ e : Expr r B
--------------------------------------  (antiquote)
Γ ⊢ ~p : Expr r A
```

- `~p` can only insert a `Param`, not an arbitrary host value;
- normalisation turns `~p` into an SQL parameter/literal;
- the two-stage type guarantees "one SQL" (within the static fragment);
- sugar-free: `~` is an antiquotation primitive, not `sql` string concatenation.

---

## 8. NULL and totality

### 8.1 NULL

- `Maybe` at the value layer: `Expr r (Maybe A)`;
- predicates require `Expr r Bool`; `Maybe Bool` is explicitly downgraded with
  `whereTrue`/`isTrue`;
- `eqMaybe`/`isNull`/`coalesce` are ordinary functions/classes;
- **do not** use `MaybeT (ReaderT r m)`: that would make the whole expression possibly fail,
  which is not SQL NULL;
- SQL 3VL and `Maybe` 2VL differ; either make the 2VL boundary explicit or use explicit
  3VL;
- `Maybe`'s `Ord` cannot use Haskell `Maybe`'s `Ord` directly (Nothing is smallest);
  `Ordered`/`NullsOrder` make it explicit;
- `sum` over `Maybe` inputs → `Maybe`; `count` ignores `Nothing`; `whereTrue`.

### 8.2 totality

- no `undefined`/`error`/exceptions; partial functions return `Maybe`/`Either`;
- `safeDiv :: Int -> Int -> Maybe Int`; `NonZero` refinement;
  `div :: Int -> NonZero Int -> Int`;
- `Nat` (limit/offset/page); `NonEmpty` (groups/partitions); `Decimal p s`;
- `newtype`/ADT (UserId/Money/Status); the `SqlRep` class;
- `Group`/`Ordered` types guarantee non-emptiness/ordering;
- integer overflow: `Integer`/`Decimal` or checked `Maybe`; do not conflict with engine
  semantics;
- normalisation fuel/termination measure; recursion gets a separate `fix`;
- type correctness is not "zero runtime errors": DB/data/engine errors remain explicit
  (`Maybe`/capability).

---

## 9. Dialect capabilities

```cagara-fragment
data Dialect = Postgres | DuckDB | SQLite | BigQuery | ...
data Feature = FullJoin | NullsFirst | Decimal | TryCast | ...
class Supports (d :: Dialect) (f :: Feature)

fullJoin :: Supports d 'FullJoin => Query r s -> ...
compile  :: forall d. KnownDialect d => Query () r -> SQL d
```

- type-level dialects; unsupported = a type error;
- `Expr`/`Query` do not depend on the dialect directly; only the lowering stage needs it;
- avoid the false promise that "if it generates, it runs";
- sugar-free: capabilities are constraints, not runtime checks.

---

## 10. The trade-off between Deep / Tagless / Shallow

| Requirement | Shallow Reader | Deep Reader | Tagless final |
|---|---|---|---|
| Automatic `.field` lift | ✓ `asks` | ✓ `Field` | ✓ `field` |
| Automatic `Num`/`Semigroup` | ✓ | ✓ `App`/classes | ✓ classes |
| Lifted `Eq/Ord/Bool` | needs classes/functions | needs classes/primitives | needs classes |
| Checkable SQL | ✗ | ✓ | per instance |
| Normalisation/rewriting | needs quotation | ✓ | weak |
| Multiple backends | quotation | `cata` | ✓ |
| Parameter stage | ✓ LID | ✓ | ✓ |
| Type inference | simple | rows+classes | rank-2 |
| Recommended for | semantics/reference | **compiler core** | prelude libraries/API |

**Recommendation:** use **Deep Reader** for the core; **Tagless final** for prelude
libraries; **Shallow Reader/LID** for reference semantics/host embedding. All three share
the same set of type classes (`ExprLang`), `ReaderT` is the semantic interpretation, and
`Field`/`HasField` is the type of `.field`.

---

## 11. Laws (stated, not proved)

### 11.1 Reader / Expr

```text
ask >>= k          = k ask
local id           = id
local f . local g  = local (g . f)
asks f             = fmap f ask
field @l           = asks (getField @l)
local f (field @l) = field @l . f      -- with type-level row maps
```

### 11.2 Applicative / Monad / lift

```text
pure id <*> v = v
pure (.) <*> u <*> v <*> w = u <*> (v <*> w)
liftA2 f x y = f <$> x <*> y
Num/Fractional/Semigroup/Monoid/IsString instances are pointwise
LiftEq/LiftOrd/LiftBool agree with the base classes
```

### 11.3 Query

```text
Query is an indexed monad / category:
pure >>= k = k
q >>= pure = q
(q >>= k) >>= h = q >>= (k >=> h)
filter p (q <> q') = filter p q <> filter p q'
map f (q <> q') = map f q <> map f q'
```

[Superseded: `Query` is not an indexed monad and has no bind. The pipeline operator `&` is
function application, and two queries are combined by a join or a set operation. The
law-shaped content that survives is that a stage's output schema matches the next stage's
input schema. See EFFECT-SYSTEM.md §4.6 and §11.8.]

### 11.4 Folds / order / maybe

```text
foldMap1 f (map g q) = foldMap1 (f ∘ g) q
sortOn k (sortOn k q) = sortOn k q
the composition law of page (with an explicit skip/take order)
Maybe's Functor/Monad/Alternative laws
```

### 11.5 Type soundness (stated)

- if `Γ ⊢ e : Expr r a`, then `eval e` is a pure function of type `r -> a`;
- if `Γ ⊢ q : Query r s`, then `⟦q⟧` is a bag/relation from `r` to `s`;
- the typing rules for rows/phases/params/grades guarantee that no runtime
  "missing column/nesting/lost parameter" can occur;
- `Maybe`/`NonEmpty`/`NonZero`/`Nat`/`Ordered` guarantee that partiality/emptiness/order are
  made explicit;
- no formal proofs; verified with property tests + compile-fail tests.

---

## 12. The sugar-free core surface

**Allowed (core):**

- `do`/`>>=`/`fmap`/`pure` (monad/indexed monad);
- `.field` (`HasField`/`field`, semantically `asks`);
- `liftA2`/`Num`/`Semigroup`/`Monoid`/`IsString` instances;
- lifted classes `LiftEq`/`LiftOrd`/`LiftBool`;
- `groupBy`/`foldMap`/`foldMap1`/`sortOn`/`take`/`page`;
- `ifThenElse`/`case`/`let`/records/application/annotations;
- `Param`/`~` antiquotation;
- `sql` templates (typed holes) as an escape hatch.

**Not allowed (sugar/a second spelling):**

- stage syntax such as `summarize`/`window`/`select`/`update`/`agg`;
- symbolic shorthands such as `&?`/`&=`/`&+`/`&*`;
- a bespoke AST/keyword for each SQL operator;
- implicit casts/implicit defaulting (other than type-class defaulting);
- making `.field` special syntax (it is only a `HasField` projection);
- SQL string concatenation (except `sql` templates).

**The status of `.field`:** it is not sugar but a `HasField` projection/a `Field` primitive;
its semantics is `ReaderT`'s `asks`, and its type is `HasField l r a => Expr r a`. This is
exactly the strict version of "the Reader Monad's implicit automatic lift".

---

## 13. Open questions (research agenda)

1. **Reader's checkability**: the minimal set of Deep Reader's `Field`/`Prim`/`Local`;
   whether `local`'s row map is type-level or a host function; how the SQL interpreter
   handles scope.
2. **lifted `Eq/Ord/Bool`**: the design of the custom classes, instances,
   defaulting/ambiguity; whether `liftA2` is allowed as an explicit alternative; the
   relationship with Haskell's classes.
3. **Query types**: `Rel r` monad vs indexed `Query r s`; the rules for `do`/`pure`/`map`;
   the special case/sugar for `Rel`; the types of `join`/subqueries.
4. **Row inference**: HM inference for `HasField` + open rows; ambiguity/defaulting;
   explicit `forall`; errors for unknown type names; row aliases/closed rows; error
   messages.
5. **phase grade**: the grade monad of `Expr g r a`; the `Combine` type family; composition
   with `ReaderT`/`free`; inference/errors.
6. **Parameter stage**: separating the two Readers (Param/Row); `~` antiquotation; one-SQL;
   the relationship with `Code`/quotation.
7. **NULL/3VL**: `Maybe` value layer + 2VL predicates vs full 3VL; the `MaybeT` trade-off;
   `NOT IN`/`EXISTS`; equivalence.
8. **totality/refinement**: implementing `NonEmpty`/`NonZero`/`Nat`/`Decimal` as type
   classes/refinements; interaction with `newtype`/ADT/`SqlRep`; safe division/overflow.
9. **dialect capability**: `Supports` constraints/type-level dialects; interaction with
   query types.
10. **Deep vs Tagless**: normalisation/rewriting/multiple backends; whether the same set of
    classes can be shared; performance/type-inference cost.
11. **The boundary of sugar-freedom**: what the minimal core surface is; whether
    `.field`/`do`/lifted classes are already enough; which syntax is unavoidable
    (records/literals/if/case).
12. **Type soundness/mechanisation**: statements + property tests; Coq/Lean in the future;
    the connection to the U-semiring/NRC semantics (the previous round of research).

---

## 14. References

1. **Haskell `ReaderT` / `MonadReader`** (mtl); the `Reader`/`Env` comonad
   (Uustalu–Vene, *The Essence of Dataflow Programming*).
2. **GHC `HasField` / `GHC.Records`**; `row-types`, `vinyl`, `superrecord`;
   Leijen's row polymorphism; Rémy's row types.
3. **Kiselyov et al., "Finally tagless, partially evaluated"** — classes/several
   interpreters.
4. **Swierstra, "Data types à la carte"**; the `Free` monad/initial algebra.
5. **Atkey, parameterized/indexed monads**; **Orchard et al., graded monads**;
   **Petricek et al., coeffects** — phase/grades.
6. **Hughes, "Generalising Monads to Arrows"**; profunctors/lenses.
7. **Cheney, Lindley, Wadler, "A Practical Theory of Language-Integrated
   Query"** — quotation/params/one-SQL.
8. **Liquid Haskell** — refinement types (`NonEmpty`/`NonZero`/`Nat`).
9. **HaskellDB / Links / Ferry** — precedents for typed SQL embedding.
10. **Cagara's existing documents**: `docs/CORE.md`, `docs/ROW-TYPES.md`,
    `docs/NULLABILITY.md` — the current state of HM + row types + nullability.

---

## 15. One-sentence summary

> **The ReaderT view of `.field` is right: `Expr r a` is a reader over a row environment,
> `.field = asks`, and operators with the same result type lift automatically via
> `Applicative`/type classes; but `Eq/Ord/Bool` need lifted classes, and ReaderT is only
> semantics — SQL generation needs Deep Reader (`Field` primitives) or a Tagless instance.**
>
> The core of the type system should be: **row types + `HasField` + Reader-indexed
> expressions + indexed `Query r s` + phase grades + two-level params + `Maybe`/totality +
> dialect capabilities**; the surface should use only `do`/`fmap`/`field`/`liftA2`/
> `groupBy`/`foldMap`/`sortOn`/`take`, and invent no second layer of sugar.
>
> [Superseded: on both counts the implementation differs. `Expr` is *applicative*, not a
> monad or a graded monad, with no `join`; the query layer's operator is `&`, plain
> application, and `Query` carries no output index. Rows are ranked by a phase order whose
> least upper bound is `mix`, and the row polymorphic parameter `??r` is rank-2 for the row
> only. See EFFECT-SYSTEM.md §4, §6 and §7.]
