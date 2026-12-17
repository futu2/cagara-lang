//! The non-relational half of the language: primitives and `sql` templates.
//!
//! A scalar expression is not reduced to a number inside the compiler — its
//! *meaning* is a column, a literal, a `group`, an `in`, or a SQL template over
//! arguments, and that is what the checked layer holds. Saturation is the
//! interesting step: a template that has all its arguments becomes a
//! [`CheckedExpr`], which is where its phase is fixed from its arguments'
//! phases.
//!
//! The prelude's `group` and `in` take expressions rather than query operands,
//! and they reduce by the same rule as everything else: an application of
//! `group` to an expression is a `group` node, not a function that happened to
//! be called.

use cagara_syntax::ast::{Expr, ExprKind, Lit};

use super::value::{own, stage_spec, value_class};
use super::{
    AggModifierFn, CombineFn, Control, Env, ModifierKind, Normalizer, OrderedAggFn, StageFn,
    TableFn, TemplateFn, Value,
};
use crate::check::TemplateKind;
use crate::checked::CheckedExpr;
use crate::core::{Origin, ScalarType};

/// The value of a `primitive "…"` body.
pub(crate) fn primitive<'a>(
    ev: &mut Normalizer<'a, 'a>,
    module: usize,
    expr: &'a Expr,
    name: &str,
) -> Result<Value<'a>, Control> {
    // The body's own span: it is the stable identity a `Value::Direction` and
    // its siblings carry, and changing it would make two uses of one prelude
    // helper disagree with themselves. A failure raised from that value is
    // re-pointed at the caller by `Normalizer::rebase_prelude`.
    let origin = Origin::new(module, expr.span);
    let Some((prim, tag)) = crate::primitive::prim_and_tag(name) else {
        return Err(Control::unsupported(
            origin,
            format!("`{name}` is not a known primitive"),
        ));
    };
    if let Some(spec) = stage_spec(prim) {
        return Ok(Value::Stage(Box::new(StageFn {
            spec,
            args: Vec::new(),
            site: ev.definition_site.or_else(|| ev.call_site().copied()),
        })));
    }
    match prim {
        crate::primitive::Prim::Filtered => Ok(Value::AggModifier(Box::new(AggModifierFn {
            kind: ModifierKind::Filtered,
            args: Vec::new(),
            spec: None,
            origin,
        }))),
        crate::primitive::Prim::DistinctAgg => Ok(Value::AggModifier(Box::new(AggModifierFn {
            kind: ModifierKind::Distinct,
            args: Vec::new(),
            spec: None,
            origin,
        }))),
        crate::primitive::Prim::Over => Ok(Value::AggModifier(Box::new(AggModifierFn {
            kind: ModifierKind::Over,
            args: Vec::new(),
            spec: None,
            origin,
        }))),
        crate::primitive::Prim::MarkExists => Ok(Value::Combine(Box::new(CombineFn::Exists {
            args: Vec::new(),
            site: None,
        }))),
        crate::primitive::Prim::Join => {
            let Some(kind) = tag.and_then(crate::primitive::join_kind) else {
                // The checker rejects a `__join` body without a known tag, so
                // this is a capability gap rather than a bad program.
                return Err(Control::unsupported(
                    origin,
                    "`__join` has no kind; write `primitive \"__join:inner\"` and its siblings",
                ));
            };
            Ok(Value::Combine(Box::new(CombineFn::Join {
                kind,
                args: Vec::new(),
                site: ev.definition_site.or_else(|| ev.call_site().copied()),
            })))
        }
        crate::primitive::Prim::Set => {
            let Some(kind) = tag.and_then(crate::primitive::set_kind) else {
                // The checker rejects a `__set` body without a known tag, so
                // this is a capability gap rather than a bad program.
                return Err(Control::unsupported(
                    origin,
                    "`__set` has no kind; write `primitive \"__set:union\"` and its siblings",
                ));
            };
            Ok(Value::Combine(Box::new(CombineFn::Set {
                kind,
                args: Vec::new(),
                site: ev.definition_site.or_else(|| ev.call_site().copied()),
            })))
        }
        // `table "s" "t"`: the only leaf. Its two arguments are labels; the
        // columns are the row the checker closed for the call.
        // `(param "name" : t)`: a value the run supplies. The type is the
        // ascription at the use site, so the primitive itself carries none.
        crate::primitive::Prim::Param => Ok(Value::Param { origin }),
        crate::primitive::Prim::Table => Ok(Value::Table(Box::new(TableFn {
            args: Vec::new(),
            row: ev.row(module, expr),
            origin,
        }))),
        // `values rows`: the subject is literal data, but the row it exposes is
        // still the checker's — the call site's annotation or the records' own
        // fields, whichever said it first.
        crate::primitive::Prim::Values => Ok(Value::Values {
            row: ev.row(module, expr),
            origin,
        }),
        // `sortKey "asc"` / `sortKey "desc"`: an ordering whose direction is
        // the label it is given, so the word is data rather than a variant.
        crate::primitive::Prim::SortKey => Ok(Value::Direction {
            ascending: None,
            nulls_first: false,
            args: Vec::new(),
            origin,
        }),
        crate::primitive::Prim::ArrayAggBy => Ok(Value::OrderedAgg(Box::new(OrderedAggFn {
            keys: None,
            args: Vec::new(),
            origin,
        }))),
        // `nullsFirst` is the only NULL-placement primitive: `nullsLast` is the
        // default, stated, so it is the prelude's `id` on a sort key.
        crate::primitive::Prim::NullsFirst => Ok(Value::NullsFirst {
            args: Vec::new(),
            origin,
        }),
        crate::primitive::Prim::Group => Ok(Value::Group { arg: None, origin }),
        crate::primitive::Prim::Grouping => Ok(Value::Grouping {
            shape: None,
            arg: None,
            origin,
        }),
        crate::primitive::Prim::Lift => Ok(Value::Lift {
            args: Vec::new(),
            origin,
        }),
        crate::primitive::Prim::ListOp => {
            let Some(kind) = tag.and_then(crate::primitive::list_kind) else {
                return Err(Control::unsupported(
                    origin,
                    "`__list` has no operation; write `primitive \"__list:map\"` or \
                     `primitive \"__list:filter\"`",
                ));
            };
            Ok(Value::ListOp {
                kind,
                args: Vec::new(),
                origin,
            })
        }
        crate::primitive::Prim::In => Ok(Value::Membership {
            list: None,
            value: None,
            origin,
        }),
        // A registered primitive must have a stage, frame, or value rule.
        // Missing one here is a compiler fault, not a bad source name.
        other => Err(Control::unsupported(
            origin,
            format!("the primitive `{name}` ({other:?}) has no relational lowering"),
        )),
    }
}

