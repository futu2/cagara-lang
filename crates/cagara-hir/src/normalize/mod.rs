//! The compile-time normalizer: one reduction rule for the whole language.
//!
//! # What this replaces
//!
//! Query construction used to be a *source-directed lowering pass*: a set of
//! entry points, one per family of query shape, each of which walked the syntax
//! in its own order and decided what to build. It carried a second, partial
//! functional normalizer beside it — environments, closures, composition,
//! application, substitution, overload selection, alias expansion and depth
//! budgets — because a pure functional language does not compile by matching
//! the surface spelling of its values.
//!
//! This module is the one normalizer. It reduces the **typed core** — the syntax
//! plus the facts the checker recorded for each node — and it lets the
//! *operation* at the head of an application decide what an argument does,
//! rather than the shape of the enclosing expression. A query primitive that
//! reaches saturation constructs its relational node on the spot ([`arena`]);
//! a `sql` template that reaches saturation constructs its checked expression.
//! Nothing here knows which stages exist, which operators are pipelines, or
//! which spellings are aliases: those are facts on the definitions, read from
//! the checker through `Resolved`.
//!
//! # The reduction rules
//!
//! ```text
//! normalize  (Name/Proj)   = a local, or the body of the definition it resolved to
//! normalize  (Field)       = a checked column
//! normalize  (Lit str, int in a symbol position) = a `Label`: the operation
//!                            that consumes it says whether it names an affix, a
//!                            column, or a count
//! normalize  (Lit other)   = a checked literal
//! normalize  (Lambda p… e) = a closure over the environment
//! normalize  (Case)        = a searched CASE template
//! normalize  (Record/List) = a record or list of the arguments' values
//! normalize  (Sql s)       = a template awaiting its arguments
//! normalize  (App h a…)    = foldl apply (normalize h) (map normalize a…)
//!
//! apply (Closure, v)        = bind the next parameter; normalize the body when
//!                             it was the last one
//! apply (Template, v)       = accumulate; build the checked expression when
//!                             every argument has arrived
//! apply (Direction, v)      = a sort key
//! apply (Group, v)          = a grouping key
//! apply (Membership, v)     = accumulate; build `in` when saturated
//! apply (Stage s, v)        = accumulate; build the relational node when
//!                             saturated
//! apply (Join/Set c, v)     = accumulate; build the join/set node when
//!                             saturated
//! apply (Table/Label, v)    = a table leaf, or a symbol argument
//! ```
//!
//! Two properties of this definition are load-bearing:
//!
//! * **Call by name, never memoized.** An argument is normalized at the use site
//!   it was written at, so it keeps that site's typed node — its type, row,
//!   origin and overload choices. Normalization is not shared between two uses of
//!   one definition, so a helper used twice produces two stage chains with two
//!   sites, which is what the checker recorded for each of them.
//! * **The environment is the substitution.** It is captured per application
//!   rather than substituted into syntax, so an argument can never be captured
//!   by a binder it was passed under.
//!
//! # Budgets
//!
//! One [`budget::Budget`] replaces the depth constants five separate passes
//! carried: a recursion bound (how many definitions down one path) and a work
//! bound (nodes visited). Exceeding either is
//! [`Control::Unsupported`] — the accepted-program boundary that becomes a
//! compiler fault, never a crash and never a wrong query.

pub(crate) mod arena;
pub(crate) mod budget;
mod env;
pub(crate) mod route;
mod scalar;
mod value;

use crate::compile::CompilerInput;
use crate::core::{Error, Origin};
use cagara_syntax::ast::{Expr, Span};

pub(crate) use env::Env;

/// What a reduction can stop on.
///
/// The old lowering returned `Option` from each entry point, tried the next one
/// when an attempt declined, and carried a private error type for constructor
/// disagreements: several dialects for one question. This is that question,
/// asked once:
///
/// * [`Control::Unsupported`] — the normalizer has no rule for an accepted
///   construct. In a total pipeline this is a compiler capability gap.
/// * [`Control::Program`] — the checker accepted the program but building it
///   says the program is wrong (a table whose columns are unknown, a `limit`
///   with a negative count). That diagnostic is the program's to fix.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Control {
    Unsupported { origin: Origin, what: String },
    Program(Error),
}

