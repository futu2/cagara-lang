//! The reduction rules: normalize a typed-core expression to a [`Value`], and
//! apply a value to an argument.
//!
//! [`Normalizer::value`] matches on the *expression*; [`Normalizer::apply`]
//! matches on the *value*. Nothing here matches on the shape of an enclosing
//! expression to decide what an operation means: an application is an
//! application, and what it builds is decided by the operation at the head of
//! it once its arguments have arrived.

use cagara_syntax::ast::{Expr, ExprKind, Lit};

use super::arena::{Kept, Projection, QueryNodeKind, Rewrite};
use super::scalar;
use super::{
    moved, BodyRef, Closure, CombineFn, Control, Env, Label, Normalizer, OrderedAggFn, Site,
    StageFn, StageSpec, TableFn, Value,
};
use crate::check::NodeRef;
use crate::check::{Resolved, TypedExpr};
use crate::checked::{CheckedExpr, CheckedExprNode};
use crate::core::{Error, Origin, ScalarType};

impl<'a> Normalizer<'a, 'a> {
    /// The value of one expression, under one environment.
    ///
    /// Every node pushes its frame, so the stack is exactly the path from the
    /// definition being normalized to the expression being reduced — which is
    /// what [`stage_site`](Self::stage_site) reads to find the application the
    /// checker recorded.
    pub(crate) fn value(
        &mut self,
        module: usize,
        expr: &'a Expr,
        env: &Env<'a>,
    ) -> Result<Value<'a>, Control> {
        let origin = Origin::new(module, expr.span);
        self.budget.spend(origin)?;
        let duplicate_frame = self.sites.last().is_some_and(|site| {
            site.module == module
                && site.def == self.defining
                && site.id == expr.id
                && site.span == expr.span
        });
        if !duplicate_frame {
            self.sites.push(Site {
                module,
                def: self.defining,
                id: expr.id,
                span: expr.span,
                named: true,
                parent: self.sites.last().map(|site| site.id),
            });
        }
        let result = self.value_at(module, expr, env);
        if !duplicate_frame {
            self.sites.pop();
        }
        result
    }

    fn value_at(
        &mut self,
        module: usize,
        expr: &'a Expr,
        env: &Env<'a>,
    ) -> Result<Value<'a>, Control> {
        let origin = Origin::new(module, expr.span);
        match &expr.kind {
            // `(e : ty)` is erased before this pass: the type was checked, and
            // the value is the value. It reaches here only when the ascription
            // is the *whole* expression, so the inner expression is reduced.
            ExprKind::Ascribe { expr: inner, .. } => self.value(module, inner, env),
            ExprKind::Field(side, column) => self.field(module, expr, *side, column),
            // A literal is a value the operations decide the meaning of. A
            // string literal in a `symbol` position names an affix or a column;
            // an int in a count position is a count; in an expression position
            // either is a constant. All three are the same value — a [`Label`] —
            // and the operation that consumes it says which: [`scalar_of`] is
            // what turns one back into an expression where one is wanted.
            ExprKind::Lit(Lit::Str(text)) => Ok(Value::Label(Label::text(text.clone()))),
            ExprKind::Lit(Lit::Int(value)) if Self::is_symbol_position(self, module, expr) => {
                Ok(Value::Label(Label::int(*value)))
            }
            ExprKind::Lit(Lit::Int(value)) => Ok(Value::Scalar(Box::new(CheckedExpr::lit(
                crate::ir::Lit::Int(*value),
                origin,
            )))),
            ExprKind::Lit(lit) => Ok(Value::Scalar(Box::new(CheckedExpr::lit(
                lit_of(lit),
                origin,
            )))),
            ExprKind::Name(_) | ExprKind::Proj(_, _) => self.name(module, expr, env),
            // A lambda is a function value, never applied: the application it
            // is part of supplies its arguments, and that application is the
            // frame below this one.
            ExprKind::Lambda(..) => self.lambda(module, expr, env),
            ExprKind::App(head, args) => {
                let mut value = self.value(module, head, env)?;
                for arg in args.iter() {
                    // An argument is part of this application, not an
                    // application of its own: its frame is not named, so a stage
                    // the checker recorded for a lambda body inside it is not
                    // mistaken for this one's.
                    let arg = self.argument(module, arg, env)?;
                    value = self.apply(value, arg)?;
                }
                Ok(value)
            }
            ExprKind::Case(_) => scalar::case(self, module, expr, env),
            ExprKind::Record(fields) => {
                // A record reaches normalization as a projection's fields, a
                // window specification, or an argument to a label-taking
                // operation. Its values are normalized here and its names travel
                // with them.
                let mut items = Vec::with_capacity(fields.len());
                let mut names = Vec::with_capacity(fields.len());
                for (name, field) in fields {
                    items.push(self.argument(module, field, env)?);
                    names.push(name.clone());
                }
                Ok(Value::Tuple {
                    items,
                    names: Some(names),
                })
            }
            ExprKind::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.argument(module, item, env)?);
                }
                Ok(Value::Tuple {
                    items: values,
                    names: None,
                })
            }
            // A template reached through a name is a *definition*: its own body
            // is normalized by `body_value`, which knows its declared arity and
            // kind. Reaching one here would be a `sql` written inline, which
            // the language does not have.
            ExprKind::Sql(sql) => scalar::template(self, module, expr, sql),
            ExprKind::Primitive(name) => scalar::primitive(self, module, expr, name),
            ExprKind::Error => Err(Control::unsupported(
                origin,
                "the checker rejected an expression the compiler accepted",
            )),
        }
    }

    /// One expression normalized as another's argument.
    ///
    /// The same reduction as [`value`](Self::value), with the one difference
    /// that matters to identity: the frame is not named, because the
    /// application it belongs to is the site a node is recorded at.
    fn argument(
        &mut self,
        module: usize,
        expr: &'a Expr,
        env: &Env<'a>,
    ) -> Result<Value<'a>, Control> {
        let origin = Origin::new(module, expr.span);
        self.budget.spend(origin)?;
        self.sites.push(Site {
            module,
            def: self.defining,
            id: expr.id,
            span: expr.span,
            named: false,
            parent: self.sites.last().map(|site| site.id),
        });
        let result = self.value_at(module, expr, env);
        self.sites.pop();
        result
    }

    /// A column reference. The type is the checker's for this occurrence; the
    /// row it belongs to is whatever the enclosing stage checked it against,
    /// and the arena verifies the column exists when that stage is built.
    fn field(
        &mut self,
        module: usize,
        expr: &'a Expr,
        side: cagara_syntax::ast::Side,
        column: &str,
    ) -> Result<Value<'a>, Control> {
        let origin = Origin::new(module, expr.span);
        let Some(ty) = self.ty(module, expr) else {
            return Err(Control::unsupported(
                origin,
                "a column reference without a checked type",
            ));
        };
        Ok(Value::Scalar(Box::new(CheckedExpr::column(
            side,
            column.to_string(),
            ty,
            origin,
        ))))
    }

    /// A lambda: a closure over the current environment.
    fn lambda(
        &mut self,
        module: usize,
        expr: &'a Expr,
        env: &Env<'a>,
    ) -> Result<Value<'a>, Control> {
        let mut params = Vec::new();
        let mut body = expr;
        while let ExprKind::Lambda(parameter, next) = &body.kind {
            // The annotation has already done its work: the checker fixed the
            // parameter's type with it, and a closure carries types, not source.
            params.push(parameter.name.clone());
            body = next;
        }
        Ok(Value::Closure(Box::new(Closure {
            params: std::sync::Arc::new(params),
            bound: 0,
            body: BodyRef {
                module,
                def: self.defining,
                expr: body,
            },
            env: std::sync::Arc::new(env.clone()),
            // Keep the application that is supplying this closure. The body
            // may construct a relational node after the lambda is reduced
            // away, and that node still belongs to this use site in the
            // checker's stage index.
            site: self.definition_site.or_else(|| self.call_site().copied()),
        })))
    }

    /// A name: a local binding, or the definition the checker resolved it to.
    ///
    /// This is where an alias disappears: an alias *is* its target, so
    /// following it is this call rather than a separate walk.
    fn name(&mut self, module: usize, expr: &'a Expr, env: &Env<'a>) -> Result<Value<'a>, Control> {
        let origin = Origin::new(module, expr.span);
        let label = match &expr.kind {
            ExprKind::Name(label) | ExprKind::Proj(_, label) => label,
            _ => {
                return Err(Control::unsupported(
                    origin,
                    "a projection has no local name",
                ))
            }
        };
        if let Some(value) = env.lookup(label) {
            if let Value::Scalar(expr) = value {
                for _ in 0..expr.node_count() {
                    self.budget.spend(origin)?;
                }
            }
            return Ok(value.clone());
        }
        match self.typed(module, expr) {
            Some(TypedExpr {
                resolved: Some(Resolved::Def((target_module, target_def))),
                choices,
                instance,
                ..
            }) => {
                let count = self.input.type_check().holes(target_module, target_def);
                let instance = instance.at_use(&env.instance);
                let callee_env = env.instantiate(&choices, count, instance).ok_or_else(|| {
                    Control::unsupported(
                        origin,
                        "missing overload choice for an instantiated helper",
                    )
                })?;
                self.definition(target_module, target_def, origin, &callee_env)
            }
            Some(TypedExpr {
                resolved:
                    Some(Resolved::Overloads {
                        module: target_module,
                        defs,
                    }),
                choices,
                ..
            }) => {
                // A direct overload set uses slot zero. Never try templates
                // until one lowers: equally shaped SQL templates can implement
                // different operations, e.g. integer and decimal averages.
                let Some(choice) = choices.first().filter(|u| u.hole == 0) else {
                    return Err(Control::unsupported(origin, "missing overload choice"));
                };
                let ((module, def), instance) = env
                    .resolve(choice)
                    .filter(|((m, d), _)| *m == target_module && defs.contains(d))
                    .ok_or_else(|| Control::unsupported(origin, "unresolved overload choice"))?;
                self.definition(module, def, origin, &Env::with_instance(instance))
            }
            // A body no use reaches — a primitive definition's own — has no
            // recorded resolution, so the name is looked up in the scope of the
            // definition being normalized, which is the scope it was written in.
            _ => match self.scope_definition(module, label) {
                Some((target_module, target_def)) => {
                    self.definition(target_module, target_def, origin, &Env::default())
                }
                None => Ok(Value::Name(label.clone())),
            },
        }
    }

    /// Normalize a definition's body.
    ///
    /// The budget charges the path; a definition already on it is a cycle, and
    /// is refused before the budget could only say "too deep".
    ///
    /// The *site* is restored afterwards: a definition normalizes to a value —
    /// a primitive's stage, a lambda, an alias's target — and applying that
    /// value is something the calling expression does. Leaving the callee's sites
    /// current would stamp the call in the caller with the callee's
    fn definition(
        &mut self,
        module: usize,
        def: usize,
        use_origin: Origin,
        env: &Env<'a>,
    ) -> Result<Value<'a>, Control> {
        let key = (module, def);
        if self.active.contains(&key) {
            let name = &self.input.module(module).def(def).name;
            return Err(Control::Program(
                crate::core::Error::new(format!(
                    "`{name}` refers to itself; recursion is not supported"
                ))
                .at(use_origin),
            ));
        }
        self.budget.enter(use_origin)?;
        self.active.push(key);
        let previous = std::mem::replace(&mut self.defining, def);
        let previous_site = self.definition_site;
        self.definition_site = self.application_site(use_origin);
        let body = &self.input.module(module).def(def).body;
        let result = self.body_value(module, def, body, env);
        self.definition_site = previous_site;
        self.defining = previous;
        self.active.pop();
        self.budget.leave();
        // A definition body is often the prelude's, and a rule failure there is
        // still the caller's to fix. (`apply` covers deferred lambda bodies;
        // this covers a body that is an application or an alias.)
        result.map_err(|control| self.rebase_prelude(control))
    }

    /// The value of a definition's declared body, by its form.
    ///
    /// A definition body carries its own identity: the body of a query
    /// definition is the query, and when that definition is a table or a stage
    /// application the node built here is blamed at this node.
    pub(crate) fn body_value(
        &mut self,
        module: usize,
        def: usize,
        body: &'a Expr,
        env: &Env<'a>,
    ) -> Result<Value<'a>, Control> {
        self.budget.spend(Origin::new(module, body.span))?;
        self.sites.push(Site {
            module,
            def,
            id: body.id,
            span: body.span,
            named: true,
            parent: None,
        });
        let result = match &body.kind {
            ExprKind::Primitive(name) => scalar::primitive(self, module, body, name),
            ExprKind::Sql(sql) => {
                scalar::template_value(self, module, body, sql, def, &env.instance)
            }
            // Any other body is an ordinary expression: an alias follows, a
            // lambda is a function value, an application is reduced.
            _ => self.value(module, body, env),
        };
        self.sites.pop();
        result
    }
    /// Apply one argument to a value: the single reduction step.
    ///
    /// A failure raised by a prelude helper is re-pointed at the caller here:
    /// the reduction is the one place every prelude body passes through, and the
    /// origin the constructor used is the helper's own line.
    pub(crate) fn apply(&mut self, value: Value<'a>, arg: Value<'a>) -> Result<Value<'a>, Control> {
        let result = self.apply_reduction(value, arg);
        result.map_err(|control| self.rebase_prelude(control))
    }

    fn apply_reduction(&mut self, value: Value<'a>, arg: Value<'a>) -> Result<Value<'a>, Control> {
        let origin = self.origin();
        self.budget.spend(origin)?;
        match value {
            Value::Closure(closure) => self.apply_closure(*closure, arg),
            Value::Lift { mut args, origin } => {
                args.push(arg);
                if args.len() < 2 {
                    return Ok(Value::Lift { args, origin });
                }
                self.saturated_lift(args, origin)
            }
            Value::ListOp {
                kind,
                mut args,
                origin,
            } => {
                args.push(arg);
                if args.len() < 2 {
                    return Ok(Value::ListOp { kind, args, origin });
                }
                self.saturated_list_op(kind, args, origin)
            }
            Value::Stage(stage) => self.apply_stage(*stage, arg),
            Value::Combine(combine) => self.apply_combine(*combine, arg),
            Value::Template(template) => scalar::apply_template(self, *template, arg),
            Value::AggModifier(m) => scalar::apply_agg_modifier(self, *m, arg),
            Value::Param { origin } => self.apply_param(arg, origin),
            Value::Table(table) => self.apply_table(&table.args, arg, table.origin),
            Value::Values { row, origin } => self.apply_values(arg, row, origin),
            // `sortKey "asc"`: the direction word is the first argument, and
            // the key is the second. A word that is not `asc`/`desc` is a
            // program error, not a compiler gap: the primitive accepts one of
            // two.
            Value::Direction {
                ascending: None,
                nulls_first,
                origin,
                ..
            } => direction_label(arg, nulls_first, origin),
            Value::Direction {
                ascending: Some(ascending),
                nulls_first,
                args,
                origin: _,
            } => {
                let key = self.as_expr(arg, self.call_module(), self.call_expr()?)?;
                let _ = args;
                Ok(Value::SortKey(Box::new(key), ascending, nulls_first))
            }
            // `nullsFirst key`: a sort key with its NULL placement moved. The
            // inner value must already be a `sortkey` — the checker enforces
            // that, which is what makes the direction mandatory.
            // `arrayAggBy [asc .ts] .id`: the key list first, then the value.
            Value::OrderedAgg(agg) if agg.keys.is_none() => {
                let args = agg.args;
                let origin = agg.origin;
                let Some(Value::Tuple { items, .. }) = Some(arg.clone()) else {
                    return Err(Control::unsupported(
                        origin,
                        "`arrayAggBy` takes a key list",
                    ));
                };
                let mut keys = Vec::with_capacity(items.len());
                for item in &items {
                    match item {
                        Value::SortKey(k, asc, _) => keys.push(((**k).clone(), *asc)),
                        other => {
                            return Err(Control::unsupported(
                                origin,
                                format!("`arrayAggBy` sorts by a key, not {}", value_class(other)),
                            ))
                        }
                    }
                }
                Ok(Value::OrderedAgg(Box::new(OrderedAggFn {
                    keys: Some(keys),
                    args,
                    origin,
                })))
            }
            Value::OrderedAgg(agg) if agg.keys.is_some() => {
                let keys = agg.keys.expect("guarded by is_some");
                let args = agg.args;
                let origin = agg.origin;
                let value = self.as_expr(arg, self.call_module(), self.call_expr()?)?;
                let _ = args;
                crate::checked::CheckedExpr::agg_template_ordered(
                    "CAGARA_ARRAY_AGG($1)",
                    vec![value],
                    keys,
                    self.ty_at(origin)
                        .unwrap_or(crate::core::ScalarType::Unknown),
                    origin,
                )
                .map(|e| Value::Scalar(Box::new(e)))
                .map_err(Control::Program)
            }
            Value::NullsFirst { args: _, origin } => match arg {
                Value::SortKey(key, ascending, _) => Ok(Value::SortKey(key, ascending, true)),
                other => Err(Control::unsupported(
                    origin,
                    format!(
                        "`nullsFirst` modifies a sort key, and this is {}",
                        value_class(&other)
                    ),
                )),
            },
            Value::Group { arg: None, origin } => {
                let key = self.as_expr(arg, self.call_module(), self.call_expr()?)?;
                CheckedExpr::group(key, origin)
                    .map(|e| Value::Scalar(Box::new(e)))
                    .map_err(Control::Program)
            }
            // `grouping "rollup"`: the shape word is the first argument and the
            // key is the second.
            Value::Grouping {
                shape: None,
                origin,
                ..
            } => grouping_shape(arg, origin),
            Value::Grouping {
                shape: Some(shape),
                arg: None,
                origin,
            } => {
                let key = self.as_expr(arg, self.call_module(), self.call_expr()?)?;
                CheckedExpr::grouping(shape, key, origin)
                    .map(|e| Value::Scalar(Box::new(e)))
                    .map_err(Control::Program)
            }
            Value::Membership {
                list: None,
                value,
                origin,
            } => {
                let (module, list) = self.list_origin()?;
                let Value::Tuple { items, .. } = &arg else {
                    return Err(Control::unsupported(origin, "`in` takes a list"));
                };
                let mut lowered = Vec::with_capacity(items.len());
                for item in items.iter() {
                    let item = self.as_expr(item.clone(), module, list)?;
                    lowered.push(item);
                }
                Ok(Value::Membership {
                    list: Some(lowered),
                    value,
                    origin,
                })
            }
            Value::Membership {
                list: Some(list),
                origin,
                ..
            } => {
                let value = self.as_expr(arg, self.call_module(), self.call_expr()?)?;
                CheckedExpr::in_(value, list, false, origin)
                    .map(|e| Value::Scalar(Box::new(e)))
                    .map_err(Control::Program)
            }
            // A name that reached application unbound: the lambda that applied
            // it did not receive its argument. On an accepted program the
            // closure carries it in the environment, so this is a capability
            // gap, not a wrong program.
            Value::Name(label) => Err(Control::unsupported(
                origin,
                format!("`{label}` was applied before it was given a value"),
            )),
            other => Err(Control::unsupported(
                origin,
                format!("this is not a function: it is {}", value_class(&other)),
            )),
        }
    }

    /// β-reduction.
    ///
    /// A curried lambda is one closure with every parameter listed, so binding
    /// the next parameter is the reduction step, and the body is normalized when
    /// the last one arrives — exactly as nested lambdas would reduce, one step
    /// at a time.
    /// `lift f x`: `nothing` stays `nothing`, `just v` becomes `just (f v)`.
    ///
    /// The SQL is `CASE WHEN x IS NULL THEN NULL ELSE f(x) END`, so the function
    /// never sees the NULL and the result is a `maybe` the caller has to handle
    /// — which is the whole point: one combinator instead of a nullable overload
    /// of every function that takes a value.
    fn saturated_lift(
        &mut self,
        args: Vec<Value<'a>>,
        origin: Origin,
    ) -> Result<Value<'a>, Control> {
        let [func, value] = <[Value<'a>; 2]>::try_from(args).map_err(|_| {
            Control::unsupported(origin, "`lift` needs a function and a `maybe` value")
        })?;
        let Value::Scalar(x) = value else {
            return Err(Control::unsupported(
                origin,
                format!("`lift` takes a `maybe` value, not {}", value_class(&value)),
            ));
        };
        let crate::core::ScalarType::Maybe(inner) = x.ty() else {
            return Err(Control::unsupported(
                origin,
                format!(
                    "`lift` needs a `maybe` value, and this is `{}`; it is the one that says \
                     how a missing value is handled",
                    x.ty()
                ),
            ));
        };
        let applied = self.apply(func, Value::Scalar(Box::new(x.view_as((**inner).clone()))))?;
        let Value::Scalar(y) = applied else {
            return Err(Control::unsupported(
                origin,
                format!(
                    "`lift` needs a function from an expression to an expression, and this one \
                     gives {}",
                    value_class(&applied)
                ),
            ));
        };
        let ty = crate::core::ScalarType::Maybe(Box::new(y.ty().clone()));
        let out = crate::checked::CheckedExpr::template(
            "CASE WHEN $1 IS NULL THEN NULL ELSE $2 END",
            vec![*x, *y],
            ty,
            origin,
        )
        .map_err(Control::Program)?;
        Ok(Value::Scalar(Box::new(out)))
    }

    /// `listMap f xs` / `listFilter p xs`: apply the compile-time function to a
    /// symbolic element, then hand the resulting body to the backend inside a
    /// list operation.
    ///
    /// The element is a **name**, not a column: it erases to a bare SQL
    /// identifier, and the backend binds it in a lambda (DuckDB) or substitutes
    /// it for `xs[i]` (PostgreSQL). That is why the body can read the enclosing
    /// row: the element is a value in the function's scope, and outer columns
    /// are still columns.
    ///
    /// The name is chosen here rather than by the backend because the body is
    /// already built; a candidate that an outer column already uses would be
    /// shadowed by the binder, so a collision is detected from the body's own
    /// column list and the function is applied again under the next name. The
    /// binders are unique per normalization, so nesting cannot capture either.
    fn saturated_list_op(
        &mut self,
        kind: crate::primitive::ListKind,
        args: Vec<Value<'a>>,
        _origin: Origin,
    ) -> Result<Value<'a>, Control> {
        // The call, not the primitive's prelude body: a refusal here is about
        // the list the user passed, and pointing at `primitive "__list:map"`
        // tells them nothing they can fix.
        let origin = self.origin();
        let operation = match kind {
            crate::primitive::ListKind::Map => "`listMap`",
            crate::primitive::ListKind::Filter => "`listFilter`",
            crate::primitive::ListKind::FlatMap => "`listFlatMap`",
        };
        let [func, list] = <[Value<'a>; 2]>::try_from(args).map_err(|_| {
            Control::unsupported(origin, format!("{operation} needs a function and a list"))
        })?;
        let list = self.as_expr(list, self.call_module(), self.call_expr()?)?;
        // A list literal's checked expression carries `Unknown`: its element
        // type is the checker's (it typed the literal from its items), and
        // normalization only needs the shape. The function body still knows its
        // own result type, so a map's result is precise; a filter's answer is
        // the input list, whose shape is all that is needed here.
        let elem = match list.ty() {
            ScalarType::List(inner) => (**inner).clone(),
            ScalarType::Unknown => ScalarType::Unknown,
            other => {
                return Err(Control::unsupported(
                    origin,
                    format!(
                        "{operation} needs a list, and this is `{other}`; a list is built by \
                         `arrayAgg`, a list literal, or `<>`"
                    ),
                ))
            }
        };
        let phase = list.phase();
        if matches!(phase, crate::ir::Phase::Agg | crate::ir::Phase::Win) {
            // A program error, not a compiler gap: moving the aggregate into its
            // own `agg` stage is the fix, and the reader can write it.
            return Err(Control::Program(
                Error::new(format!(
                    "{operation} needs a list that is already a column; this one is built by \
                     an aggregate or window in the same stage. Put `arrayAgg` in one `agg` \
                     and {operation} in the next stage, so the SQL can read the array \
                     from a column"
                ))
                .at(origin),
            ));
        }
        let list_columns = list.node().columns();
        let (body, name, index) = loop {
            self.lambda_seq += 1;
            let name = format!("cagara_elem_{}", self.lambda_seq);
            // PostgreSQL's lowering names the subquery's index column, and that
            // alias is in scope over the body and the list expression. It is
            // chosen here for the same reason the element is: a column of the
            // same name would be shadowed, and the list expression is read
            // inside the FROM that binds it.
            let index = format!("cagara_idx_{}", self.lambda_seq);
            let element = CheckedExpr::lambda_var(&name, elem.clone(), phase, origin);
            let applied = self.apply(func.clone(), Value::Scalar(Box::new(element)))?;
            // A mapped element is one expression; a flattened one is a list,
            // which the normalizer spells as a tuple until it is read as an
            // expression here.
            let body = match kind {
                crate::primitive::ListKind::FlatMap => {
                    self.as_expr(applied, self.call_module(), self.call_expr()?)?
                }
                _ => match applied {
                    Value::Scalar(body) => *body,
                    other => {
                        return Err(Control::unsupported(
                            origin,
                            format!(
                                "{operation} needs a function from an expression to an expression, \
                                 and this one gives {}",
                                value_class(&other)
                            ),
                        ))
                    }
                },
            };
            let body_columns = body.node().columns();
            let clashes = |c: &str| {
                body_columns.iter().any(|(_, n)| n == c) || list_columns.iter().any(|(_, n)| n == c)
            };
            if !clashes(&name) && !clashes(&index) {
                break (body, name, index);
            }
            // The body reads an outer column with the same name. Try the next
            // name; a wrong binder would silently change which value the body
            // sees, which is worse than one more application.
            if self.lambda_seq > 64 {
                return Err(Control::unsupported(
                    origin,
                    format!("{operation} could not find a name for its element that is not also a column"),
                ));
            }
        };
        let (sql, ty) = match kind {
            crate::primitive::ListKind::Map => (
                "CAGARA_LIST_MAP($1, $2, $3, $4)",
                ScalarType::List(Box::new(body.ty().clone())),
            ),
            crate::primitive::ListKind::Filter => {
                if !body.ty().is_bool() {
                    return Err(Control::unsupported(
                        origin,
                        format!(
                            "`listFilter` needs a predicate, and this one is `{}`; write \
                             `x => …` that answers `bool`",
                            body.ty()
                        ),
                    ));
                }
                (
                    "CAGARA_LIST_FILTER($1, $2, $3, $4)",
                    ScalarType::List(Box::new(elem)),
                )
            }
            crate::primitive::ListKind::FlatMap => {
                let ty = match body.ty() {
                    ty @ ScalarType::List(_) => ty.clone(),
                    // A list literal's normalizer type is `Unknown`; its shape
                    // is known from the checker, and the result is still a list.
                    ScalarType::Unknown => ScalarType::List(Box::new(ScalarType::Unknown)),
                    other => {
                        return Err(Control::unsupported(
                            origin,
                            format!(
                                "`listFlatMap` needs a function that returns a list, and this \
                                 one returns `{other}`; write `x => [x, …]` or `arrayAgg` \
                                 inside the body"
                            ),
                        ))
                    }
                };
                ("CAGARA_LIST_FLATMAP($1, $2, $3, $4)", ty)
            }
        };
        let param = CheckedExpr::lit(crate::ir::Lit::Str(name), origin);
        let index = CheckedExpr::lit(crate::ir::Lit::Str(index), origin);
        let out = CheckedExpr::template(sql, vec![list, body, param, index], ty, origin)?;
        Ok(Value::Scalar(Box::new(out)))
    }

    fn apply_closure(
        &mut self,
        closure: Closure<'a>,
        arg: Value<'a>,
    ) -> Result<Value<'a>, Control> {
        let origin = self.origin();
        let Some(parameter) = closure.params.get(closure.bound) else {
            return Err(Control::unsupported(
                origin,
                "a function was applied to more arguments than it takes",
            ));
        };
        let env = closure.env.bind(parameter, arg);
        let bound = closure.bound + 1;
        if bound < closure.params.len() {
            return Ok(Value::Closure(Box::new(Closure {
                params: closure.params,
                bound,
                body: closure.body,
                env: std::sync::Arc::new(env),
                site: closure.site,
            })));
        }
        let module = closure.body.module;
        let previous = std::mem::replace(&mut self.defining, closure.body.def);
        let key = (module, closure.body.def);
        let entered = if !self.active.contains(&key)
            && definition_reaches(
                self.input,
                module,
                closure.body.def,
                module,
                closure.body.def,
            ) {
            self.active.push(key);
            true
        } else {
            false
        };
        // The body is normalized as the definition that wrote the lambda: the
        // frames it pushes are that definition's nodes.
        let saved = self.sites.clone();
        if let Some(site) = closure.site {
            self.sites.push(site);
        }
        // Reducing a closure's body is where a chain of definitions becomes Rust
        // recursion — `value` → `apply` → `apply_closure` → `body_value` → `value`,
        // four frames per link — and it reached `body_value` directly, so the
        // budget charged by `definition` never saw it. A program whose definitions
        // each name the next is ordinary code, and 300 links aborted the compiler
        // with `fatal runtime error: stack overflow` instead of saying the chain is
        // too long to normalize.
        self.budget.enter(origin)?;
        let result = self.body_value(module, closure.body.def, closure.body.expr, &env);
        self.budget.leave();
        self.sites = saved;
        if entered {
            self.active.pop();
        }
        self.defining = previous;
        result
    }

    /// `values [{…}, …]`: literal rows and the row the checker closed.
    ///
    /// The argument is a list of records. The output columns and types are the
    /// checker's — an annotation may name them, and the records' own fields do
    /// when there is none — so the two orders are compared rather than assumed.
    fn apply_values(
        &mut self,
        arg: Value<'a>,
        row: Option<Vec<(String, crate::core::ScalarType)>>,
        origin: Origin,
    ) -> Result<Value<'a>, Control> {
        // The *application* frame, not `call_site`: `values` is usually written
        // inline as a pipeline's first argument, and an argument frame is
        // deliberately unnamed. Its own span is still the checked node whose
        // row is this call's result.
        let call_row = self.sites.last().and_then(|site| {
            self.input
                .type_check()
                .typed_node_at(site.module, site.span)
                .and_then(|node| node.row())
        });
        let call_origin = self.origin();
        let Some(columns) = call_row.or(row) else {
            return Err(Control::Program(
                Error::new(
                    "the columns of a `values` table are unknown; give its definition a closed \
                     type, e.g. `t : query { id = int } = values [{ id = 1 }]`",
                )
                .at(call_origin),
            ));
        };
        let names = columns
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let Value::Tuple { items, names: None } = arg else {
            return Err(Control::unsupported(
                origin,
                "`values` takes a list of records",
            ));
        };
        let mut rows = Vec::with_capacity(items.len());
        for item in &items {
            let Value::Tuple {
                items: fields,
                names: Some(field_names),
            } = item
            else {
                return Err(Control::unsupported(
                    origin,
                    "`values` takes a list of records",
                ));
            };
            if field_names != &names {
                let expected = names.join(", ");
                let found = field_names.join(", ");
                return Err(Control::Program(
                    Error::new(format!(
                        "a `values` row names the columns `{found}`, but the table's columns \
                         are `{expected}`; every row must name the same columns in the same \
                         order"
                    ))
                    .at(origin),
                ));
            }
            let mut expressions = Vec::with_capacity(fields.len());
            for (field, (_, ty)) in fields.iter().zip(columns.iter()) {
                expressions.push(self.value_field(field, ty.clone(), origin)?);
            }
            rows.push(expressions);
        }
        let site = NodeRef::new(call_origin.module, self.defining, self.call_id());
        self.builder
            .values(site, call_origin, Some(columns), rows)
            .map(Value::Query)
            .map_err(Control::Program)
    }

    /// One field of a `values` row: a constant with the column's type.
    ///
    /// A literal arrives as a label because its meaning is the consuming
    /// operation's; here the column type says what it is. Everything else is
    /// already an expression, and the SQL backend casts the ones whose natural
    /// type differs from the column's (a `nothing` whose `maybe ?a` was solved
    /// later) so the generated column has the declared type.
    fn value_field(
        &mut self,
        value: &Value<'a>,
        ty: crate::core::ScalarType,
        origin: Origin,
    ) -> Result<CheckedExpr, Control> {
        match value {
            Value::Label(label) => {
                scalar_of(&Value::Label(label.clone()), ty, origin).ok_or_else(|| {
                    Control::unsupported(origin, "a label where an expression is required")
                })
            }
            other => self.arg_expr(other, origin),
        }
    }

    /// `(param "name" : t)`: resolve the name against the run's parameters.
    ///
    /// The type is the ascription at the call site. A type the checker left
    /// open is a program error, not a guess: nothing sensible can be emitted for
    /// an `int` the source never said, and the checker leaves `param`'s result
    /// open rather than inventing one.
    ///
    /// Literal mode substitutes the supplied value as a literal of that type;
    /// bind mode keeps the use and numbers it. A value's *type* is checked here
    /// as well as at the use: `--param rows=abc` for an `int` is an error that
    /// names the flag, not a literal that reaches the server.
    fn apply_param(&mut self, arg: Value<'a>, origin: Origin) -> Result<Value<'a>, Control> {
        let Value::Label(label) = arg else {
            return Err(Control::unsupported(
                origin,
                "`param` takes its name as a string: write `(param \"name\" : t)`",
            ));
        };
        let name = label.text;
        let call_origin = self.origin();
        let ty = self
            .call_site()
            .and_then(|site| {
                self.input
                    .type_check()
                    .typed_node_at(site.module, site.span)
            })
            .and_then(|node| node.ty());
        let Some(ty) = ty.filter(|t| *t != ScalarType::Unknown && t.is_concrete()) else {
            return Err(Control::Program(
                Error::new(format!(
                    "a `param` needs a type the compiler can see; write `(param \"{name}\" : t)`"
                ))
                .at(call_origin),
            ));
        };
        // The slot is recorded in both modes: one name takes one type even when
        // the value is inlined, because the run supplies one value for it.
        let index = self.param_slot(&name, &ty, call_origin)?;
        if self.input.bind() {
            return Ok(Value::Scalar(Box::new(CheckedExpr::param(
                name,
                index,
                ty,
                call_origin,
            ))));
        }
        let Some(raw) = self.input.value(&name) else {
            return Err(Control::Program(
                Error::new(format!(
                    "parameter `{name}` has no value; pass `--param {name}=VALUE` or compile with `--bind`"
                ))
                .at(call_origin),
            ));
        };
        let lit = param_literal(&name, raw, &ty, call_origin)?;
        Ok(Value::Scalar(Box::new(CheckedExpr::lit_as(
            lit,
            ty,
            call_origin,
        ))))
    }

    /// The index of a bind parameter, assigning the next one when the name is
    /// new. One name takes one type: the host supplies one value, so two uses
    /// that disagree would be a query no value could satisfy.
    fn param_slot(&mut self, name: &str, ty: &ScalarType, origin: Origin) -> Result<u32, Control> {
        if let Some(at) = self.params.iter().position(|(n, _)| n == name) {
            let existing = &self.params[at].1;
            if existing != ty {
                return Err(Control::Program(
                    Error::new(format!(
                        "parameter `{name}` is used as `{existing}` and as `{ty}`; a parameter has one type"
                    ))
                    .at(origin),
                ));
            }
            return Ok(at as u32 + 1);
        }
        self.params.push((name.to_string(), ty.clone()));
        Ok(self.params.len() as u32)
    }

    /// `table "s" "t"`: two labels and the row the checker closed for the call.
    fn apply_table(
        &mut self,
        partial: &[Value<'static>],
        arg: Value<'a>,
        origin: Origin,
    ) -> Result<Value<'a>, Control> {
        // The row is the checker's answer for the table call, so it is looked up
        // at the expression this application belongs to — not at the primitive's
        // origin, which is the prelude.
        // The row the checker closed for the table call, found by the site of the
        // application that consumed the primitive value.
        let call_row = self.call_site().and_then(|site| {
            // Looked up through the module's span index rather than the
            // definition's own: that index is in the text's coordinates, and a
            // definition kept through a move recorded its spans in the
            // coordinates of the text it was parsed from.
            self.input
                .type_check()
                .typed_node_at(site.module, site.span)
                .and_then(|node| node.row())
        });
        let Value::Label(label) = arg else {
            return Err(Control::unsupported(
                origin,
                "`table` takes the schema and table name as strings",
            ));
        };
        let mut args = partial.to_vec();
        args.push(Value::Label(label));
        if args.len() < 2 {
            return Ok(Value::Table(Box::new(TableFn {
                args,
                row: call_row.clone(),
                origin,
            })));
        }
        let (Some(Value::Label(schema)), Some(Value::Label(name))) = (args.first(), args.get(1))
        else {
            return Err(Control::unsupported(
                origin,
                "`table` takes the schema and table name as strings",
            ));
        };
        let (schema, name) = (schema.text.clone(), name.text.clone());
        // The columns are the checker's row for the *use site's* table call, and
        // the use site is the call this reduction is part of — the primitive
        // itself lives in the prelude and has no row of its own.
        let row = call_row;
        let call_origin = self.origin();
        let site = NodeRef::new(call_origin.module, self.defining, self.call_id());
        self.builder
            .table(site, call_origin, schema, name, row)
            .map(Value::Query)
            .map_err(Control::Program)
    }

    /// Apply an argument to a stage waiting for its input. When the last
    /// argument arrives the stage constructs its relational node.
    fn apply_stage(&mut self, mut stage: StageFn, arg: Value<'a>) -> Result<Value<'a>, Control> {
        stage.args.push(own(&arg));
        if stage.args.len() < stage.spec.arity {
            return Ok(Value::Stage(Box::new(stage)));
        }
        let args = std::mem::take(&mut stage.args);
        self.build_stage(stage.spec, stage.site, args)
    }

    /// Apply an argument to a partially applied join or set operation.
    fn apply_combine(
        &mut self,
        mut combine: CombineFn,
        arg: Value<'a>,
    ) -> Result<Value<'a>, Control> {
        let collected = own(&arg);
        let args = match &mut combine {
            CombineFn::Join { args, .. }
            | CombineFn::Set { args, .. }
            | CombineFn::Exists { args, .. } => {
                args.push(collected);
                args.clone()
            }
        };
        if args.len() < combine.arity() {
            return Ok(Value::Combine(Box::new(combine)));
        }
        self.build_combine(combine, args)
    }

    // ── construction ────────────────────────────────────────────────────────

    /// Construct the relational node a saturated stage denotes.
    ///
    /// The arguments arrive in declaration order and the *last* one is the
    /// piped input: every stage in the prelude takes its subject last, so the
    /// pipeline operator supplies the query as the final argument.
    fn build_stage(
        &mut self,
        spec: StageSpec,
        operation_site: Option<Site>,
        args: Vec<Value<'static>>,
    ) -> Result<Value<'a>, Control> {
        let (origin, site) = self.stage_site(spec.kind, operation_site);
        let (input, arguments) = args
            .split_last()
            .ok_or_else(|| Control::unsupported(origin, "a stage with no arguments"))?;
        let Some(input) = input.as_query() else {
            return Err(Control::unsupported(
                origin,
                format!(
                    "`{:?}` takes a query as its input, and this is {}",
                    spec.kind,
                    value_class(input)
                ),
            ));
        };
        let built = match spec.kind {
            // `rename "to" "from" q`: `q & update { to = .from } & omit "from"`.
            //
            // Desugared rather than given an IR node, because those two stages say
            // exactly what a rename is and their SQL is already right. It is still
            // one *stage* to the reader, which is the point: the composition has
            // two traps this avoids — `update` appends a name the row does not
            // have, so a misspelled source would add a column instead of failing,
            // and renaming onto a name that already exists would overwrite it in
            // silence. Both are errors here.
            QueryNodeKind::Rename => {
                let (Some(Value::Label(to)), Some(Value::Label(from))) =
                    (arguments.first(), arguments.get(1))
                else {
                    return Err(Control::unsupported(
                        origin,
                        "`rename` takes the new name, then the old one",
                    ));
                };
                let (to, from) = (to.text.clone(), from.text.clone());
                let row = self.builder.node(input).row.clone();
                if !row.has(&from) {
                    let avail = row.names().join(", ");
                    return Err(Control::Program(
                        crate::core::Error::kinded(
                            crate::workspace::DiagKind::UnknownColumn,
                            format!("no column `{from}`; available: {avail}"),
                        )
                        .at(origin),
                    ));
                }
                if to != from && row.has(&to) {
                    let avail = row.names().join(", ");
                    return Err(Control::Program(
                        crate::core::Error::kinded(
                            crate::workspace::DiagKind::UnknownColumn,
                            format!(
                                "`{to}` is already a column; rename `{from}` to another name \
                                 (available: {avail})"
                            ),
                        )
                        .at(origin),
                    ));
                }
                let ty = row
                    .get(&from)
                    .cloned()
                    .unwrap_or(crate::core::ScalarType::Unknown);
                let column = crate::checked::CheckedExpr::column(
                    crate::ir::Side::Single,
                    from.clone(),
                    ty,
                    origin,
                );
                let updated = self.builder.project(
                    site,
                    origin,
                    input,
                    Projection::Update,
                    vec![(to, column)],
                )?;
                self.builder
                    .rewrite(site, origin, updated, Rewrite::Omit(from))
            }
            QueryNodeKind::Prefix | QueryNodeKind::Suffix | QueryNodeKind::Omit => {
                let Some(Value::Label(label)) = arguments.first() else {
                    return Err(Control::unsupported(
                        origin,
                        format!("`{:?}` takes a label", spec.kind),
                    ));
                };
                let rewrite = match spec.kind {
                    QueryNodeKind::Prefix => Rewrite::Rename {
                        affix: label.text.clone(),
                        prefix: true,
                    },
                    QueryNodeKind::Suffix => Rewrite::Rename {
                        affix: label.text.clone(),
                        prefix: false,
                    },
                    QueryNodeKind::Omit => Rewrite::Omit(label.text.clone()),
                    _ => unreachable!("the match above admits only the three rewrites"),
                };
                self.builder.rewrite(site, origin, input, rewrite)
            }
            QueryNodeKind::Present => {
                // The witness is the field reference itself, so it arrives as a
                // checked column expression rather than a label. `keep_row`
                // builds `k IS NOT NULL` from that same occurrence and takes the
                // refined row from `RowType::present`, the checker's own former.
                let Some(column) = arguments.first() else {
                    return self.wrong_argument(origin, "a nullable column");
                };
                let column = self.arg_expr(column, origin)?;
                self.builder
                    .keep_row(site, origin, input, Kept::Present(column))
            }
            QueryNodeKind::Unnest => {
                let Some(list) = arguments.first() else {
                    return self.wrong_argument(origin, "a list");
                };
                let list = self.arg_expr(list, origin)?;
                self.builder
                    .keep_row(site, origin, input, Kept::Unnest(list))
            }
            QueryNodeKind::Where => {
                let Some(predicate) = arguments.first() else {
                    return self.wrong_argument(origin, "a predicate");
                };
                let predicate = self.arg_expr(predicate, origin)?;
                self.builder
                    .keep_row(site, origin, input, Kept::Filter(predicate))
            }
            QueryNodeKind::Order => {
                let Some(Value::Tuple { items, .. }) = arguments.first() else {
                    return self.wrong_argument(origin, "a list of sort keys");
                };
                let mut keys = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Value::SortKey(expr, ascending, nulls_first) => {
                            // `nullsFirst (asc .m)` is two keys: `desc (isNull
                            // .m)` puts the NULLs first, then `asc .m` sorts what
                            // is left. That is the spelling a reader would have
                            // had to work out, and it is what this expands to —
                            // no new clause, so no new dialect support.
                            if *nulls_first {
                                let is_null = crate::checked::CheckedExpr::template(
                                    "$1 IS NULL",
                                    vec![(**expr).clone()],
                                    crate::core::ScalarType::Bool,
                                    expr.origin(),
                                )
                                .map_err(Control::Program)?;
                                keys.push((is_null, false));
                            }
                            keys.push(((**expr).clone(), *ascending));
                        }
                        Value::Scalar(expr) => keys.push(((**expr).clone(), true)),
                        other => {
                            return Err(Control::unsupported(
                                origin,
                                format!("`order` cannot sort by {}", value_class(other)),
                            ))
                        }
                    }
                }
                self.builder
                    .keep_row(site, origin, input, Kept::Order(keys))
            }
            QueryNodeKind::Limit | QueryNodeKind::Offset => {
                let Some(count) = arguments.first() else {
                    return self.wrong_argument(origin, "a count");
                };
                let count = self.as_count(
                    count,
                    origin,
                    if spec.kind == QueryNodeKind::Limit {
                        "limit"
                    } else {
                        "offset"
                    },
                )?;
                let kept = if spec.kind == QueryNodeKind::Limit {
                    Kept::Limit(count)
                } else {
                    Kept::Offset(count)
                };
                self.builder.keep_row(site, origin, input, kept)
            }
            QueryNodeKind::Distinct => self.builder.keep_row(site, origin, input, Kept::Distinct),
            QueryNodeKind::Select | QueryNodeKind::Update | QueryNodeKind::Agg => {
                let Some(fields) = arguments.first() else {
                    return self.wrong_argument(origin, "a record of fields");
                };
                let fields = self.projection_fields(origin, fields)?;
                let projection = match spec.kind {
                    QueryNodeKind::Select => Projection::Select,
                    QueryNodeKind::Update => Projection::Update,
                    _ => Projection::Agg,
                };
                self.builder
                    .project(site, origin, input, projection, fields)
            }
            QueryNodeKind::Table | QueryNodeKind::Values => {
                return Err(Control::unsupported(
                    origin,
                    "a table literal is not a pipeline stage",
                ))
            }
            QueryNodeKind::Join(_) | QueryNodeKind::Set(_) | QueryNodeKind::MarkExists => {
                return Err(Control::unsupported(
                    origin,
                    "a join, set operation or `markExists` is not a pipeline stage",
                ))
            }
        };
        built.map(Value::Query).map_err(Control::Program)
    }

    /// A list literal as an expression: `select { xs = [1, 2] }`.
    ///
    /// The list is written as an intrinsic rather than as a SQL literal here,
    /// because its spelling is the target's business: `ARRAY[1, 2]` on
    /// ANSI, PostgreSQL, DuckDB, Materialize and RisingWave, and a refusal on a
    /// dialect that has no array
    /// type. `list` is a *value* type, so the element type comes from the
    /// checker and this node only orders the parts.
    fn list_expr(&self, items: &[Value<'a>], origin: Origin) -> Result<CheckedExpr, Control> {
        if items.is_empty() {
            // A *program* error, not a capability gap. `unsupported` here made the
            // report read `internal error in `q``, which tells the reader the
            // compiler is broken — it is not, and there is nothing to fix in it.
            // The language simply has no way to write an empty list with a type:
            // `[]` says nothing about what it holds, and no annotation position
            // takes one. Naming the alternative is what makes the refusal usable.
            return Err(Control::Program(
                Error::new(
                    "an empty list has no element type, and there is no way to \
                     annotate one — build it with `arrayAgg` over no rows, or write \
                     the list with an element",
                )
                .at(origin),
            ));
        }
        let mut args = Vec::with_capacity(items.len());
        for item in items {
            args.push(self.arg_expr(item, origin)?);
        }
        let marks: Vec<String> = (1..=args.len()).map(|i| format!("${i}")).collect();
        // The type of a list expression is the checker's business; the
        // normalizer only needs *a* type, and `Unknown` is what a constructor
        // that cannot name one uses (see `ScalarType::Unknown`).
        CheckedExpr::template(
            format!("CAGARA_LIST({})", marks.join(", ")),
            args,
            crate::core::ScalarType::Unknown,
            origin,
        )
        .map_err(Control::Program)
    }

    /// An accumulated argument as an expression: a literal is still a
    /// literal, so it is built here, and the phase a stage needs is the one
    /// the checker already gave the expression the operation consumes — a
    /// literal is `const` until it is measured against that expression's
    /// own phase. See [`rephase`].
    fn arg_expr(&self, value: &Value<'a>, origin: Origin) -> Result<CheckedExpr, Control> {
        if let Value::Tuple { items, names: None } = value {
            return self.list_expr(items, origin);
        }
        match value {
            Value::Scalar(expr) => Ok((**expr).clone()),
            Value::Label(label) => {
                let expr = scalar_of(&Value::Label(label.clone()), ScalarType::Unknown, origin)
                    .ok_or_else(|| {
                        Control::unsupported(origin, "a label where an expression is required")
                    })?;
                Ok(match self.call_site_phase() {
                    Some(phase) => rephase(expr, phase),
                    None => expr,
                })
            }
            // A sort key is the one non-expression a user reaches for often, because
            // `order` and a window spec take `[asc .k]` and `select` looks like the
            // same kind of list. It arrives here as an unsupported *argument*, which
            // renders as "internal error in `q`" — the one phrasing a user cannot act
            // on. `partition` got this treatment already; every expression position
            // gets it now, at the point where the wrong kind is refused.
            Value::SortKey(..) => Err(Control::Program(
                crate::core::Error::new(
                    "a sort key is not an expression: `asc`/`desc` are only for `order` and a \
                     window spec's `order`. Write the column itself here — `[asc .age]` is \
                     `order [asc .age]`, and `.age` is the value",
                )
                .at(origin),
            )),
            other => Err(Control::unsupported(
                origin,
                format!(
                    "this argument is not an expression: it is {}",
                    value_class(other)
                ),
            )),
        }
    }

    fn wrong_argument<T>(&self, origin: Origin, what: &str) -> Result<T, Control> {
        Err(Control::unsupported(
            origin,
            format!("this stage takes {what}"),
        ))
    }

    /// A projection's fields: the record's values, named by the record the
    /// checker typed. Both come from the same argument, so an output row cannot
    /// be paired with another projection's fields.
    fn projection_fields(
        &mut self,
        origin: Origin,
        record: &Value<'a>,
    ) -> Result<Vec<(String, CheckedExpr)>, Control> {
        let Value::Tuple { items, names } = record else {
            return self.wrong_argument(origin, "a record of fields");
        };
        let Some(names) = names.clone() else {
            return self.wrong_argument(origin, "a record of fields");
        };
        let mut expressions = Vec::with_capacity(items.len());
        for value in items.iter() {
            expressions.push(self.arg_expr(value, origin)?);
        }
        if names.len() != expressions.len() {
            return Err(Control::unsupported(
                origin,
                "a projection has fewer names than fields",
            ));
        }
        Ok(names.into_iter().zip(expressions).collect())
    }

    /// Construct the node a saturated join or set operation denotes.
    fn build_combine(
        &mut self,
        combine: CombineFn,
        args: Vec<Value<'static>>,
    ) -> Result<Value<'a>, Control> {
        let operation_site = match &combine {
            CombineFn::Join { site, .. }
            | CombineFn::Set { site, .. }
            | CombineFn::Exists { site, .. } => *site,
        };
        let (origin, site) = self.stage_site(
            match &combine {
                CombineFn::Join { kind, .. } => QueryNodeKind::Join(*kind),
                CombineFn::Set { kind, .. } => QueryNodeKind::Set(*kind),
                CombineFn::Exists { .. } => QueryNodeKind::MarkExists,
            },
            operation_site,
        );
        match combine {
            CombineFn::Exists { .. } => {
                // `markExists` is `query ?s -> expr ?g (join r s) bool -> query ?r`,
                // the same shape as a join: the joined query first, the predicate
                // second, the piped input last.
                let Some(Value::Query(joined)) = args.first() else {
                    return Err(Control::unsupported(origin, "`markExists` takes a query"));
                };
                let Some(Value::Scalar(on)) = args.get(1) else {
                    return Err(Control::unsupported(
                        origin,
                        "`markExists` takes a query and a predicate",
                    ));
                };
                let Some(Value::Query(input)) = args.get(2) else {
                    return Err(Control::unsupported(
                        origin,
                        "`markExists` needs its piped input",
                    ));
                };
                let (joined, on, input) = (*joined, on.clone(), *input);
                self.builder
                    .mark_exists(site, origin, input, joined, (*on).clone())
                    .map(Value::Query)
                    .map_err(Control::Program)
            }
            CombineFn::Join { kind, .. } => {
                // `innerJoin` is `query ?s -> expr ?g (join r s) bool -> query ?r`,
                // so the joined input arrives first, the predicate second, and
                // the piped input last.
                let Some(Value::Query(joined)) = args.first() else {
                    return Err(Control::unsupported(origin, "a join takes a query"));
                };
                let Some(Value::Scalar(on)) = args.get(1) else {
                    return Err(Control::unsupported(
                        origin,
                        "a join takes a query and a predicate",
                    ));
                };
                let Some(Value::Query(input)) = args.get(2) else {
                    return Err(Control::unsupported(origin, "a join needs its piped input"));
                };
                let (joined, on, input) = (*joined, on.clone(), *input);
                self.builder
                    .join(site, origin, kind, input, joined, (*on).clone())
                    .map(Value::Query)
                    .map_err(Control::Program)
            }
            CombineFn::Set { kind, .. } => {
                // Subject-last, like every other stage: `except r q` reads
                // "except `r`, from `q`", so the *last* argument — the query
                // the pipeline supplies — is the left operand. Taking the
                // first argument instead made `q & except r` return the
                // complement of what was asked for, which only `except` and
                // `intersect` could reveal (`union` is symmetric).
                let (Some(Value::Query(right)), Some(Value::Query(left))) =
                    (args.first(), args.get(1))
                else {
                    return Err(Control::unsupported(
                        origin,
                        "a set operation takes two queries",
                    ));
                };
                let (left, right) = (*left, *right);
                self.builder
                    .set(site, origin, kind, left, right)
                    .map(Value::Query)
                    .map_err(Control::Program)
            }
        }
    }

    /// Where an operation's node is written, and its identity.
    ///
    /// A stage is applied by a *definition* — the prelude, when the stage is a
    /// primitive, which is why this cannot simply read the current site: a
    /// primitive's own body is the prelude's. The checker records one
    /// `RowStageView` per application, stamped with the definition the
    /// application was written in and the application's `ExprId`, and that
    /// record is what this returns — in particular its `span`, because a stage
    /// reached through a helper must be blamed where the helper wrote it, not
    /// where the helper was called.
    ///
    /// The lookup is by kind and expression: the checker recorded the
    /// application under the definition whose body spells it, stamped with the
    /// application's `ExprId`. The innermost *named* frame is that application —
    /// a lambda or an argument does not name one — so the record is found by
    /// walking the stack outwards and taking the first stage of this kind
    /// recorded at a named frame.
    ///
    /// When there is no record — a stage the checker did not record, which on
    /// an accepted program does not happen — the innermost named frame is the
    /// best available answer for both the origin and the identity.
    fn stage_site(&self, kind: QueryNodeKind, operation_site: Option<Site>) -> (Origin, NodeRef) {
        if let Some(site) = operation_site {
            // The primitive name and its application share a source span in
            // the syntax walk but receive distinct expression ids. The
            // checker stamps the application (the parent of the name frame),
            // so use that id for the stable node identity.
            let operation_id = site.parent.unwrap_or(site.id);
            let node = NodeRef::new(site.module, site.def, operation_id);
            if let Some(stage) = self
                .input
                .type_check()
                .row_stages(site.module, site.def)
                .find(|stage| stage.node == node && kind_of_stage(stage.kind) == kind)
            {
                let tc = self.input.type_check();
                // The span was recorded while checking the definition that
                // wrote this stage — which is the definition `stage.node`
                // names, and may be another module's when a helper is inlined.
                let shift = tc.def_shift(stage.node.definition_module, stage.node.definition);
                let span = tc
                    .typed_node(site.module, operation_id)
                    .map_or(stage.span, |typed| typed.span);
                return (
                    Origin::new(stage.node.definition_module, moved(span, shift)),
                    stage.node,
                );
            }
            if matches!(kind, QueryNodeKind::Join(_) | QueryNodeKind::Set(_)) {
                if let Some(combine) = self
                    .input
                    .type_check()
                    .typed_node(site.module, operation_id)
                    .and_then(|node| node.combine.as_ref())
                {
                    let tc = self.input.type_check();
                    let shift = tc.def_shift(site.module, site.def);
                    let span = tc
                        .typed_node(site.module, operation_id)
                        .map_or(site.span, |typed| typed.span);
                    return (Origin::new(site.module, moved(span, shift)), combine.node);
                }
            }
        }
        for site in self.sites.iter().rev().filter(|site| site.named) {
            let found = self
                .input
                .type_check()
                .row_stages(site.module, site.def)
                .find(|stage| stage.site == site.id && kind_of_stage(stage.kind) == kind);
            if let Some(stage) = found {
                let tc = self.input.type_check();
                let shift = tc.def_shift(stage.node.definition_module, stage.node.definition);
                return (
                    Origin::new(stage.node.definition_module, moved(stage.span, shift)),
                    stage.node,
                );
            }
        }
        match self.call_site() {
            Some(site) => (site.origin(), NodeRef::new(site.module, site.def, site.id)),
            None => {
                let origin = self.origin();
                (origin, NodeRef::new(origin.module, self.defining, 0))
            }
        }
    }

    /// The enclosing application at a definition use. The innermost frame is
    /// normally the name being resolved; the application frame is its parent
    /// and is the identity recorded by the checker for stages and combines.
    fn application_site(&self, use_origin: Origin) -> Option<Site> {
        self.sites
            .iter()
            .rev()
            .find(|site| site.origin() == use_origin)
            .or_else(|| {
                self.sites.iter().rev().find(|site| {
                    site.span.start <= use_origin.span.start && site.span.end >= use_origin.span.end
                })
            })
            .copied()
    }

    // ── facts ───────────────────────────────────────────────────────────────

    /// Whether the checker typed this occurrence as a label.
    ///
    /// A `symbol` argument — an affix, a column to drop, a value wrapper — and
    /// an int in a count position are the same thing to the checker: a type
    /// that is not a scalar at all. Asking the checker rather than the template
    /// is what keeps `limit 2` and `select { n = 2 }` apart without either
    /// operation being recognised by name.
    fn is_symbol_position(&self, module: usize, expr: &Expr) -> bool {
        self.typed(module, expr)
            .is_some_and(|node| node.ty().is_none())
    }

    /// The phase of the expression the application being reduced was written
    /// at.
    ///
    /// An argument's phase is the checker's, but the *place* the operation
    /// sits in decides what a constant is allowed to be: the same literal is
    /// row phase in `where` and aggregate phase in `agg`, and only the
    /// application knows which. That is the fact [`rephase`] reads.
    pub(crate) fn call_site_phase(&self) -> Option<crate::ir::Phase> {
        let site = self.sites.last()?;
        self.input
            .type_check()
            .typed_node_at(site.module, site.span)
            .and_then(|node| node.scalar_phase())
    }

    /// An argument as a checked expression.
    ///
    /// Most arguments already are one. A literal is a [`Label`], because a
    /// literal's *meaning* is the operation's to decide, so it becomes an
    /// expression again here with the type the checker gave this occurrence.
    pub(crate) fn as_expr(
        &self,
        value: Value<'a>,
        module: usize,
        expr: &Expr,
    ) -> Result<CheckedExpr, Control> {
        let origin = Origin::new(module, expr.span);
        if let Value::Tuple { items, names: None } = &value {
            return self.list_expr(items, origin);
        }
        match value {
            Value::Scalar(checked) => Ok(*checked),
            Value::Label(label) => {
                let ty = self.ty(module, expr).unwrap_or(ScalarType::Unknown);
                let built = scalar_of(&Value::Label(label), ty, origin).ok_or_else(|| {
                    Control::unsupported(origin, "a label where an expression is required")
                })?;
                Ok(match self.call_site_phase() {
                    Some(phase) => rephase(built, phase),
                    None => built,
                })
            }
            other => Err(Control::unsupported(
                origin,
                format!(
                    "this argument is not an expression: it is {}",
                    value_class(&other)
                ),
            )),
        }
    }

    /// A value as a count: an int literal, or a `symbol` parameter bound to
    /// one.
    pub(crate) fn as_count(
        &self,
        value: &Value<'a>,
        origin: Origin,
        operation: &str,
    ) -> Result<i64, Control> {
        let invalid = |at| {
            Control::Program(crate::core::Error::new(format!("{operation} expects an int")).at(at))
        };
        match value {
            Value::Label(label) => {
                if let Some(int) = label.int {
                    return Ok(int);
                }
                label.text.parse().map_err(|_| invalid(origin))
            }
            // A literal that occurs in a closed checker application can be
            // typed as an ordinary scalar rather than a symbol. Counts still
            // consume the literal value, so accept that representation too.
            Value::Scalar(expr) => {
                let (_, _, node, _) = expr.clone().into_parts();
                match node {
                    CheckedExprNode::Lit(crate::ir::Lit::Int(value)) => Ok(value),
                    // A constant expression: `limit (2 + 3)`. The arithmetic is
                    // over literals, so it folds here rather than becoming a
                    // parameter of the SQL — `LIMIT 5` is what the reader meant,
                    // and a target that wants a literal gets one.
                    CheckedExprNode::Template { sql, args } => {
                        let values = args
                            .iter()
                            .map(|a| match a.node() {
                                CheckedExprNode::Lit(crate::ir::Lit::Int(v)) => Some(*v),
                                _ => None,
                            })
                            .collect::<Option<Vec<i64>>>();
                        let Some(values) = values else {
                            return Err(invalid(expr.origin()));
                        };
                        fold_int(&sql, &values).ok_or_else(|| invalid(expr.origin()))
                    }
                    _ => Err(invalid(expr.origin())),
                }
            }
            _ => Err(invalid(origin)),
        }
    }
    pub(crate) fn ty(&self, module: usize, expr: &Expr) -> Option<ScalarType> {
        self.ty_at(Origin::new(module, expr.span))
    }
}