/// The value of a `sql "…"` body, with the arity its definition declares.
pub(crate) fn template_value<'a>(
    ev: &mut Normalizer<'a, 'a>,
    module: usize,
    expr: &'a Expr,
    sql: &str,
    def: usize,
    instance: &crate::check::Instance,
) -> Result<Value<'a>, Control> {
    let origin = Origin::new(module, expr.span);
    let kind = ev.declared_template_kind(module, def);
    // The window specification is a structural argument consumed by the
    // normalizer, not one of the SQL template's expression arguments. The
    // declared type includes it as the first arrow, while `TemplateFn::arity`
    // counts only the values that become `$n` placeholders.
    let arity = ev.declared_arity(module, def) - usize::from(kind == TemplateKind::Win);
    let ty = instance
        .result()
        .or_else(|| ev.result_scalar(module, def))
        .or_else(|| ev.ty(module, expr))
        .unwrap_or(ScalarType::Unknown);
    let resolved = resolve_type_holes(ev, sql, Some((module, def)), instance, origin)?;
    if arity == 0 && kind != TemplateKind::Win {
        // A template with no arguments is already saturated: applying it is not
        // a step, so the value *is* the checked expression.
        return build(&resolved, kind, None, Vec::new(), origin, ty);
    }
    Ok(Value::Template(Box::new(TemplateFn {
        sql: resolved,
        kind,
        arity,
        spec: None,
        args: Vec::new(),
        origin,
        ty,
        site: Some((module, def)),
        instance: instance.clone(),
    })))
}

/// The value of a `sql "…"` written as an expression rather than as a body.
///
/// A template used directly is a partial application: the *application*
/// supplies its arguments, and the checker recorded the application's type at
/// that site, so the template itself carries no arity and no type.
pub(crate) fn template<'a>(
    _ev: &mut Normalizer<'a, 'a>,
    module: usize,
    expr: &'a Expr,
    sql: &str,
) -> Result<Value<'a>, Control> {
    Ok(Value::Template(Box::new(TemplateFn {
        sql: sql.to_string(),
        kind: TemplateKind::Scalar,
        arity: usize::MAX,
        spec: None,
        args: Vec::new(),
        origin: Origin::new(module, expr.span),
        ty: ScalarType::Unknown,
        site: None,
        instance: crate::check::Instance::default(),
    })))
}

