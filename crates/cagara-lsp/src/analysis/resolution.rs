//! Editor-side name resolution: every spelled occurrence, what it binds to, and the walks that
//! locate a cursor inside the expression tree.

use cagara_hir::workspace::{Binding, Workspace};
use cagara_syntax::ast::{Expr, ExprKind, Side, Span};
use cagara_syntax::docs::Docs;

/// What a name refers to.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Target {
    Global(Binding),
    /// A lambda parameter, identified by the byte offset where it is bound.
    Local(usize),
}

/// One spelled occurrence of a name in the root file.
#[derive(Debug, Clone)]
pub(super) struct Occ {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) target: Target,
    /// A binding site: a definition's name or a lambda parameter.
    pub(super) decl: bool,
    /// For a lambda parameter: the end of the lambda (its scope).
    pub(super) scope_end: usize,
    /// For a use: the span of its expression, which keys its instance type.
    pub(super) site: Option<Span>,
}

/// Every resolved name occurrence in `module`, in source order.
///
/// Desugared names that are not spelled in the source (`negate` for `-x`) are
/// skipped; operators count where their symbol is written.
///
/// The module is a parameter rather than always the root because a *reference* to
/// a definition can be written in a file that imports it, and the cursor's file is
/// the only one whose positions are being asked about. Everything that answers about
/// the cursor (`hover`, `definition`, `highlights`, `completion`) passes the root;
/// `references` walks the reachable modules one at a time and converts each with its
/// own `Positions`, since byte offsets mean nothing across two texts.
pub(super) fn occurrences(ws: &Workspace, module: usize) -> Vec<Occ> {
    let md = &ws.modules[module];
    let mut w = Walk {
        ws,
        module,
        out: Vec::new(),
        env: Vec::new(),
    };
    for d in &md.module.defs {
        let start = d.span.start as usize;
        let spelled = md.text.get(start..).is_some_and(|t| t.starts_with(&d.name));
        if let (true, Some(b)) = (spelled, md.scope.get(&d.name)) {
            let end = start + d.name.len();
            let target = Target::Global(b.clone());
            w.out.push(Occ {
                start,
                end,
                target,
                decl: true,
                scope_end: end,
                site: None,
            });
        }
        w.expr(&d.body);
    }
    w.out
}

pub(super) struct Walk<'a> {
    pub(super) ws: &'a Workspace,
    /// The module whose text the spans are offsets into.
    pub(super) module: usize,
    pub(super) out: Vec<Occ>,
    /// Lambda parameters in scope, innermost last: (name, binding offset).
    ///
    /// The offset is `None` when the parameter is not spelled at the start of
    /// its lambda's span: such a parameter still shadows outer names, but it has
    /// no location to navigate to. A sentinel offset here used to reach
    /// `definition`, where it overflowed (`usize::MAX + len`) in debug builds.
    pub(super) env: Vec<(String, Option<usize>)>,
}

