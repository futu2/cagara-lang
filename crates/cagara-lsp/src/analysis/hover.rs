//! Hover and signature help: inferred types, overload signatures, and column/definition docs.

use super::positions::*;
use super::resolution::*;
use cagara_hir::check::check_reachable;
use cagara_hir::workspace::{Binding, Workspace};
use cagara_syntax::ast::{Expr, ExprKind, Side, Span};
use cagara_syntax::docs::Docs;
use lsp_types::Position;

/// Hover for a record field where it is *declared*: `age` in
/// `users : query { age = int }`.
///
/// A field is not an item, so it has no type of its own to show — the
/// declaration line beside the cursor already says that. What it does have is
/// the `---` block above it, which is the column's documentation, and asking for
/// it while editing the table is the point of writing it down.
pub(super) fn declared_field_hover(ws: &Workspace, offset: usize) -> Option<String> {
    let md = &ws.modules[ws.root];
    let docs = Docs::new(&md.text);
    for def in &md.module.defs {
        let Some(ty) = def.ty.as_ref() else {
            continue;
        };
        for record in docs.record_fields(ty) {
            let Some(field) = record.iter().find(|f| contains(f.span, offset)) else {
                continue;
            };
            if let Some(doc) = &field.doc {
                return Some(doc.clone());
            }
        }
    }
    None
}

/// The documentation of the column at `offset`, from the declaration that named
/// it.
///
/// A column is not a definition. `.age` is a field of a row, and a row is a
/// structural type, so the checker has nothing to point at: unification matches
/// shapes, not declarations, and by the time a use is typed the name of the
/// table it came from is gone. What survives is the *program's* shape — the row
/// a column is read from is the input row of the stage it sits in, and that
/// input is the query the stage is piped from — so this walks that chain down
/// through the steps that keep their columns and stops at the expression whose
/// row ?a signature fixed. That definition's declared record type is where the
/// column's `---` block is.
///
/// Nothing is shown when the walk reaches no declaration: a column a `select`
/// computed, one that arrived through a join, or one an `agg` named has no
/// single place that named it. Guessing from another table's identically named
/// column would put the wrong words on the screen, which is worse than the type
/// alone.
pub(super) fn column_doc(
    ws: &Workspace,
    occs: &[Occ],
    offset: usize,
    side: Side,
    field: &str,
) -> Option<String> {
    let md = &ws.modules[ws.root];
    let def = md
        .module
        .defs
        .iter()
        .position(|d| contains(d.span, offset))?;
    let owner = (ws.root, def);
    let body = &md.module.defs.get(def)?.body;
    let descent = Descent {
        ws,
        occs,
        offset,
        side,
    };
    let At::Here(Some((m, i))) = descent.at(ws.root, body, None, owner) else {
        return None;
    };
    let decl = ws.modules.get(m)?;
    let ty = decl.module.defs.get(i)?.ty.as_ref()?;
    Docs::new(&decl.text)
        .record_fields(ty)
        .into_iter()
        .flatten()
        .find(|f| f.name == field)?
        .doc
}

/// Markdown for the name under the cursor. At a use, its type there (the
/// definition's scheme instantiated, as far as the checker got), followed
/// by the definition's general type (every candidate for an overload set)
/// when that differs, and by the definition's own `---` documentation.
///
/// The doc text is the same text `cagara doc` prints — one source for both, so
/// a reader in the editor and a reader of the reference see the same words.
pub fn hover(ws: &Workspace, pos: Position) -> Option<String> {
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let offset = p.offset(pos)?;
    let occs = occurrences(ws, ws.root);
    let Some(o) = occ_at(&occs, offset) else {
        return declared_field_hover(ws, offset).or_else(|| atom_hover(ws, &occs, offset));
    };
    let name = &text[o.start..o.end];
    let tc = check_reachable(ws);
    let here = o.site.and_then(|sp| tc.use_type(ws.root, sp));
    let Target::Global(b) = &o.target else {
        let head = here.map_or_else(|| name.to_string(), |t| sig(name, t));
        return Some(format!("```cagara\n{head}\n```\nlocal binding"));
    };
    // (name, type, docs) of the definition, or of every candidate.
    let def_ty = |m: usize, i: usize| {
        let md = &ws.modules[m];
        let d = &md.module.defs[i];
        (
            d.name.as_str(),
            tc.type_of(m, i).unwrap_or("(type error)"),
            cagara_syntax::docs::item_doc(&md.text, d.span.start as usize),
        )
    };
    let defs: Vec<(&str, &str, Option<String>)> = match b {
        Binding::Def(m, i) => vec![def_ty(*m, *i)],
        Binding::Overloads(m, is) => is.iter().map(|&i| def_ty(*m, i)).collect(),
        Binding::Module(t) => {
            return Some(format!(
                "```cagara\nmodule {}\n```",
                ws.modules[*t].path.display()
            ))
        }
    };
    let general = defs
        .iter()
        .map(|(n, t, _)| sig(n, t))
        .collect::<Vec<_>>()
        .join("\n");
    let general = format!("```cagara\n{general}\n```");
    let mut md = match (here, defs.first()) {
        (Some(t), Some((n0, t0, _))) if !(defs.len() == 1 && *t0 == t) => {
            format!("```cagara\n{}\n```\n---\ndefined as\n{general}", sig(n0, t))
        }
        _ => general,
    };
    // One overload documented and another not is still the best text there is
    // for the name: the first non-empty doc describes what every candidate
    // does, and the signatures above already say how they differ.
    if let Some(doc) = defs.iter().find_map(|(_, _, d)| d.as_deref()) {
        md.push_str("\n\n---\n\n");
        md.push_str(doc);
    }
    Some(md)
}