/// A template that has received one more argument.
pub(crate) fn apply_template<'a>(
    ev: &mut Normalizer<'a, 'a>,
    mut template: TemplateFn,
    arg: Value<'a>,
) -> Result<Value<'a>, Control> {
    // A window template's first argument is its *specification*, not a scalar:
    // the record is reduced here by the rule its fields have, and what the
    // template consumes is the finished specification.
    if template.kind == TemplateKind::Win && template.spec.is_none() {
        let Value::WinSpec(spec) = window_spec(ev, ev.call_module(), ev.call_expr()?, &arg)? else {
            unreachable!("`window_spec` builds a specification")
        };
        template.spec = Some(spec);
        return if template.args.len() >= template.arity {
            saturated(ev, template)
        } else {
            Ok(Value::Template(Box::new(template)))
        };
    }
    let expr = ev.as_expr(arg, ev.call_module(), ev.call_expr()?)?;
    template.args.push(expr);
    if template.args.len() >= template.arity {
        return saturated(ev, template);
    }
    Ok(Value::Template(Box::new(template)))
}

/// Apply one argument to `filtered` / `distinctAgg` / `over`.
///
/// The aggregate is a value, so this is ordinary application: collect until the
/// modifier has what it needs, then rewrite the aggregate's SQL. Doing the
/// rewrite here — rather than giving every aggregate a name per modifier — is
/// what turns 24 names into 6 aggregates and 3 combinators, and the rewrites
/// are the two an aggregate can have:
///
///   * `filtered p (sum .x)` is `SUM(CASE WHEN p THEN x END)`, which every
///     engine understands (`FILTER (WHERE ...)` is the newer spelling and not
///     universal);
///   * `distinctAgg (sum .x)` is `SUM(DISTINCT x)`;
///   * `over spec (sum .x)` is the same template at window phase.
pub(crate) fn apply_agg_modifier<'a>(
    ev: &mut Normalizer<'a, 'a>,
    mut m: AggModifierFn,
    arg: Value<'a>,
) -> Result<Value<'a>, Control> {
    // `over`'s first argument is a window specification, not a scalar.
    if m.kind == ModifierKind::Over && m.spec.is_none() {
        let Value::WinSpec(spec) = window_spec(ev, ev.call_module(), ev.call_expr()?, &arg)? else {
            unreachable!("`window_spec` builds a specification")
        };
        m.spec = Some(spec);
        return if m.args.len() >= m.arity() {
            saturated_modifier(ev, m)
        } else {
            Ok(Value::AggModifier(Box::new(m)))
        };
    }
    m.args.push(own(&arg));
    if m.args.len() >= m.arity() {
        return saturated_modifier(ev, m);
    }
    Ok(Value::AggModifier(Box::new(m)))
}