/// Fold an integer template over literal arguments: `$1 + $2` with 2 and 3 is 5.
///
/// Only the four operations and negation, because those are what a count is
/// written with and each one is exact on `i64` or checked below. A template that
/// is anything else — a function call, a string, an operator whose arguments are
/// not both literal — returns `None`, which the caller reports as "expects an
/// int". Division is checked for zero rather than panicking.
pub(crate) fn fold_int(sql: &str, args: &[i64]) -> Option<i64> {
    // `-(x)` / `-$1`: a negation, which the parser writes as a template too.
    if let Some(rest) = sql.trim().strip_prefix('-') {
        let inner = rest
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')')
            .trim();
        let k: usize = inner.strip_prefix('$')?.parse().ok()?;
        return args.get(k.checked_sub(1)?).copied().map(|v: i64| -v);
    }
    for op in [" + ", " - ", " * "] {
        if let Some((l, r)) = sql.split_once(op) {
            let la: usize = l.trim().strip_prefix('$')?.parse().ok()?;
            let ra: usize = r.trim().strip_prefix('$')?.parse().ok()?;
            let (lv, rv) = (
                args.get(la.checked_sub(1)?).copied()?,
                args.get(ra.checked_sub(1)?).copied()?,
            );
            return match op {
                " + " => lv.checked_add(rv),
                " - " => lv.checked_sub(rv),
                _ => lv.checked_mul(rv),
            };
        }
    }
    // `a / b` reaches here as `CAGARA_IDIV($1, $2)` — the template the operator
    // is defined with, not the surface spelling.
    if let Some(rest) = sql.strip_prefix("CAGARA_IDIV(") {
        let inner = rest.trim_end_matches(')');
        let (l, r) = inner.split_once(',')?;
        let la: usize = l.trim().strip_prefix('$')?.parse().ok()?;
        let ra: usize = r.trim().strip_prefix('$')?.parse().ok()?;
        let (lv, rv) = (
            args.get(la.checked_sub(1)?).copied()?,
            args.get(ra.checked_sub(1)?).copied()?,
        );
        return (rv != 0).then(|| lv / rv);
    }
    if let Some((l, r)) = sql.split_once(" / ") {
        let la: usize = l.trim().strip_prefix('$')?.parse().ok()?;
        let ra: usize = r.trim().strip_prefix('$')?.parse().ok()?;
        let (lv, rv) = (
            args.get(la.checked_sub(1)?).copied()?,
            args.get(ra.checked_sub(1)?).copied()?,
        );
        return (rv != 0).then(|| lv / rv);
    }
    None
}