impl Walk<'_> {
    pub(super) fn expr(&mut self, e: &Expr) {
        let ws = self.ws;
        let md = &ws.modules[self.module];
        match &e.kind {
            ExprKind::Name(n) => {
                let Some((start, end)) = spelled(&md.text, e.span, n) else {
                    return;
                };
                let target = match self.env.iter().rev().find(|(p, _)| p == n) {
                    // A use of an unspelled parameter has no site to point at,
                    // so it is not recorded as an occurrence at all.
                    Some(&(_, None)) => return,
                    Some(&(_, Some(at))) => Target::Local(at),
                    None => match md.scope.get(n) {
                        Some(b) => Target::Global(b.clone()),
                        None => return,
                    },
                };
                self.out.push(Occ {
                    start,
                    end,
                    target,
                    decl: false,
                    scope_end: end,
                    site: Some(e.span),
                });
            }
            ExprKind::Proj(inner, field) => {
                self.expr(inner);
                // `alias.name`: the field resolves in the imported module.
                let ExprKind::Name(a) = &inner.kind else {
                    return;
                };
                if self.env.iter().any(|(p, _)| p == a) {
                    return;
                }
                let Some(Binding::Module(t)) = md.scope.get(a) else {
                    return;
                };
                let Some(b) = ws.modules[*t].own.get(field) else {
                    return;
                };
                let Some((_, end)) = trimmed(&md.text, e.span) else {
                    return;
                };
                if md.text[..end].ends_with(field.as_str()) {
                    let start = end - field.len();
                    let target = Target::Global(b.clone());
                    self.out.push(Occ {
                        start,
                        end,
                        target,
                        decl: false,
                        scope_end: end,
                        site: Some(e.span),
                    });
                }
            }
            ExprKind::App(f, args) => {
                self.expr(f);
                args.iter().for_each(|a| self.expr(a));
            }
            ExprKind::Lambda(p, body) => {
                // The parameter carries its own span, so `(x : string) => ...`
                // is as navigable as the bare `x => ...`: the name sits at the
                // start of that span whether or not brackets and a type come
                // before the arrow. Only the name is the occurrence; the
                // annotation is types, not a reference to a name in scope.
                let Some((_, scope_end)) = trimmed(&md.text, e.span) else {
                    return;
                };
                let start = p.span.start as usize;
                let end = start + p.name.len();
                let at = md
                    .text
                    .get(start..end)
                    .filter(|t| *t == p.name)
                    .map(|_| start);
                if let Some(at) = at {
                    self.out.push(Occ {
                        start,
                        end,
                        target: Target::Local(at),
                        decl: true,
                        scope_end,
                        site: None,
                    });
                }
                self.env.push((p.name.clone(), at));
                self.expr(body);
                self.env.pop();
            }
            // An ascription's type is not an expression, so only the value is
            // walked; a column inside `(e : ty)` is still a use of that column.
            ExprKind::Ascribe { expr, .. } => self.expr(expr),
            ExprKind::Record(fs) => fs.iter().for_each(|(_, v)| self.expr(v)),
            ExprKind::List(xs) => xs.iter().for_each(|x| self.expr(x)),
            // Both halves of every arm are names in scope: a condition and the
            // value it selects. A local bound inside an arm's value (`x => ...`)
            // is pushed and popped by the `Lambda` arm above, so arms need no
            // scope handling of their own.
            ExprKind::Case(arms) => arms.iter().for_each(|(cond, value)| {
                self.expr(cond);
                self.expr(value);
            }),
            ExprKind::Lit(_)
            | ExprKind::Field(..)
            | ExprKind::Sql(_)
            | ExprKind::Primitive(_)
            | ExprKind::Error => {}
        }
    }
}

/// Byte range of a span without surrounding whitespace.
pub(super) fn trimmed(text: &str, span: Span) -> Option<(usize, usize)> {
    let (s, e) = (span.start as usize, span.end as usize);
    let t = text.get(s..e)?;
    let start = s + (t.len() - t.trim_start().len());
    let end = e - (t.len() - t.trim_end().len());
    (start < end).then_some((start, end))
}

/// The range where `name` is written at `span`: the name itself, or an
/// operator symbol `+` for `_+_`.
pub(super) fn spelled(text: &str, span: Span, name: &str) -> Option<(usize, usize)> {
    let (s, e) = trimmed(text, span)?;
    let t = &text[s..e];
    (t == name || name.strip_prefix('_').and_then(|n| n.strip_suffix('_')) == Some(t))
        .then_some((s, e))
}

/// The occurrence under the cursor; at a boundary (`a|+`), the one ending
/// there if none starts there.
pub(super) fn occ_at(occs: &[Occ], offset: usize) -> Option<&Occ> {
    occs.iter()
        .find(|o| o.start <= offset && offset < o.end)
        .or_else(|| occs.iter().find(|o| o.end == offset))
}

/// A walk from a cursor back to the declaration that named the column it reads.
///
/// One descent per hover, so what it needs that does not change — the workspace,
/// the root file's occurrences, the cursor, and which side of a join the column
/// is on — lives here rather than being threaded through every call.
pub(super) struct Descent<'a> {
    pub(super) ws: &'a Workspace,
    pub(super) occs: &'a [Occ],
    pub(super) offset: usize,
    pub(super) side: Side,
}