/// The expression a saturated modifier denotes.
fn saturated_modifier<'a>(
    _ev: &Normalizer<'a, 'a>,
    m: AggModifierFn,
) -> Result<Value<'a>, Control> {
    let origin = m.origin;
    // The aggregate is the last argument; for `filtered` the predicate is first.
    let aggregate =
        m.args.last().cloned().ok_or_else(|| {
            Control::unsupported(origin, "an aggregate modifier needs an aggregate")
        })?;
    let Value::Scalar(agg) = aggregate else {
        return Err(Control::unsupported(
            origin,
            format!(
                "`{}` modifies an aggregate, not {}",
                modifier_name(m.kind),
                value_class(&aggregate)
            ),
        ));
    };
    let (sql, args, filter) = agg_parts(&agg, origin)?;
    let ty = agg.ty().clone();
    let rewrote = match m.kind {
        ModifierKind::Filtered => {
            let Some(Value::Scalar(p)) = m.args.first().cloned() else {
                return Err(Control::unsupported(
                    origin,
                    "`filtered` needs a predicate and an aggregate",
                ));
            };
            // The predicate stays beside the aggregate: whether it becomes
            // `FILTER (WHERE p)` or the portable `CASE` spelling is a property
            // of the target, and the target is not known here.
            CheckedExpr::agg_template_filtered(sql, args, Some(*p), ty, origin)
        }
        ModifierKind::Distinct => {
            if args.is_empty() {
                return Err(Control::Program(
                    crate::core::Error::kinded(
                        crate::workspace::DiagKind::AggregatePlacement,
                        "`distinctAgg` needs an aggregate with an argument to deduplicate; \
                         this aggregate has none, so write `count` for the row count, \
                         `countDistinct .column` for distinct values, or `distinct` for \
                         distinct rows",
                    )
                    .at(origin),
                ));
            }
            let sql = distinct_template(&sql).map_err(|message| {
                Control::Program(
                    crate::core::Error::kinded(
                        crate::workspace::DiagKind::AggregatePlacement,
                        message,
                    )
                    .at(origin),
                )
            })?;
            CheckedExpr::agg_template_filtered(sql, args, filter, ty, origin)
        }
        ModifierKind::Over => {
            let Some(mut spec) = m.spec else {
                return Err(Control::unsupported(origin, "`over` needs a window spec"));
            };
            // Every `over` aggregates, so an ordered window with no frame the
            // reader named is the running frame the language defines. SQL's
            // own default is `RANGE … CURRENT ROW`, which includes peers and
            // changes the answer whenever an order key repeats. This belongs
            // to the language's meaning of `over`, not to the spelling of the
            // aggregate template: a user-defined `sql` aggregate has no name
            // this layer could recognise.
            if spec.frame.is_none() && !spec.order.is_empty() {
                spec.frame = Some(crate::ir::Frame {
                    unit: crate::ir::FrameUnit::Rows,
                    start: crate::ir::Bound::UnboundedPreceding,
                    end: crate::ir::Bound::CurrentRow,
                });
            }
            // A window template has no place for a filter (`SUM(x) FILTER (WHERE
            // p) OVER (…)` is not what the prelude's window declarations
            // describe), so the predicate folds into the argument — the portable
            // spelling, which every engine reads the same way.
            let (sql, args) = match filter {
                Some(p) => filtered_template(&sql, &args, p),
                None => (sql, args),
            };
            CheckedExpr::win_template(sql, args, *spec, ty, origin)
        }
    };
    rewrote
        .map(|e| Value::Scalar(Box::new(e)))
        .map_err(Control::Program)
}

fn modifier_name(kind: ModifierKind) -> &'static str {
    match kind {
        ModifierKind::Filtered => "filtered",
        ModifierKind::Distinct => "distinctAgg",
        ModifierKind::Over => "over",
    }
}

/// An aggregate's template text and its arguments.
type AggParts = (String, Vec<CheckedExpr>, Option<CheckedExpr>);

fn agg_parts(agg: &CheckedExpr, origin: Origin) -> Result<AggParts, Control> {
    match agg.node() {
        crate::checked::CheckedExprNode::AggTemplate {
            sql,
            args,
            filter,
            order,
        } => {
            if !order.is_empty() {
                // An ordered aggregate already carries keys; wrapping it in a
                // modifier would silently drop them.
                // Also a program error: `arrayAggBy` already carries its ordering,
                // so wrapping it in `filtered`/`distinctAgg`/`over` would silently
                // drop the keys. The reader needs to know that, not to be told the
                // compiler failed.
                return Err(Control::Program(
                    crate::core::Error::kinded(
                        crate::workspace::DiagKind::AggregatePlacement,
                        "an ordered aggregate (`arrayAggBy`) cannot take a modifier; \
                         its keys would be dropped — filter the rows first, with `where`",
                    )
                    .at(origin),
                ));
            }
            Ok((
                sql.clone(),
                args.clone(),
                filter.as_ref().map(|p| p.as_ref().clone()),
            ))
        }
        // A **program** error, not a capability gap. `filtered`, `distinctAgg` and
        // `over` take an aggregate; handing them a plain expression is a mistake in
        // the query, and the message says which one. Reporting it as a compiler gap
        // printed `internal error in `q`` — telling the reader their compiler is
        // broken when their query is, and inviting a bug report instead of an edit.
        _ => Err(Control::Program(
            crate::core::Error::kinded(
                crate::workspace::DiagKind::AggregatePlacement,
                "only an aggregate can be filtered, made distinct or windowed",
            )
            .at(origin),
        )),
    }
}