/// Whether expanding a definition can reach itself through resolved names.
///
/// Only genuinely recursive lambda bodies need to stay active while reduced.
/// A non-recursive combinator such as the prelude's `_&_` may be applied again
/// by a function argument, and treating that ordinary higher-order expansion
/// as recursion rejects valid pipelines.
///
/// A **worklist, not a recursive walk**. This answers a reachability question over
/// the definition graph, and that graph is as long as the program — a chain of
/// definitions each naming the next is ordinary code, not a pathological input.
/// Recursing one Rust frame per link made the depth of the user's program the depth
/// of the compiler's stack: 300 links aborted the process with
/// `fatal runtime error: stack overflow` instead of compiling or reporting
/// anything. The expression walk below still recurses, and is bounded by the
/// nesting the parser already limits.
fn definition_reaches(
    input: crate::compile::CompilerInput<'_>,
    module: usize,
    def: usize,
    target_module: usize,
    target_def: usize,
) -> bool {
    /// The definitions named anywhere inside one expression's tree.
    fn named(
        input: crate::compile::CompilerInput<'_>,
        module: usize,
        expr: &Expr,
        out: &mut Vec<(usize, usize)>,
    ) {
        if matches!(expr.kind, ExprKind::Name(_) | ExprKind::Proj(_, _)) {
            match input.type_check().resolution(module, expr.id) {
                Some(Resolved::Def(next)) => out.push(*next),
                Some(Resolved::Overloads { module, defs }) => {
                    for def in defs {
                        out.push((*module, *def));
                    }
                }
                _ => {}
            }
        }
        for child in crate::check::child_exprs(expr) {
            named(input, module, child, out);
        }
    }

    // The definition being expanded is the *start*, not a candidate: the question
    // is whether its body names it again, directly or through other definitions.
    // It is in `seen` so a cycle back to it is not expanded twice.
    let mut seen: Vec<(usize, usize)> = vec![(module, def)];
    let mut pending: Vec<(usize, usize)> = Vec::new();
    named(
        input,
        module,
        &input.module(module).def(def).body,
        &mut pending,
    );
    while let Some(next) = pending.pop() {
        if next == (target_module, target_def) {
            return true;
        }
        if seen.contains(&next) {
            continue;
        }
        seen.push(next);
        let (next_module, next_def) = next;
        named(
            input,
            next_module,
            &input.module(next_module).def(next_def).body,
            &mut pending,
        );
    }
    false
}
/// The literal a supplied parameter value stands for, at the type the use gave
/// it.
///
/// Only the types a literal can spell are accepted: a value supplied on the
/// command line is text, and text has no `list`, `json`, `maybe` or `decimal`
/// spelling here. Those are exactly the parameters `--bind` exists for.
/// The shortest text that round-trips a finite `f64`, with a decimal point
/// before an exponent.
///
/// The value reaches SQL as `Expr::Number`, so its text is a SQL literal, not
/// the CLI spelling: `--param p=1e5` and `--param p=100000` must name the same
/// value, and `format!("{value:?}")` gives the shortest round-trip form.
/// Rust writes `1e300` without a point; SQL engines read that as a float, but
/// the data reader uses the same `1.0e300` shape so both paths agree.
fn float_literal(value: f64) -> String {
    let text = format!("{value:?}");
    match text.find(['e', 'E']) {
        Some(index) if !text[..index].contains('.') => {
            format!("{}.0{}", &text[..index], &text[index..])
        }
        _ => text,
    }
}