impl Control {
    /// A capability gap at `origin`.
    pub(crate) fn unsupported(origin: Origin, what: impl Into<String>) -> Self {
        Control::Unsupported {
            origin,
            what: what.into(),
        }
    }

    /// A documented limit reached at `origin`.
    ///
    /// Reported as a real diagnostic rather than as a compiler fault: the program
    /// is well typed and the compiler is working, it is simply past the size it can
    /// build. [`Control::unsupported`] would print `internal error`, which tells the
    /// reader their compiler is broken and gives them nothing to do.
    pub(crate) fn limit(origin: Origin, what: impl Into<String>) -> Self {
        Control::Program(Error::limit(what.into()).at(origin))
    }

    /// Where this failure is located, when it has a location.
    pub(crate) fn origin(&self) -> Option<Origin> {
        match self {
            Control::Unsupported { origin, .. } => Some(*origin),
            Control::Program(error) => error.origin(),
        }
    }

    /// Move this failure to `origin` without changing what it says.
    pub(crate) fn rebased(self, origin: Origin) -> Self {
        match self {
            Control::Unsupported { what, .. } => Control::Unsupported { origin, what },
            Control::Program(error) => Control::Program(error.rebased(origin)),
        }
    }

    /// The error the pipeline reports, classified by who is at fault.
    pub(crate) fn into_error(self) -> Error {
        match self {
            Control::Unsupported { origin, what } => Error::unsupported(what).at(origin),
            Control::Program(error) => error,
        }
    }
}

impl From<Error> for Control {
    fn from(error: Error) -> Self {
        Control::Program(error)
    }
}

/// A body being normalized: the definition it belongs to and its syntax.
///
/// Carried as a unit because normalization crosses module boundaries whenever it
/// follows a definition — a user query reaches a prelude helper and that
/// helper's body is recorded under the *prelude's* module index, so the module
/// is not ambient and cannot be the caller's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BodyRef<'a> {
    module: usize,
    def: usize,
    expr: &'a Expr,
}