/// `SUM($1)` with `p` filtering it becomes `SUM(CASE WHEN $1 THEN $2 END)`.
///
/// The rewrite shifts every argument reference by one and puts the predicate
/// first, so `COUNT(DISTINCT $1)` becomes
/// `COUNT(DISTINCT CASE WHEN $1 THEN $2 END)` — which is what SQL means by
/// "count the distinct values among the rows the predicate keeps".
fn filtered_template(
    sql: &str,
    args: &[CheckedExpr],
    p: CheckedExpr,
) -> (String, Vec<CheckedExpr>) {
    // An aggregate with no argument is `COUNT(*)`: there is nothing to wrap, so
    // the filter goes where the `*` is — `COUNT(CASE WHEN p THEN 1 END)` counts
    // the rows the predicate keeps, which is what filtering `COUNT(*)` means.
    if args.is_empty() {
        if let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) {
            let rewritten = format!(
                "{}(CASE WHEN $1 THEN 1 END){}",
                &sql[..open],
                &sql[close + 1..]
            );
            return (rewritten, vec![p]);
        }
    }
    let mut out = String::with_capacity(sql.len() + 24);
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let mut n = String::new();
        while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
            n.push(chars.next().expect("peeked a digit"));
        }
        match n.parse::<usize>() {
            Ok(k) if k >= 1 => {
                out.push_str(&format!("CASE WHEN $1 THEN ${} END", k + 1));
            }
            // A `$` that is not a placeholder keeps its place.
            _ => {
                out.push('$');
                out.push_str(&n);
            }
        }
    }
    let mut new_args = Vec::with_capacity(args.len() + 1);
    new_args.push(p);
    new_args.extend(args.iter().cloned());
    (out, new_args)
}

/// `SUM($1)` becomes `SUM(DISTINCT $1)`; an aggregate that is already distinct
/// is left alone, so `distinctAgg (distinctAgg a)` is `a`. A template with no
/// call shape cannot carry `DISTINCT` at all; refuse it rather than silently
/// returning the aggregate unchanged.
fn distinct_template(sql: &str) -> Result<String, String> {
    match sql.find('(') {
        Some(i) if !sql[i..].to_ascii_uppercase().starts_with("(DISTINCT") => {
            Ok(format!("{}(DISTINCT {}", &sql[..i], &sql[i + 1..]))
        }
        Some(_) => Ok(sql.to_string()),
        None => Err(format!(
            "`distinctAgg` cannot make the aggregate template `{sql}` distinct: \
             it has no argument list to put `DISTINCT` in"
        )),
    }
}

/// Substitute a template's type holes with the spelling the checker recorded.
///
/// A hole is `$` followed by an identifier — a variable of the definition's
/// **declared signature** — and the text it becomes is the instantiated type's
/// SQL spelling (`check::ty::sql_type_spelling`). The substitution is therefore
/// a *read* of the checker's own instantiation, not a second inference: at the
/// use site the checker already chose a type for every variable of the scheme.
///
/// Value holes (`$1`, `$2`, …) are left in place: they belong to the backend's
/// template parser, which turns each into the argument's SQL.
fn resolve_type_holes(
    ev: &Normalizer<'_, '_>,
    sql: &str,
    site: Option<(usize, usize)>,
    instance: &crate::check::Instance,
    origin: Origin,
) -> Result<String, Control> {
    let bytes = sql.as_bytes();
    if !bytes.contains(&b'$') {
        return Ok(sql.to_string());
    }
    let mut out = String::with_capacity(sql.len());
    let mut index = 0;
    // A tag inside a SQL string is text, not a hole; the same rule the value
    // placeholders follow, and the validator (`elaborate.rs`) enforces it for
    // definition bodies.
    let mut in_string = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\'' {
            if in_string && bytes.get(index + 1) == Some(&b'\'') {
                out.push_str("''");
                index += 2;
                continue;
            }
            in_string = !in_string;
            out.push('\'');
            index += 1;
            continue;
        }
        if byte != b'$' || in_string {
            let ch = sql[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
            continue;
        }
        let start = index + 1;
        let ident = bytes
            .get(start)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_');
        if !ident {
            // A value hole: copy and let the backend replace it.
            out.push('$');
            index = start;
            continue;
        }
        let mut end = start;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        let name = &sql[start..end];
        let Some((module, def)) = site else {
            return Err(Control::Program(
                crate::core::Error::new(format!(
                    "`${name}` is a type hole, and a type hole needs a definition body: its \
                     signature is what names the variable"
                ))
                .at(origin),
            ));
        };
        let text = ev
            .input
            .type_check()
            .template_hole(module, def, name, instance)
            .map_err(|message| Control::Program(crate::core::Error::new(message).at(origin)))?;
        out.push_str(&text);
        index = end;
    }
    Ok(out)
}