fn param_literal(
    name: &str,
    raw: &str,
    ty: &ScalarType,
    origin: Origin,
) -> Result<crate::ir::Lit, Control> {
    let lit = match ty {
        ScalarType::Int => crate::ir::Lit::Int(raw.parse().map_err(|_| {
            Control::Program(
                Error::new(format!("`--param {name}={raw}` is not an `int`")).at(origin),
            )
        })?),
        ScalarType::Float => {
            let value: f64 = raw.parse().map_err(|_| {
                Control::Program(
                    Error::new(format!("`--param {name}={raw}` is not a `float`")).at(origin),
                )
            })?;
            if !value.is_finite() {
                return Err(Control::Program(
                    Error::new(format!(
                        "`--param {name}={raw}` is not a finite `float`; infinity and NaN have \
                         no SQL literal"
                    ))
                    .at(origin),
                ));
            }
            crate::ir::Lit::Float(float_literal(value))
        }
        ScalarType::Bool => match raw {
            "true" => crate::ir::Lit::Bool(true),
            "false" => crate::ir::Lit::Bool(false),
            _ => {
                return Err(Control::Program(
                    Error::new(format!(
                        "`--param {name}={raw}` is not a `bool`; write `true` or `false`"
                    ))
                    .at(origin),
                ))
            }
        },
        // A date and a timestamp are written as their string; the checker
        // widens the same spelling in a definition, and the SQL for the value
        // is the string it already is.
        ScalarType::String | ScalarType::Date | ScalarType::Timestamp => {
            crate::ir::Lit::Str(raw.to_string())
        }
        other => {
            return Err(Control::Program(
                Error::new(format!(
                    "a `{other}` parameter cannot take a command-line value; compile with \
                     `--bind` to leave it to the host"
                ))
                .at(origin),
            ))
        }
    };
    Ok(lit)
}