/// A value the normalizer reduces to.
///
/// Values come in two shapes. A *function value* is either a closure —— a
/// lambda and the environment it closed over — or one of the accumulating
/// forms: a stage, a join or set, a template. An accumulated form owns its
/// arguments so far, in the declaration order of the operation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value<'a> {
    /// The name a definition could not be resolved to.
    ///
    /// A primitive body is never reached through a *use*, so the parser leaves
    /// the spelling's id zero and the checker records no resolution for it.
    /// The definition that spells the primitive is still the answer: `_&_ : a
    /// -> (?a -> ?b) -> b = x => f => f x` is a lambda, and applying it is what
    /// replaces it. This keeps the name so the operation can be found.
    Name(String),

    /// A lambda and the environment it closed over.
    Closure(Box<Closure<'a>>),
    /// A built relational node in the query being constructed.
    Query(arena::NodeId),
    /// A checked scalar expression.
    Scalar(Box<crate::checked::CheckedExpr>),
    /// A query operation awaiting its input. What a partially applied stage
    /// denotes.
    Stage(Box<StageFn>),
    /// A join or set operation awaiting its remaining operand.
    Combine(Box<CombineFn>),
    /// A `sql` template awaiting its arguments.
    Template(Box<TemplateFn>),
    /// `filtered`, `distinctAgg` or `over`, awaiting the aggregate (and, for
    /// `over`, the window spec) it modifies.
    AggModifier(Box<AggModifierFn>),
    /// `table "s" "t"`, awaiting its two name arguments.
    Table(Box<TableFn>),
    /// `values [{…}]`, awaiting the list of rows. The output row is the
    /// checker's, so an empty list or a NULL-only column still has a type.
    Values {
        row: Option<Vec<(String, crate::core::ScalarType)>>,
        origin: Origin,
    },
    /// `(param "name" : t)`, awaiting its name. The type comes from the
    /// ascription at the use, not from the primitive.
    Param { origin: Origin },
    /// A `symbol` argument: an affix, a removed column, a value wrapper, or a
    /// count.
    Label(Label),
    /// `sortKey "asc"` / `sortKey "desc"`, awaiting the direction word and then
    /// the key.
    Direction {
        /// `None` until the direction label arrives; the word is data, so this
        /// is set by the first argument.
        ascending: Option<bool>,
        /// `nullsFirst (asc …)`, when one wrapped this direction. There is no
        /// "last" flag: the default is last in both directions, so a key that
        /// is not `nullsFirst` says nothing about NULLs.
        nulls_first: bool,
        args: Vec<Value<'static>>,
        origin: Origin,
    },
    /// `arrayAggBy keys value`: the ordered list aggregate, awaiting its keys and
    /// then its value.
    OrderedAgg(Box<OrderedAggFn>),
    /// `nullsFirst`, awaiting a sort key.
    NullsFirst {
        args: Vec<Value<'static>>,
        origin: Origin,
    },
    /// A sort key: the expression, its direction, and whether `nullsFirst`
    /// wrapped it. Not-null-first is the language's default, which is last in
    /// both directions.
    SortKey(Box<crate::checked::CheckedExpr>, bool, bool),
    /// `group expr`, awaiting the key.
    Group {
        arg: Option<Box<crate::checked::CheckedExpr>>,
        origin: Origin,
    },
    /// `grouping "rollup" expr` / `grouping "cube" expr`, awaiting the shape
    /// word and then the key. The shape is data (a label the prelude passes),
    /// so one primitive covers both grouping sets.
    Grouping {
        shape: Option<crate::ir::GroupingShape>,
        arg: Option<Box<crate::checked::CheckedExpr>>,
        origin: Origin,
    },
    /// `in [..] v`, collecting the list, then the value.
    Membership {
        list: Option<Vec<crate::checked::CheckedExpr>>,
        value: Option<Box<crate::checked::CheckedExpr>>,
        origin: Origin,
    },
    /// A complete window specification, consumed by a window template.
    WinSpec(Box<crate::checked::WinSpecChecked>),
    /// `lift f x`, collecting the function and then the value.
    Lift {
        args: Vec<Value<'a>>,
        origin: Origin,
    },
    /// `listMap f xs` / `listFilter p xs`, collecting the function and then
    /// the list.
    ListOp {
        kind: crate::primitive::ListKind,
        args: Vec<Value<'a>>,
        origin: Origin,
    },
    /// A record or a list: its values in source order, and — for a record — its
    /// field names, because a projection's output row is stated by the checker
    /// in record order and the two must not drift.
    Tuple {
        items: Vec<Value<'a>>,
        names: Option<Vec<String>>,
    },
}

/// `table "s" "t"`, awaiting its two name arguments.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TableFn {
    pub(crate) args: Vec<Value<'static>>,
    /// The row the checker closed for the call.
    pub(crate) row: Option<Vec<(String, crate::core::ScalarType)>>,
    pub(crate) origin: Origin,
}

/// `arrayAggBy keys value`: the ordered list aggregate, awaiting its keys and
/// then its value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OrderedAggFn {
    pub(crate) keys: Option<Vec<(crate::checked::CheckedExpr, bool)>>,
    pub(crate) args: Vec<Value<'static>>,
    pub(crate) origin: Origin,
}

impl Value<'_> {
    /// Whether this value is a query already built in the arena.
    fn as_query(&self) -> Option<arena::NodeId> {
        match self {
            Value::Query(id) => Some(*id),
            _ => None,
        }
    }
}

/// A symbolic label: a stage argument that names something rather than
/// computing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Label {
    pub(crate) text: String,
    /// Set when the label came from an integer literal, so a count stage reads
    /// it without parsing a spelling back.
    pub(crate) int: Option<i64>,
}

impl Label {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Label {
            text: text.into(),
            int: None,
        }
    }

    pub(crate) fn int(value: i64) -> Self {
        Label {
            text: value.to_string(),
            int: Some(value),
        }
    }
}

/// A function value: parameters still to bind, the body, and the environment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Closure<'a> {
    params: std::sync::Arc<Vec<String>>,
    /// How many parameters have been bound.
    bound: usize,
    body: BodyRef<'a>,
    env: std::sync::Arc<Env<'a>>,
    /// The application this closure is being applied at, once it has one.
    ///
    /// A lambda body is normalized *later* — when its last argument arrives —
    /// and the reduction of the body must still attribute what it builds to the
    /// application that supplied the arguments. The checker records a pipeline
    /// application's stage against the definition that wrote `&`, so without
    /// this the body's frames name the body and the record is missed.
    site: Option<Site>,
}