/// Build the checked expression a saturated template denotes.
fn saturated<'a>(ev: &Normalizer<'a, 'a>, template: TemplateFn) -> Result<Value<'a>, Control> {
    // A polymorphic template can also be partially known (`maybe Unknown`).
    // Prefer the instantiated call type in that case, not the open signature.
    let ty = if template.ty.is_concrete() {
        template.ty
    } else {
        ev.ty_at(template.origin)
            .filter(ScalarType::is_concrete)
            .unwrap_or(template.ty)
    };
    let sql = resolve_type_holes(
        ev,
        &template.sql,
        template.site,
        &template.instance,
        template.origin,
    )?;
    build(
        &sql,
        template.kind,
        template.spec,
        template.args,
        // The template body is often a prelude definition. The expression
        // being reduced, however, belongs to the caller's application, and
        // diagnostics for that expression must point back to the caller.
        ev.origin(),
        ty,
    )
}

fn build<'a>(
    sql: &str,
    kind: TemplateKind,
    spec: Option<Box<crate::checked::WinSpecChecked>>,
    args: Vec<CheckedExpr>,
    origin: Origin,
    ty: ScalarType,
) -> Result<Value<'a>, Control> {
    // A comparison against the `nothing` literal (`x == nothing`) is emitted as
    // `IS NULL` rather than `= NULL`; that rewrite belongs to the SQL backend,
    // where the `=` spelling lives, and the template is built as written here.
    let built = match kind {
        TemplateKind::Scalar => CheckedExpr::template(sql, args, ty, origin),
        TemplateKind::Agg => CheckedExpr::agg_template(sql, args, ty, origin),
        TemplateKind::Win => match spec {
            Some(spec) => CheckedExpr::win_template(sql, args, *spec, ty, origin),
            None => {
                return Err(Control::unsupported(
                    origin,
                    "a window function without a specification",
                ))
            }
        },
    };
    built
        .map(|e| Value::Scalar(Box::new(e)))
        .map_err(Control::Program)
}

/// A `case { … }`: a searched `CASE`, with its arms in source order and the
/// last one as the default.
pub(crate) fn case<'a>(
    ev: &mut Normalizer<'a, 'a>,
    module: usize,
    expr: &'a Expr,
    env: &Env<'a>,
) -> Result<Value<'a>, Control> {
    let origin = Origin::new(module, expr.span);
    let ExprKind::Case(arms) = &expr.kind else {
        unreachable!("the caller matched a case")
    };
    let Some(((default_condition, default_expr), when_arms)) = arms.split_last() else {
        return Err(Control::unsupported(origin, "a `case` with no arms"));
    };
    if !matches!(default_condition.kind, ExprKind::Lit(Lit::Bool(true))) {
        return Err(Control::unsupported(
            origin,
            "a `case` whose last arm is not the default",
        ));
    }
    if when_arms.is_empty() {
        return ev.value(module, default_expr, env);
    }
    let mut args = Vec::with_capacity(when_arms.len() * 2 + 1);
    let mut sql = String::from("CASE");
    // An arm is an argument of the `CASE` template, and a literal arm takes
    // that template's phase exactly as a literal argument to any other
    // template does.
    let phase = ev.call_site_phase().unwrap_or(crate::ir::Phase::Const);
    for (condition, value) in when_arms {
        let condition_value = ev.value(module, condition, env)?;
        let condition = ev.as_expr(condition_value, module, condition)?;
        let arm_value = ev.value(module, value, env)?;
        let value = ev.as_expr(arm_value, module, value)?;
        args.push(super::value::rephase(condition, phase));
        let condition_index = args.len();
        args.push(super::value::rephase(value, phase));
        let value_index = args.len();
        sql.push_str(&format!(" WHEN ${condition_index} THEN ${value_index}"));
    }
    let default_value = ev.value(module, default_expr, env)?;
    let default = ev.as_expr(default_value, module, default_expr)?;
    args.push(super::value::rephase(default, phase));
    let default_index = args.len();
    sql.push_str(&format!(" ELSE ${default_index} END"));
    let Some(ty) = ev.ty(module, expr) else {
        return Err(Control::unsupported(
            origin,
            "a `case` without a checked type",
        ));
    };
    CheckedExpr::template(sql, args, ty, origin)
        .map(|e| Value::Scalar(Box::new(e)))
        .map_err(Control::Program)
}