/// A value moved into an accumulator's argument list.
///
/// Every value an accumulator can hold is owned already — an index, an
/// expression, a label, a specification — so this only erases the lifetime. A
/// closure, which an accumulator cannot receive on an accepted program, becomes
/// an empty label rather than being lost silently.
pub(crate) fn own(value: &Value<'_>) -> Value<'static> {
    match value {
        Value::Query(id) => Value::Query(*id),
        Value::Scalar(expr) => Value::Scalar(expr.clone()),
        Value::Label(label) => Value::Label(label.clone()),
        Value::SortKey(expr, ascending, nulls_first) => {
            Value::SortKey(expr.clone(), *ascending, *nulls_first)
        }
        Value::WinSpec(spec) => Value::WinSpec(spec.clone()),
        Value::Stage(stage) => Value::Stage(stage.clone()),
        Value::Combine(combine) => Value::Combine(combine.clone()),
        Value::Template(template) => Value::Template(template.clone()),
        Value::AggModifier(m) => Value::AggModifier(m.clone()),
        Value::Table(t) => Value::Table(Box::new(TableFn {
            args: t.args.iter().map(own).collect(),
            row: t.row.clone(),
            origin: t.origin,
        })),
        Value::Values { row, origin } => Value::Values {
            row: row.clone(),
            origin: *origin,
        },
        Value::Param { origin } => Value::Param { origin: *origin },
        Value::Direction {
            ascending,
            nulls_first,
            args,
            origin,
        } => Value::Direction {
            ascending: *ascending,
            nulls_first: *nulls_first,
            args: args.iter().map(own).collect(),
            origin: *origin,
        },
        Value::NullsFirst { args, origin } => Value::NullsFirst {
            args: args.iter().map(own).collect(),
            origin: *origin,
        },
        Value::OrderedAgg(agg) => Value::OrderedAgg(Box::new(OrderedAggFn {
            keys: agg.keys.clone(),
            args: agg.args.iter().map(own).collect(),
            origin: agg.origin,
        })),
        Value::Group { arg, origin } => Value::Group {
            arg: arg.clone(),
            origin: *origin,
        },
        Value::Grouping { shape, arg, origin } => Value::Grouping {
            shape: *shape,
            arg: arg.clone(),
            origin: *origin,
        },
        Value::Membership {
            list,
            value,
            origin,
        } => Value::Membership {
            list: list.clone(),
            value: value.clone(),
            origin: *origin,
        },
        Value::Tuple { items, names } => Value::Tuple {
            items: items.iter().map(own).collect(),
            names: names.clone(),
        },
        Value::Lift { .. } => Value::Label(Label::text("")),
        Value::ListOp { kind, args, origin } => Value::ListOp {
            kind: *kind,
            args: args.iter().map(own).collect(),
            origin: *origin,
        },
        Value::Closure(_) => Value::Label(Label::text("")),
        Value::Name(name) => Value::Name(name.clone()),
    }
}

/// A short name for what a value denotes, for a diagnostic.
pub(crate) fn value_class(value: &Value<'_>) -> &'static str {
    match value {
        Value::Lift { .. } => "a `lift` awaiting its function",
        Value::ListOp { .. } => "a list function awaiting its list",
        Value::Closure(_) => "a function",
        Value::Name(_) => "a name",
        Value::Query(_) => "a query",
        Value::Scalar(_) => "an expression",
        Value::Stage(_) => "a stage",
        Value::Combine(_) => "a join or set operation",
        Value::Template(_) => "a SQL template",
        Value::AggModifier(_) => "an aggregate modifier",
        Value::Table { .. } => "a table",
        Value::Values { .. } => "a `values` table awaiting its rows",
        Value::Param { .. } => "a parameter awaiting its name",
        Value::Label(_) => "a label",
        Value::Direction { .. } => "a sort direction",
        Value::SortKey(..) => "a sort key",
        Value::NullsFirst { .. } => "a null-order modifier",
        Value::OrderedAgg { .. } => "an ordered aggregate awaiting its value",
        Value::Group { .. } => "a grouping key",
        Value::Grouping { .. } => "a grouping key with subtotals",
        Value::Membership { .. } => "a membership test",
        Value::WinSpec(_) => "a window specification",
        Value::Tuple { .. } => "a record or list",
    }
}

/// The literal a source literal denotes.
fn lit_of(lit: &Lit) -> crate::ir::Lit {
    match lit {
        Lit::Int(value) => crate::ir::Lit::Int(*value),
        Lit::Float(value) => crate::ir::Lit::Float(value.clone()),
        Lit::Str(value) => crate::ir::Lit::Str(value.clone()),
        Lit::Bool(value) => crate::ir::Lit::Bool(*value),
        Lit::Null => crate::ir::Lit::Null,
    }
}

/// The stage kind a recorded stage denotes.
///
/// The checker's vocabulary (`RowStage`) and the arena's (`QueryNodeKind`)
/// name the same operations; `prefix`/`suffix` are one operation on each
/// side, spelled separately because their payloads differ.
pub(crate) fn kind_of_stage(stage: crate::check::RowStage) -> QueryNodeKind {
    use crate::check::RowStage;
    match stage {
        RowStage::Where => QueryNodeKind::Where,
        RowStage::Unnest => QueryNodeKind::Unnest,
        RowStage::Select => QueryNodeKind::Select,
        RowStage::Update => QueryNodeKind::Update,
        RowStage::Omit => QueryNodeKind::Omit,
        RowStage::Present => QueryNodeKind::Present,
        RowStage::Prefix => QueryNodeKind::Prefix,
        RowStage::Suffix => QueryNodeKind::Suffix,
        RowStage::Rename => QueryNodeKind::Rename,
        RowStage::Agg => QueryNodeKind::Agg,
        RowStage::Order => QueryNodeKind::Order,
        RowStage::Limit => QueryNodeKind::Limit,
        RowStage::Offset => QueryNodeKind::Offset,
        RowStage::Distinct => QueryNodeKind::Distinct,
    }
}

/// The stage a primitive is, when it is a pipeline stage.
///
/// The mapping from a primitive to a stage is the checker's own
/// (`Prim::stage`), so an operation cannot be a stage for the checker and
/// something else here.
pub(crate) fn stage_spec(prim: crate::primitive::Prim) -> Option<StageSpec> {
    Some(StageSpec {
        kind: kind_of_stage(prim.stage()?),
        arity: prim.arity(),
    })
}

/// A value as a checked expression, when it denotes a constant.
///
/// A literal reduces to a label, because the operation that consumes it decides
/// what it names — an affix, a column to drop, a wrapper, a count, or a
/// constant. An operation that wants an *expression* asks for one here, and gets
/// the literal back with the type the checker gave the occurrence.
pub(crate) fn scalar_of(value: &Value<'_>, ty: ScalarType, origin: Origin) -> Option<CheckedExpr> {
    let Value::Label(label) = value else {
        return None;
    };
    let checked = match (label.int, &ty) {
        (Some(int), ScalarType::Float) => crate::ir::Lit::Float(format!("{int}.0")),
        (Some(int), _) => crate::ir::Lit::Int(int),
        (None, _) => crate::ir::Lit::Str(label.text.clone()),
    };
    Some(CheckedExpr::lit(checked, origin))
}

/// A constant lifted into the phase of the expression it is part of.
///
/// A literal is `const` on its own, and every rule that combines phases
/// ([`crate::rules::mix`]) treats `const` as "whatever the other side is". The
/// checked layer has no rule for lifting a constant on its own — a literal is
/// written by the expression it appears in, so the constructor of that
/// expression is what decides its phase. The normalizer builds the literal
/// first and the expression that consumes it second, so this is where the
/// decision the constructor would have made is recorded.
///
/// It is the *call site's* phase, not the enclosing stage's: `ifThenElse p 1 2`
/// inside `agg` is aggregate phase because the checker typed that application
/// aggregate, and a constant there is aggregate for the same reason.
pub(crate) fn rephase(expr: CheckedExpr, phase: crate::ir::Phase) -> CheckedExpr {
    if expr.phase() == phase || expr.phase() != crate::ir::Phase::Const {
        return expr;
    }
    let original = expr.clone();
    // The node is rebuilt from the erased form — the only construction outside
    // the checked layer. Nothing else reaches here: a constant is a literal and
    // nothing but a literal is a constant.
    let origin = expr.origin();
    let crate::ir::Expr::Lit(lit) = crate::checked::erase_expr(expr) else {
        return original;
    };
    CheckedExpr::const_at(lit, phase, origin)
}

/// `sortKey "asc"`: turn the direction label into the direction bit.
///
/// A function of its own rather than an arm body so that [`Normalizer::apply`]
/// keeps a small frame: `apply` is the recursion's hot frame — one per link of
/// a definition chain — and a label's decoding runs once per sort key, not once
/// per link.
fn direction_label<'a>(
    arg: Value<'a>,
    nulls_first: bool,
    origin: Origin,
) -> Result<Value<'a>, Control> {
    let Value::Label(label) = arg else {
        return Err(Control::Program(
            crate::core::Error::new("`sortKey` takes a direction first: `\"asc\"` or `\"desc\"`")
                .at(origin),
        ));
    };
    let ascending = match label.text.as_str() {
        "asc" => true,
        "desc" => false,
        other => {
            return Err(Control::Program(
                crate::core::Error::new(format!(
                    "`{other}` is not a sort direction; write `\"asc\"` or `\"desc\"`"
                ))
                .at(origin),
            ))
        }
    };
    Ok(Value::Direction {
        ascending: Some(ascending),
        nulls_first,
        args: Vec::new(),
        origin,
    })
}

/// `grouping "rollup"`: turn the shape label into the grouping-set shape.
fn grouping_shape<'a>(arg: Value<'a>, origin: Origin) -> Result<Value<'a>, Control> {
    let Value::Label(label) = arg else {
        return Err(Control::Program(
            crate::core::Error::new("`grouping` takes a shape first: `\"rollup\"` or `\"cube\"`")
                .at(origin),
        ));
    };
    let shape = match label.text.as_str() {
        "rollup" => crate::ir::GroupingShape::Rollup,
        "cube" => crate::ir::GroupingShape::Cube,
        other => {
            return Err(Control::Program(
                crate::core::Error::new(format!(
                    "`{other}` is not a grouping set; write `\"rollup\"` or `\"cube\"`"
                ))
                .at(origin),
            ))
        }
    };
    Ok(Value::Grouping {
        shape: Some(shape),
        arg: None,
        origin,
    })
}