/// A query operation, and the arguments it has so far, in declaration order.
///
/// The normalizer never asks which stage this is beyond applying its arguments,
/// so a stage added to the prelude needs no change here.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StageFn {
    spec: StageSpec,
    args: Vec<Value<'static>>,
    /// The application that supplied this stage value, when it crossed a
    /// definition boundary.
    site: Option<Site>,
}

/// The identity and arity of a stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageSpec {
    kind: arena::QueryNodeKind,
    arity: usize,
}

/// A join or set operation awaiting an operand.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CombineFn {
    Join {
        kind: crate::ir::JoinKind,
        args: Vec<Value<'static>>,
        site: Option<Site>,
    },
    Set {
        kind: crate::ir::SetKind,
        args: Vec<Value<'static>>,
        site: Option<Site>,
    },
    /// `markExists q on`, awaiting the query, the predicate, and the input.
    Exists {
        args: Vec<Value<'static>>,
        site: Option<Site>,
    },
}

impl CombineFn {
    fn arity(&self) -> usize {
        match self {
            CombineFn::Join { .. } => 3,
            CombineFn::Set { .. } => 2,
            CombineFn::Exists { .. } => 3,
        }
    }
}

/// A template awaiting its arguments.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TemplateFn {
    sql: String,
    kind: crate::check::TemplateKind,
    /// How many expression arguments it takes.
    arity: usize,
    /// A window template's specification, once it has arrived.
    spec: Option<Box<crate::checked::WinSpecChecked>>,
    ty: crate::core::ScalarType,
    args: Vec<crate::checked::CheckedExpr>,
    origin: Origin,
    /// The definition whose body this template is, and the instantiation of
    /// its signature at this use.
    ///
    /// A type hole reads both: the body names a variable of the signature and
    /// this is the type that variable got here. `None` for a `sql` written as
    /// an expression rather than as a definition body — there is no signature
    /// then, so a type hole has nothing to name.
    site: Option<(usize, usize)>,
    instance: crate::check::Instance,
}

/// An aggregate modifier awaiting its arguments.
///
/// The aggregate is a *value* (`expr agg expr ?g ?r a` is a type), so modifying one is
/// ordinary application: the arguments arrive one at a time and the rewrite
/// happens when the last one does. Storing them as `Value`s rather than as
/// finished expressions is what lets `over`'s first argument be a window spec.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AggModifierFn {
    pub(crate) kind: ModifierKind,
    pub(crate) args: Vec<Value<'static>>,
    /// `over`'s specification, once it has arrived.
    pub(crate) spec: Option<Box<crate::checked::WinSpecChecked>>,
    pub(crate) origin: Origin,
}

/// Which modifier this is. Three, not a name per aggregate function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModifierKind {
    Filtered,
    Distinct,
    Over,
}

impl AggModifierFn {
    /// How many *expression* arguments it takes. `over`'s window spec is not
    /// one: it arrives as its own value (`Value::WinSpec`) and is held apart,
    /// which is what lets `over { … }` be partially applied.
    pub(crate) fn arity(&self) -> usize {
        match self.kind {
            // `filtered p agg`.
            ModifierKind::Filtered => 2,
            ModifierKind::Distinct => 1,
            // `over spec agg`.
            ModifierKind::Over => 1,
        }
    }
}