/// A `winspec` record as a complete window specification.
///
/// The record's fields and their meanings are the prelude's (`rules::winspec`),
/// and its values are the ones already reduced into it: a list of expressions
/// for `partition`, a list of sort keys for `order`, and a frame. The frame and
/// its bounds are the frame module's; this only assembles them, and the
/// validation is [`crate::checked::window_spec`]'s, so a specification cannot be
/// valid here and invalid in the checked layer.
pub(crate) fn window_spec<'a>(
    ev: &Normalizer<'a, 'a>,
    module: usize,
    expr: &'a Expr,
    record: &Value<'_>,
) -> Result<Value<'a>, Control> {
    use crate::rules::winspec;
    let origin = Origin::new(module, expr.span);
    let Value::Tuple { items, names } = record else {
        return Err(Control::unsupported(
            origin,
            "a window specification is a record",
        ));
    };
    let Some(names) = names else {
        return Err(Control::unsupported(
            origin,
            "a window specification is a record",
        ));
    };
    let mut partition = Vec::new();
    let mut order = Vec::new();
    let mut frame = None;
    for (name, value) in names.iter().zip(items.iter()) {
        match name.as_str() {
            winspec::PARTITION => {
                let Value::Tuple { items, .. } = value else {
                    return Err(Control::unsupported(origin, "`partition` is a list"));
                };
                for item in items {
                    // A partition key has no direction: the rows are grouped, not
                    // sorted, so `partition = [asc .k]` is a habit from `order`
                    // rather than something the language can do. Saying so is the
                    // difference between a typo and "internal error in `main`".
                    if let Value::SortKey(..) = item {
                        return Err(Control::Program(
                            crate::core::Error::new(
                                "a partition key has no direction: write `partition = [.k]`, and \
                                 put `asc`/`desc` keys in `order` instead",
                            )
                            .at(origin),
                        ));
                    }
                    partition.push(ev.as_expr(item.clone(), module, expr)?);
                }
            }
            winspec::ORDER => {
                let Value::Tuple { items, .. } = value else {
                    return Err(Control::unsupported(origin, "`order` is a list"));
                };
                for item in items {
                    match item {
                        Value::SortKey(key, ascending, nulls_first) => {
                            // Window ordering uses the same portable expansion
                            // as the `order` stage: `nullsFirst` is an extra
                            // `isNull` key in front of the requested key. The
                            // SQL backend cannot spell a null placement on a
                            // window key, so dropping this flag silently made
                            // every window sort NULLs last.
                            if *nulls_first {
                                let is_null = crate::checked::CheckedExpr::template(
                                    "$1 IS NULL",
                                    vec![(**key).clone()],
                                    crate::core::ScalarType::Bool,
                                    key.origin(),
                                )
                                .map_err(Control::Program)?;
                                order.push((is_null, false));
                            }
                            order.push(((**key).clone(), *ascending));
                        }
                        other => order.push((ev.as_expr(other.clone(), module, expr)?, true)),
                    }
                }
            }
            winspec::FRAME => frame = Some(frame_value(value, origin)?),
            // An unknown key is the checker's to reject for the record type it
            // gave the specification; here it is a capability gap rather than a
            // guess about what the field was meant to be.
            other => {
                return Err(Control::unsupported(
                    origin,
                    format!("`{other}` is not a window specification field"),
                ))
            }
        }
    }
    crate::checked::window_spec(partition, order, frame)
        .map(|spec| Value::WinSpec(Box::new(spec)))
        .map_err(Control::Program)
}

/// Read the `frame` field of a window specification.
///
/// A frame is **data**: the prelude's `rows`/`range`/`groups` and the five
/// bounds build ordinary records, and this is the one place the core reads one
/// as an [`ir::Frame`]. The shape the record must have is stated by the
/// checker (`check::infer::winspec` types the field), so what is left here is
/// the *interpretation*: which unit, which edge of the frame, and how far.
///
/// The well-formedness rule is [`crate::checked::frame`], the same function a
/// window specification runs, so a frame accepted here cannot be impossible
/// where the checked layer reads it.
fn frame_value(value: &Value<'_>, origin: Origin) -> Result<crate::ir::Frame, Control> {
    let (names, items) = match value {
        Value::Tuple {
            names: Some(names),
            items,
        } => (names, items),
        _ => return Err(frame_program_error(origin, FRAME_SHAPE)),
    };
    let mut unit = None;
    let mut start = None;
    let mut end = None;
    for (name, item) in names.iter().zip(items.iter()) {
        match name.as_str() {
            "unit" => unit = Some(frame_unit(item, origin)?),
            "start" => start = Some(bound_value(item, origin)?),
            "end" => end = Some(bound_value(item, origin)?),
            other => {
                return Err(frame_program_error(
                    origin,
                    &format!("`{other}` is not a frame field; {FRAME_SHAPE}"),
                ))
            }
        }
    }
    let (Some(unit), Some(start), Some(end)) = (unit, start, end) else {
        return Err(frame_program_error(origin, FRAME_SHAPE));
    };
    crate::checked::frame(unit, start, end).map_err(|error| Control::Program(error.at(origin)))
}

