//! Completion: field completion via a speculative probe, and name completion from scope.

use super::positions::*;
use super::resolution::*;
use cagara_hir::check::{check_reachable, TypeCheck, PROBE_FIELD};
use cagara_hir::workspace::{Binding, Workspace};
use lsp_types::{CompletionItem, CompletionItemKind, Position};
use std::collections::HashSet;

/// Names that can be written at the cursor: after `alias.`, the imported
/// module's definitions; after `.`, `.<`, or `.>`, the columns of that row
/// (see `field_completion`); after `expr.`, nothing. Otherwise every name
/// in scope plus the lambda parameters around the cursor. Operators and
/// `__` primitives are left out. The client filters by prefix.
///
/// Column completion checks a speculative workspace snapshot, leaving the
/// shared live module graph untouched.
pub fn completion(ws: &mut Workspace, pos: Position) -> Vec<CompletionItem> {
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let Some(offset) = p.offset(pos) else {
        return vec![];
    };
    match dot_context(text, offset) {
        Dot::Column(start, end) => field_completion(ws, start, end),
        Dot::Member(alias) => {
            let ws: &Workspace = &*ws;
            let Some(Binding::Module(t)) = ws.modules[ws.root].scope.get(&alias) else {
                return vec![];
            };
            let tc = check_reachable(ws);
            let mut items: Vec<CompletionItem> = ws.modules[*t]
                .own
                .iter()
                .filter(|(n, _)| is_name(n))
                .map(|(n, b)| item(ws, &tc, n, b))
                .collect();
            items.sort_by(|x, y| x.label.cmp(&y.label));
            items
        }
        Dot::None => name_completion(ws, offset),
        // `(...)`.x` projects a value's field: nothing to complete.
        Dot::Value => vec![],
    }
}

/// What the identifier at the cursor follows.
pub(super) enum Dot {
    /// `.x`, `.<x`, `.>x`: a column; the byte range of the partial name.
    Column(usize, usize),
    /// `name.x`: a module alias, or else a record projection.
    Member(String),
    /// A dot after a closing bracket or string: a projection of a value that
    /// has no named members to complete.
    Value,
    None,
}

pub(super) fn dot_context(text: &str, offset: usize) -> Dot {
    let b = text.as_bytes();
    let mut start = offset;
    while start > 0 && is_ident(b[start - 1]) {
        start -= 1;
    }
    let mut end = offset;
    while end < b.len() && is_ident(b[end]) {
        end += 1;
    }
    if start >= 2 && b[start - 2] == b'.' && matches!(b[start - 1], b'<' | b'>') {
        return Dot::Column(start, end);
    }
    if start == 0 || b[start - 1] != b'.' {
        return Dot::None;
    }
    let dot = start - 1;
    let mut a = dot;
    while a > 0 && is_ident(b[a - 1]) {
        a -= 1;
    }
    if a < dot {
        return Dot::Member(text[a..dot].to_string());
    }
    // A dot after a closing bracket or string projects a value.
    if a > 0 && matches!(b[a - 1], b')' | b'}' | b']' | b'"') {
        return Dot::Value;
    }
    Dot::Column(start, end)
}

/// Columns for the reference at `start..end`: the file is checked with
/// `PROBE_FIELD` written there, which records what its row is known to
/// have (a table's columns, a join side's, or those used next to it).
/// Nothing if the row is unknown. The probe is a throwaway module in the live
/// database, so it does not rebuild this graph the way `snapshot()` did.
pub(super) fn field_completion(
    ws: &mut Workspace,
    start: usize,
    end: usize,
) -> Vec<CompletionItem> {
    let original = &ws.modules[ws.root].text;
    let probed = format!("{}{PROBE_FIELD}{}", &original[..start], &original[end..]);
    let fields: Vec<(String, String)> = ws.probe_fields(&probed).unwrap_or_default();
    fields
        .into_iter()
        .filter(|(n, _)| n != PROBE_FIELD)
        .enumerate()
        .map(|(i, (label, ty))| CompletionItem {
            label,
            kind: Some(CompletionItemKind::FIELD),
            detail: Some(ty),
            // Keep the row's declaration order rather than the alphabet.
            sort_text: Some(format!("{i:04}")),
            ..Default::default()
        })
        .collect()
}

pub(super) fn name_completion(ws: &Workspace, offset: usize) -> Vec<CompletionItem> {
    let tc = check_reachable(ws);
    let md = &ws.modules[ws.root];
    let text = &md.text;
    let mut locals: Vec<CompletionItem> = occurrences(ws, ws.root)
        .into_iter()
        .filter(|o| {
            o.decl
                && matches!(o.target, Target::Local(_))
                && o.start < offset
                && offset <= o.scope_end
        })
        .map(|o| CompletionItem {
            label: text[o.start..o.end].to_string(),
            kind: Some(CompletionItemKind::VARIABLE),
            detail: Some("local binding".into()),
            ..Default::default()
        })
        .collect();
    locals.sort_by(|x, y| x.label.cmp(&y.label));
    locals.dedup_by(|x, y| x.label == y.label);
    let shadowed: HashSet<String> = locals.iter().map(|i| i.label.clone()).collect();
    let mut items: Vec<CompletionItem> = md
        .scope
        .iter()
        .filter(|(n, _)| is_name(n) && !shadowed.contains(*n))
        .map(|(n, b)| item(ws, &tc, n, b))
        .collect();
    items.extend(locals);
    items.sort_by(|x, y| x.label.cmp(&y.label));
    items
}

pub(super) fn item(ws: &Workspace, tc: &TypeCheck, name: &str, b: &Binding) -> CompletionItem {
    let (detail, kind) = match b {
        Binding::Def(m, i) => {
            let ty = tc.type_of(*m, *i).unwrap_or("(type error)").to_string();
            let k = if ty.contains("->") {
                CompletionItemKind::FUNCTION
            } else {
                CompletionItemKind::VARIABLE
            };
            (ty, k)
        }
        Binding::Overloads(m, is) => {
            let first = is
                .first()
                .and_then(|&i| tc.type_of(*m, i))
                .unwrap_or("(type error)");
            let more = if is.len() > 1 {
                format!(" (+{} overloads)", is.len() - 1)
            } else {
                String::new()
            };
            (format!("{first}{more}"), CompletionItemKind::FUNCTION)
        }
        Binding::Module(t) => (
            format!("module {}", ws.modules[*t].path.display()),
            CompletionItemKind::MODULE,
        ),
    };
    CompletionItem {
        label: name.to_string(),
        kind: Some(kind),
        detail: Some(detail),
        ..Default::default()
    }
}

pub(super) fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A user-facing identifier: not an operator (`_+_`) or a `__` primitive.
pub(super) fn is_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.iter().all(|&c| is_ident(c))
        && !b[0].is_ascii_digit()
        && !n.starts_with("__")
}