/// The state of one definition's normalization.
///
/// Owned per attempt and threaded through the reduction, so two compilations
/// never share lowering state — the property a thread-local active set made
/// impossible.
pub(crate) struct Normalizer<'i, 'a> {
    /// The input lifetime and the value lifetime, so a value's syntax is tied to
    /// the workspace it came from.
    pub(crate) _marker: std::marker::PhantomData<&'a ()>,
    pub(crate) input: CompilerInput<'i>,
    /// The arena every node is constructed into.
    pub(crate) builder: arena::Builder,
    pub(crate) budget: budget::Budget,
    /// The definitions on the current normalization path.
    pub(crate) active: Vec<(usize, usize)>,
    /// Which definition's body is being normalized, so a node's site can name
    /// the definition it was written in.
    pub(crate) defining: usize,
    /// The module the syntax under normalization was written in.
    pub(crate) module: usize,
    /// The definition whose compilation started this reduction — the root, not
    /// the definition currently being inlined. `defining` is saved and restored
    /// around an inlined body; this is never changed, so a diagnostic can tell
    /// which frames belong to the program the reader wrote.
    pub(crate) root: (usize, usize),
    /// Where the expression being normalized is: the origin a construction
    /// The syntax being normalized, outermost first: every node of the typed
    /// core the reduction is currently inside. See [`Site`].
    pub(crate) sites: Vec<Site>,
    /// The application site that invoked the definition currently being
    /// reduced. Definitions such as the prelude's pipeline combinator create
    /// closures and primitives in their own module, but the checker records
    /// the resulting stage at the caller's application.
    pub(crate) definition_site: Option<Site>,
    /// Names handed out to `listMap`/`listFilter` element binders. Unique per
    /// normalization, so a nested list function cannot capture another's
    /// element.
    pub(crate) lambda_seq: usize,
    /// The bind parameters seen so far in this definition, in first-use order.
    /// The position is the index the SQL placeholder carries; a second use of a
    /// name reuses it, and a second *type* for one name is an error.
    pub(crate) params: Vec<(String, crate::core::ScalarType)>,
}

impl<'i, 'a> Normalizer<'i, 'a> {
    fn new(input: CompilerInput<'i>) -> Self {
        Normalizer {
            input,
            builder: arena::Builder::new(),
            budget: budget::Budget::new(),
            active: Vec::new(),
            defining: 0,
            module: 0,
            root: (0, 0),
            sites: Vec::new(),
            definition_site: None,
            lambda_seq: 0,
            params: Vec::new(),
            _marker: std::marker::PhantomData,
        }
    }

    /// The checker's typed facts for one node.
    ///
    /// By `ExprId`, which is exact: ids are numbered once per module parse, so
    /// within a module an id names exactly one expression. That is the whole
    /// lookup. It used to prefer a *span* and then fall back to walking a path of
    /// `ExprId`s through the definitions on the stack, and both were worse than the
    /// id they stood in for: a span is not unique (the tree keeps the last write for
    /// a repeated key span), and the path walk matched ids belonging to *other*
    /// modules, whose trees sit on the same stack because an imported combinator is
    /// applied to the caller's definitions. Either could return a node that was not
    /// this expression's, silently.
    ///
    /// `None` when the definition has no typed tree — a `sql` template or a
    /// primitive, whose signature is its type. Nothing is guessed there: a guess is
    /// exactly what a later reader cannot tell from an answer.
    pub(crate) fn typed(&self, module: usize, expr: &Expr) -> Option<crate::check::TypedExpr> {
        self.input.type_check().typed_node(module, expr.id).cloned()
    }

    /// Where normalization currently is.
    pub(crate) fn origin(&self) -> Origin {
        self.sites.last().map_or_else(
            || Origin::new(self.module, Span::default()),
            |site| site.origin(),
        )
    }

    /// Where to blame a failure for a **reader**: the innermost expression of
    /// the definition being compiled.
    ///
    /// `origin` follows the syntax under reduction, and reducing a prelude
    /// helper descends into that helper's body, so it can name a line of
    /// `prelude/scalar.cagara`. That location is stable on purpose — nodes use
    /// it for identity, which is what lets two uses of one query share a CTE —
    /// but it is the wrong file to show for a mistake the caller made. This is
    /// used only when a failure is being re-attributed, never to build a node.
    pub(crate) fn diag_origin(&self) -> Origin {
        self.sites
            .iter()
            .rev()
            .find(|site| (site.module, site.def) == self.root)
            .or_else(|| self.sites.last())
            .map_or_else(
                || Origin::new(self.module, Span::default()),
                |site| site.origin(),
            )
    }

    /// Whether `module` is the built-in prelude, read from its path rather than
    /// its index: a file compiled with `-- no prelude` shifts every index.
    pub(crate) fn is_prelude(&self, module: usize) -> bool {
        self.input.module(module).path() == std::path::Path::new(crate::workspace::PRELUDE_PATH)
    }