const FRAME_SHAPE: &str =
    "a frame is a record `{ unit, start, end }`, such as `rows unboundedPreceding currentRow`";

/// The word a frame's `unit` field names.
fn frame_unit(value: &Value<'_>, origin: Origin) -> Result<crate::ir::FrameUnit, Control> {
    match label_text(value) {
        Some("rows") => Ok(crate::ir::FrameUnit::Rows),
        Some("range") => Ok(crate::ir::FrameUnit::Range),
        Some("groups") => Ok(crate::ir::FrameUnit::Groups),
        other => Err(frame_program_error(
            origin,
            &format!(
                "`{}` is not a frame unit; expected `rows`, `range` or `groups`",
                other.unwrap_or("this")
            ),
        )),
    }
}

/// Read one edge of a frame: the record `{ at, offset }` a bound builds.
fn bound_value(value: &Value<'_>, origin: Origin) -> Result<crate::ir::Bound, Control> {
    use crate::ir::Bound;
    let (names, items) = match value {
        Value::Tuple {
            names: Some(names),
            items,
        } => (names, items),
        _ => return Err(frame_program_error(origin, BOUND_SHAPE)),
    };
    let mut at = None;
    let mut offset = None;
    for (name, item) in names.iter().zip(items.iter()) {
        match name.as_str() {
            "at" => at = Some(label_text(item).map(str::to_string)),
            "offset" => offset = Some(frame_offset(item, origin)?),
            other => {
                return Err(frame_program_error(
                    origin,
                    &format!("`{other}` is not a frame bound field; {BOUND_SHAPE}"),
                ))
            }
        }
    }
    let (Some(at), Some(offset)) = (at, offset) else {
        return Err(frame_program_error(origin, BOUND_SHAPE));
    };
    match at.as_deref() {
        Some("unboundedPreceding") => Ok(Bound::UnboundedPreceding),
        Some("unboundedFollowing") => Ok(Bound::UnboundedFollowing),
        Some("currentRow") => Ok(Bound::CurrentRow),
        Some("preceding") => Ok(Bound::Preceding(offset)),
        Some("following") => Ok(Bound::Following(offset)),
        Some(other) => Err(frame_program_error(
            origin,
            &format!(
                "`{other}` is not a frame bound; expected `unboundedPreceding`, \
                 `unboundedFollowing`, `currentRow`, `preceding n` or `following n`"
            ),
        )),
        None => Err(frame_program_error(origin, BOUND_SHAPE)),
    }
}

const BOUND_SHAPE: &str = "a frame bound is a record `{ at, offset }`";

/// A frame offset: an int literal, or a constant expression over int literals
/// (`preceding (1 + 2)`), which is folded the same way a `limit` count is.
fn frame_offset(value: &Value<'_>, origin: Origin) -> Result<i64, Control> {
    match value {
        Value::Label(label) => label
            .int
            .ok_or_else(|| frame_program_error(origin, OFFSET_SHAPE)),
        Value::Scalar(expr) => {
            let (_, _, node, _) = expr.clone().into_parts();
            match node {
                crate::checked::CheckedExprNode::Lit(crate::ir::Lit::Int(value)) => Ok(value),
                crate::checked::CheckedExprNode::Template { sql, args } => {
                    let values = args
                        .iter()
                        .map(|a| match a.node() {
                            crate::checked::CheckedExprNode::Lit(crate::ir::Lit::Int(v)) => {
                                Some(*v)
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<i64>>>();
                    let Some(values) = values else {
                        return Err(frame_program_error(origin, OFFSET_SHAPE));
                    };
                    super::value::fold_int(&sql, &values)
                        .ok_or_else(|| frame_program_error(origin, OFFSET_SHAPE))
                }
                _ => Err(frame_program_error(origin, OFFSET_SHAPE)),
            }
        }
        _ => Err(frame_program_error(origin, OFFSET_SHAPE)),
    }
}

const OFFSET_SHAPE: &str = "a frame offset must be a constant int, such as `preceding 2`";

fn frame_program_error(origin: Origin, message: &str) -> Control {
    Control::Program(crate::core::Error::new(message.to_string()).at(origin))
}

/// The text a label-shaped value carries, if it carries one.
fn label_text<'a>(value: &'a Value<'_>) -> Option<&'a str> {
    match value {
        Value::Label(label) => Some(label.text.as_str()),
        _ => None,
    }
}