/// Width hover signatures are laid out in; popups are narrower than files.
pub(super) const HOVER_WIDTH: usize = 72;

/// `name : ty`, broken over lines like a signature when it is long.
pub(super) fn sig(name: &str, ty: &str) -> String {
    cagara_fmt::format_type(name, ty, HOVER_WIDTH)
}

/// What the atom under the cursor is, which decides how its type is spelled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Atom {
    /// A column reference, whose type is an expression over the row.
    Column(Side),
    /// A literal, whose recorded type is the value type it was lifted to.
    Literal,
}

/// Hover for a column reference (`.age`, `.<id`) or a literal under the cursor.
///
/// A column is spelled as the expression type it has — `expr ?g ?r string`, or
/// `expr ?g (join r s) int` for a side-qualified one — because a column is not a
/// bare value: it is row-phase, it is what every `expr ?g ?r a` parameter accepts,
/// and the bare value type hides both. `r` is the input row of the enclosing
/// stage, the same name a signature gives it; printing the concrete row instead
/// would repeat the whole table for every column and put the column first,
/// which is not the row's order.
///
/// A literal keeps the type it was lifted to (`18` against a `float` column is
/// `float`) and is not wrapped: a literal may be a *label* rather than an
/// expression (`limit 2`, `prefix "u_"`), where `expr ?g ?r …` would be wrong.
///
/// A column also carries its own documentation, when [`column_doc`] can follow
/// the row back to the declaration that named it: the type says what the column
/// *is* at this use, and the `---` block says what the column *means*.
pub(super) fn atom_hover(ws: &Workspace, occs: &[Occ], offset: usize) -> Option<String> {
    let md = &ws.modules[ws.root];
    let mut found = None;
    for d in &md.module.defs {
        atom_at(&md.text, &d.body, offset, &mut found);
    }
    let (span, (start, end), atom) = found?;
    let tc = check_reachable(ws);
    let node = tc.typed_node_at(ws.root, span)?;
    // A label in a `symbol` position is now recorded (so span-keyed type
    // queries can see it), but it is still not a value: hover on `omit "a"` or
    // `prefix "u_"` keeps saying nothing rather than showing the label type as
    // if it were a value. The open view whose printed form is a quoted symbol
    // is exactly that case.
    if matches!(node.view, Some(cagara_hir::check::SchemeView::Open)) && node.shown.starts_with('"')
    {
        return None;
    }
    let ty = node.shown.clone();
    let shown = match atom {
        Atom::Column(side) => format!("expr ?g {} {}", row_of(side), value_arg(&ty)),
        Atom::Literal => ty,
    };
    let mut out = format!("```cagara\n{}\n```", sig(md.text.get(start..end)?, &shown));
    if let Atom::Column(side) = atom {
        // `.age` / `.<id` / `.>id`: the name is the token after the dots.
        let token = md.text.get(start..end)?;
        let field = token.trim_start_matches('.').trim_start_matches(['<', '>']);
        if let Some(doc) = column_doc(ws, occs, offset, side, field) {
            out.push_str("\n\n---\n\n");
            out.push_str(&doc);
        }
    }
    Some(out)
}

/// What `signatureHelp` shows: the signatures of the name being applied, and which
/// argument the cursor is on.
///
/// `hover` already answers "what is this name". This answers the *positional* question a
/// signature help popup exists for: `arrayAgg`'s first argument is the expression, its
/// second is nothing — but `toDecimal`'s first is the precision, its second the scale and
/// its third the value, and a reader who has typed two arguments wants to know what the
/// third is.
///
/// The parameter is found by walking the application spine and asking which argument
/// *contains* the cursor. That is deliberately syntactic: the checker has no notion of an
/// argument being "in progress", and a half-typed one does not type-check at all.
pub fn signature_help(ws: &Workspace, pos: Position) -> Option<(Vec<String>, usize)> {
    let md = &ws.modules[ws.root];
    let p = Positions::new(&md.text);
    let offset = p.offset(pos)?;
    // The innermost application whose argument list contains the cursor.
    let mut best: Option<(&Expr, usize)> = None;
    for d in &md.module.defs {
        app_at(&d.body, offset, &mut best);
    }
    let (call, active) = best?;
    let ExprKind::App(f, _) = &call.kind else {
        return None;
    };
    // The name being applied, resolved so an alias and an overload set both work.
    let ExprKind::Name(name) = &f.kind else {
        return None;
    };
    let tc = check_reachable(ws);
    let occs = occurrences(ws, ws.root);
    let o = occs
        .iter()
        .find(|o| o.start <= f.span.start as usize && (f.span.end as usize) <= o.end)?;
    let Target::Global(binding) = &o.target else {
        return None;
    };
    let defs: Vec<(usize, usize)> = match binding {
        Binding::Def(m, i) => vec![(*m, *i)],
        Binding::Overloads(m, is) => is.iter().map(|&i| (*m, i)).collect(),
        Binding::Module(_) => return None,
    };
    let sigs: Vec<String> = defs
        .into_iter()
        .filter_map(|(m, i)| {
            let ty = tc.type_of(m, i)?;
            Some(sig(name, ty))
        })
        .collect();
    (!sigs.is_empty()).then_some((sigs, active))
}