    /// Move a failure raised inside a prelude definition to the caller.
    ///
    /// A prelude body is where the *rule* is written; the expression that broke
    /// it is the caller's. The message and its fault class do not change, and a
    /// failure whose location is already outside the prelude (the caller's own
    /// argument, say) is left alone.
    pub(crate) fn rebase_prelude(&self, control: Control) -> Control {
        let prelude_failure = control
            .origin()
            .is_some_and(|origin| self.is_prelude(origin.module));
        if prelude_failure && !self.is_prelude(self.module) {
            control.rebased(self.diag_origin())
        } else {
            control
        }
    }

    /// The innermost frame that carries its own identity.
    pub(crate) fn call_site(&self) -> Option<&Site> {
        self.sites.iter().rev().find(|site| site.named)
    }

    /// The module and its syntax an argument of the application being
    /// reduced was written in.
    pub(crate) fn call_expr(&self) -> Result<&Expr, Control> {
        let site = self
            .sites
            .last()
            .ok_or_else(|| Control::unsupported(self.origin(), "no expression"))?;
        Ok(&self.input.module(site.module).def(site.def).body)
    }

    /// The module and expression an application argument was written in.
    ///
    /// `in [..] v` is the one operation whose list is not preceded by a
    /// template, so its items are converted at the call site.
    pub(crate) fn list_origin(&self) -> Result<(usize, &Expr), Control> {
        let site = self
            .call_site()
            .ok_or_else(|| Control::unsupported(self.origin(), "no call"))?;
        Ok((
            site.module,
            &self.input.module(site.module).def(site.def).body,
        ))
    }

    /// The module the expression being normalized was written in.
    pub(crate) fn call_module(&self) -> usize {
        self.sites.last().map_or(self.module, |site| site.module)
    }

    /// The `ExprId` of the expression being normalized.
    pub(crate) fn call_id(&self) -> u32 {
        self.sites.last().map_or(0, |site| site.id)
    }

    /// The definition a name denotes in the scope of the definition being
    /// normalized.
    ///
    /// The checker's resolutions are what the reduction normally reads, and
    /// they are recorded for every name a *use* reaches. A primitive
    /// definition's own body is not such a place — nothing applies
    /// `_&_ : ?a -> (?a -> ?b) -> b = x => f => f x` from inside it, and its
    /// spelling has no resolution — so this is the fallback: the scope the body
    /// was written in says what the name means.
    ///
    /// Only unambiguous definitions have a meaning without a use-site choice.
    pub(crate) fn scope_definition(&self, module: usize, name: &str) -> Option<(usize, usize)> {
        match self.input.module(module).scope().get(name)? {
            crate::workspace::Binding::Def(target_module, target_def) => {
                Some((*target_module, *target_def))
            }
            crate::workspace::Binding::Overloads(..) | crate::workspace::Binding::Module(_) => None,
        }
    }

    /// The checker's scalar type for the expression whose frame is innermost.
    ///
    /// This is the *application* being reduced — the node that applied a
    /// template — not the template's own declared body, which is why the
    /// stack is read rather than a definition.
    pub(crate) fn ty_at(&self, _origin: Origin) -> Option<crate::core::ScalarType> {
        let site = self.sites.last()?;
        self.input
            .type_check()
            .typed_node_at(site.module, site.span)
            .and_then(|node| node.ty())
    }

    /// The row the checker closed for a query-shaped expression.
    pub(crate) fn row(
        &self,
        module: usize,
        expr: &Expr,
    ) -> Option<Vec<(String, crate::core::ScalarType)>> {
        self.typed(module, expr).and_then(|node| node.row())
    }

    /// The scalar result declared by a template definition's selected scheme.
    ///
    /// The `sql` body itself has no useful scalar node type: its result type is
    /// attached to the definition scheme. Reading that fact is what preserves
    /// the date/timestamp distinction for overloaded templates.
    pub(crate) fn result_scalar(
        &self,
        module: usize,
        def: usize,
    ) -> Option<crate::core::ScalarType> {
        self.input.type_check().result_scalar(module, def)
    }