/// What the descent found at the cursor.
pub(super) enum At {
    /// The cursor is in this expression; this is the row in effect there.
    Here(Option<(usize, usize)>),
    /// The cursor is in some other expression.
    Elsewhere,
}

impl Descent<'_> {
    /// Descend to the cursor, carrying the definition whose declared record type
    /// fixed the row the sub-expression reads.
    ///
    /// `module` is the module `e` was parsed from: the root while the walk is
    /// in the file being edited, and the defining module while it follows a
    /// body there.
    pub(super) fn at(
        &self,
        module: usize,
        e: &Expr,
        input: Option<(usize, usize)>,
        owner: (usize, usize),
    ) -> At {
        if !contains(e.span, self.offset) {
            return At::Elsewhere;
        }
        let Some((callee, args)) = spine(e) else {
            return At::Here(input);
        };
        let name = head_name(callee);
        // `q & st`: the piped query decides the row, and every
        // later argument is an expression over that row.
        if is_pipeline(name) {
            let Some(q) = args.first() else {
                return At::Here(input);
            };
            let row = self.source(module, q, owner);
            for a in args.iter().skip(1) {
                if contains(a.span, self.offset) {
                    return self.at(module, a, row, owner);
                }
            }
            return self.at(module, q, input, owner);
        }
        // A join's predicate reads the joined row: `.>x` is the query the join
        // names, `.<x` the query piped into it.
        if is_join(name) {
            let row = if self.side == Side::Right {
                args.first().and_then(|q| self.source(module, q, owner))
            } else {
                input
            };
            return args
                .iter()
                .skip(1)
                .find(|a| contains(a.span, self.offset))
                .map_or(At::Elsewhere, |a| self.at(module, a, row, owner));
        }
        // Everything else — a stage applied as a function value (`where p`,
        // `select {..}`), a record, a list, a lambda body — is an expression
        // over whatever row the caller established.
        args.iter()
            .find(|a| contains(a.span, self.offset))
            .map_or(At::Here(input), |a| self.at(module, a, input, owner))
    }

    /// The definition whose declared record type fixed the row of `e`, if one
    /// did.
    ///
    /// A name that declares a record type is the answer. A name that does not —
    /// an alias with no signature (`t = aam.tbl`), or one narrowed to an opaque
    /// `query ?r` — is a *step*, not a declaration: it says nothing about the
    /// columns, so the walk follows its body instead. The depth bound is what
    /// keeps a file with a cycle (`a = b`, `b = a`, which the checker rejects)
    /// from spinning here.
    pub(super) fn source(
        &self,
        module: usize,
        e: &Expr,
        owner: (usize, usize),
    ) -> Option<(usize, usize)> {
        self.source_at(module, e, owner, 8)
    }

    pub(super) fn source_at(
        &self,
        module: usize,
        e: &Expr,
        owner: (usize, usize),
        depth: u8,
    ) -> Option<(usize, usize)> {
        if depth == 0 {
            return None;
        }
        match &e.kind {
            // A name: its own signature names its columns, if it declares a
            // record type. Otherwise keep following what it stands for.
            ExprKind::Name(_) | ExprKind::Proj(..) => {
                let (m, i) = def_of(self.ws, self.occs, module, e)?;
                if declares_record(self.ws, m, i) {
                    return Some((m, i));
                }
                let body = &self.ws.modules.get(m)?.module.defs.get(i)?.body;
                self.source_at(m, body, (m, i), depth - 1)
            }
            ExprKind::App(..) => {
                let (callee, args) = spine(e)?;
                match head_name(callee) {
                    // `q & st`: the row is `q`'s unless `st` rebuilds the
                    // columns.
                    Some("_&_") => {
                        let q = args.first()?;
                        let keeps = keeps_columns(args.get(1)?);
                        keeps.then(|| self.source_at(module, q, owner, depth))?
                    }
                    // `union a b` and friends: the left query's row, unchanged.
                    Some("union" | "unionAll" | "intersect" | "except") => {
                        self.source_at(module, args.first()?, owner, depth)
                    }
                    // A table's row is fixed by the signature of the definition
                    // that writes it.
                    Some("table") => Some(owner),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The `(module, definition)` a name expression denotes.
///
/// The root file's occurrences already know which names a lambda parameter
/// shadows; another module's body is resolved against that module's own scope,
/// which is all a definition's top level needs.
pub(super) fn def_of(
    ws: &Workspace,
    occs: &[Occ],
    module: usize,
    e: &Expr,
) -> Option<(usize, usize)> {
    let binding = if module == ws.root {
        binding_of(occs, e)?.clone()
    } else {
        let md = ws.modules.get(module)?;
        match &e.kind {
            ExprKind::Name(n) => md.scope.get(n)?.clone(),
            ExprKind::Proj(inner, field) => {
                let ExprKind::Name(alias) = &inner.kind else {
                    return None;
                };
                let Binding::Module(t) = md.scope.get(alias)? else {
                    return None;
                };
                ws.modules.get(*t)?.own.get(field)?.clone()
            }
            _ => return None,
        }
    };
    let Binding::Def(m, i) = binding else {
        return None;
    };
    Some((m, i))
}

/// Whether a definition's own signature declares a record type — the only place
/// a column can be documented.
pub(super) fn declares_record(ws: &Workspace, m: usize, i: usize) -> bool {
    let Some(md) = ws.modules.get(m) else {
        return false;
    };
    let Some(ty) = md.module.defs.get(i).and_then(|d| d.ty.as_ref()) else {
        return false;
    };
    !Docs::new(&md.text).record_fields(ty).is_empty()
}

/// Whether an expression is a pipeline step. `&` is the only spelling — the
/// per-stage shorthands were removed, so this is one name and not eleven.
pub(super) fn is_pipeline(name: Option<&str>) -> bool {
    matches!(name, Some("_&_"))
}

/// Whether a stage expression (`where p`, `order keys`, …) leaves every column
/// of its input row in place.
///
/// `select`, `update`, `agg`, `omit`, `prefix`, `suffix` and `mapValue` build a
/// new row, and the joins and set operations combine two: after any of those,
/// the columns at the cursor are no longer the ones a declaration named.
pub(super) fn keeps_columns(st: &Expr) -> bool {
    let Some((callee, _)) = spine(st) else {
        return false;
    };
    matches!(
        head_name(callee),
        Some(
            "where"
                | "order"
                | "limit"
                | "offset"
                | "distinct"
                | "union"
                | "unionAll"
                | "intersect"
                | "except"
        )
    )
}

/// The join spellings: two queries in, a merged row for the predicate.
pub(super) fn is_join(name: Option<&str>) -> bool {
    matches!(
        name,
        Some(
            "innerJoin"
                | "leftJoin"
                | "rightJoin"
                | "fullJoin"
                | "semiJoin"
                | "antiJoin"
                | "_?_"
                | "_<?_"
                | "_?>_"
                | "_<?>_"
        )
    )
}

/// An application's callee and arguments, flattening the curried nesting
/// (`innerJoin q pred` is `App(App(innerJoin, [q]), [pred])`).
pub(super) fn spine(e: &Expr) -> Option<(&Expr, Vec<&Expr>)> {
    let ExprKind::App(head, args) = &e.kind else {
        return None;
    };
    let mut callee = head.as_ref();
    let mut args: Vec<&Expr> = args.iter().collect();
    while let ExprKind::App(inner, more) = &callee.kind {
        let mut all: Vec<&Expr> = more.iter().collect();
        all.append(&mut args);
        args = all;
        callee = inner.as_ref();
    }
    Some((callee, args))
}

/// The name an expression applies, when it is spelled as one.
pub(super) fn head_name(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Name(n) => Some(n),
        _ => None,
    }
}

/// The binding a name expression resolved to, from the occurrence list — which
/// already knows which names a lambda parameter shadows.
pub(super) fn binding_of<'a>(occs: &'a [Occ], e: &Expr) -> Option<&'a Binding> {
    let o = occs.iter().find(|o| o.site == Some(e.span))?;
    match &o.target {
        Target::Global(b) => Some(b),
        Target::Local(_) => None,
    }
}

pub(super) fn contains(span: Span, offset: usize) -> bool {
    let (start, end) = (span.start as usize, span.end as usize);
    start <= offset && offset < end
}