/// The innermost `App` whose arguments contain `offset`, and which one.
///
/// Innermost because `f (g x)` puts the cursor in `g`'s argument list, not `f`'s, and the
/// popup should describe the call the reader is typing. An argument's span is used rather
/// than the parentheses, because a half-typed argument may have no closing one.
pub(super) fn app_at<'a>(e: &'a Expr, offset: usize, best: &mut Option<(&'a Expr, usize)>) {
    match &e.kind {
        ExprKind::App(f, args) => {
            // Children first, and a match found deeper **wins over** this one. The
            // outermost application's argument spans contain everything inside them, so
            // `q = t & select { v = toDecimal 10 2 1.5 }` has `_&_` as a match at every
            // offset — and the first version, which took the outermost, reported `_&_`'s
            // signature for a cursor sitting inside `toDecimal`.
            //
            // `best.is_none()` is what makes depth win: once a deeper call has claimed
            // the offset, the enclosing application leaves it alone.
            app_at(f, offset, best);
            for a in args {
                app_at(a, offset, best);
            }
            if best.is_some() {
                return;
            }
            if let Some(i) = args
                .iter()
                .position(|a| (a.span.start as usize) <= offset && offset <= (a.span.end as usize))
            {
                *best = Some((e, i));
            }
        }
        ExprKind::Proj(inner, _) => app_at(inner, offset, best),
        ExprKind::Lambda(_, body) => app_at(body, offset, best),
        ExprKind::Record(fs) => fs.iter().for_each(|(_, v)| app_at(v, offset, best)),
        ExprKind::List(xs) => xs.iter().for_each(|x| app_at(x, offset, best)),
        ExprKind::Case(arms) => arms.iter().for_each(|(c, v)| {
            app_at(c, offset, best);
            app_at(v, offset, best);
        }),
        _ => {}
    }
}

/// The row ?a column reference is an expression over: the input row, or the
/// joined row for the side-qualified form.
pub(super) fn row_of(side: Side) -> &'static str {
    // The row is a type variable, so it carries the `?` sigil like every other
    // one: the hover is meant to read as something a signature could contain.
    match side {
        Side::Single => "?r",
        Side::Left | Side::Right => "(join ?r ?s)",
    }
}

/// `expr`'s value argument, parenthesised when it is compound — the same
/// parenthesisation the checker's printer applies, so `expr ?g ?r (maybe float)`
/// parses as the type it means.
pub(super) fn value_arg(ty: &str) -> String {
    if ty.contains(' ') {
        format!("({ty})")
    } else {
        ty.to_string()
    }
}

/// The column reference or literal whose trimmed range contains `offset`
/// (or ends at it, as for names).
pub(super) fn atom_at(
    text: &str,
    e: &Expr,
    offset: usize,
    found: &mut Option<(Span, (usize, usize), Atom)>,
) {
    match &e.kind {
        ExprKind::Lit(_) | ExprKind::Field(..) => {
            if let Some((s, t)) = trimmed(text, e.span) {
                let inside = s <= offset && offset < t;
                if inside || (offset == t && found.is_none()) {
                    let atom = match &e.kind {
                        ExprKind::Field(side, _) => Atom::Column(*side),
                        _ => Atom::Literal,
                    };
                    *found = Some((e.span, (s, t), atom));
                }
            }
        }
        ExprKind::Proj(inner, _) => atom_at(text, inner, offset, found),
        ExprKind::App(f, args) => {
            atom_at(text, f, offset, found);
            args.iter().for_each(|a| atom_at(text, a, offset, found));
        }
        ExprKind::Lambda(_, body) => atom_at(text, body, offset, found),
        ExprKind::Ascribe { expr, .. } => atom_at(text, expr, offset, found),
        ExprKind::Record(fs) => fs.iter().for_each(|(_, v)| atom_at(text, v, offset, found)),
        ExprKind::List(xs) => xs.iter().for_each(|x| atom_at(text, x, offset, found)),
        // Hover works on a column or literal anywhere, arms included.
        ExprKind::Case(arms) => arms.iter().for_each(|(cond, value)| {
            atom_at(text, cond, offset, found);
            atom_at(text, value, offset, found);
        }),
        ExprKind::Name(_) | ExprKind::Sql(_) | ExprKind::Primitive(_) | ExprKind::Error => {}
    }
}