    /// A definition's declared arity: how many arrows its signature has.
    pub(crate) fn declared_arity(&self, module: usize, def: usize) -> usize {
        let mut count = 0;
        let mut ty = self.input.module(module).def(def).ty.as_ref();
        while let Some(cagara_syntax::ast::TypeExpr::Fun(_, rest)) = ty {
            count += 1;
            ty = Some(rest);
        }
        count
    }

    /// The declared result kind of a definition's `sql` template.
    pub(crate) fn declared_template_kind(
        &self,
        module: usize,
        def: usize,
    ) -> crate::check::TemplateKind {
        crate::check::declared_template_kind(self.input.module(module).def(def))
    }
}

/// One node of the typed core the reduction is inside.
///
/// A stage is *applied* by the definition whose body spells the application —
/// the prelude, for a primitive — and the checker recorded the application
/// there. So the node a reduction builds is identified by the innermost
/// application on the stack, and blamed where that application was written.
/// The frames in between matter too: a lambda is not an application, so an
/// application inside a lambda body belongs to the frame below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Site {
    pub(crate) module: usize,
    pub(crate) def: usize,
    pub(crate) id: u32,
    pub(crate) span: Span,
    /// Whether this frame carries its own identity.
    ///
    /// An expression that is another expression's *argument* does not: it is
    /// part of the enclosing application, and a record the checker made for it
    /// — the stage a lambda body applies — must not be mistaken for the
    /// application's. Everything else (a definition body, an applied query
    /// definition) does.
    pub(crate) named: bool,
    /// The expression this frame is part of: the application it is an argument
    /// of, or the body it is a definition of.
    ///
    /// `ExprId`s are unique only within the *parse* of one module — the prelude
    /// is parsed once and its `_&_` body carries the same id every time the
    /// prelude is imported — so a node is identified by its whole path, not by
    /// its id. The frame below names the parent, which is what makes the path.
    pub(crate) parent: Option<u32>,
}

impl Site {
    pub(crate) fn origin(&self) -> Origin {
        Origin::new(self.module, self.span)
    }
}

/// What normalizing one definition produced.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Lowered {
    pub(crate) query: arena::CompiledQuery,
}

impl Lowered {
    pub(crate) fn into_query(self) -> arena::CompiledQuery {
        self.query
    }
}

/// Normalize one definition's body to a query.
///
/// A query definition's scheme says its body is a query, so a body that reduces
/// to anything else is a capability gap: the checker said this is a query and
/// the normalizer could not build one.
pub(crate) fn definition(
    input: CompilerInput<'_>,
    module: usize,
    def: usize,
    body: &Expr,
) -> Result<Lowered, Control> {
    let mut normalizer = Normalizer::new(input);
    normalizer.defining = def;
    normalizer.module = module;
    normalizer.root = (module, def);
    let origin = Origin::new(module, body.span);
    normalizer.budget.enter(origin)?;
    normalizer.active.push((module, def));
    let value = normalizer.body_value(module, def, body, &Env::default());
    normalizer.active.pop();
    let Value::Query(root) = value? else {
        return Err(Control::unsupported(
            origin,
            "a query definition normalized to something that is not a query",
        ));
    };
    let builder = std::mem::replace(&mut normalizer.builder, arena::Builder::new());
    Ok(Lowered {
        query: builder.finish(root),
    })
}

/// The typed node at `path` in `tree`, when the body has one there.
///
/// The path is the chain of `ExprId`s from the body's own expression down, and
/// it is what identifies a node: an id alone does not, because one parse of the
/// prelude serves every module that imports it.
/// The path to the node with `id` inside one typed body: its ancestors' ids and
/// then its own.
/// A span moved `delta` bytes, clamped at the start of the text.
///
/// The checker records spans in the coordinates of the text it checked. That is
/// the current text for every definition except one the workspace kept through
/// a move (see [`crate::check::TypeCheck::def_shift`]), whose spans are off by
/// one offset for the whole definition.
pub(crate) fn moved(span: Span, delta: i64) -> Span {
    let at = |offset: u32| (i64::from(offset) + delta).max(0) as u32;
    Span {
        start: at(span.start),
        end: at(span.end),
    }
}
