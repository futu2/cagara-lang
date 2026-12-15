//! Document and workspace symbol lists.

use super::navigation::*;
use super::positions::*;
use super::resolution::*;
use cagara_hir::check::{check, check_reachable};
use cagara_hir::workspace::Workspace;
use lsp_types::{DocumentSymbol, Range, SymbolKind};
use std::path::PathBuf;

/// The outline of the root file: imports, then definitions with their
/// inferred types.
#[allow(deprecated)] // `DocumentSymbol::deprecated` must still be set.
pub fn symbols(ws: &Workspace) -> Vec<DocumentSymbol> {
    let tc = check_reachable(ws);
    let md = &ws.modules[ws.root];
    let p = Positions::new(&md.text);
    let sym = |name: String, detail: Option<String>, kind, range: Range, selection_range: Range| {
        DocumentSymbol {
            name,
            detail,
            kind,
            tags: None,
            deprecated: None,
            range,
            selection_range,
            children: None,
        }
    };
    let mut out: Vec<DocumentSymbol> = md
        .module
        .imports
        .iter()
        .filter_map(|imp| {
            let (s, e) = trimmed(&md.text, imp.span)?;
            let r = root_range(&p, s, e);
            Some(sym(
                imp.path.clone(),
                imp.alias.clone(),
                SymbolKind::MODULE,
                r,
                r,
            ))
        })
        .collect();
    for (i, d) in md.module.defs.iter().enumerate() {
        let Some((s, e)) = trimmed(&md.text, d.span) else {
            continue;
        };
        let name_end = (s + d.name.len()).min(e);
        let ty = tc.type_of(ws.root, i).map(str::to_string);
        let kind = if ty.as_deref().is_some_and(|t| t.contains("->")) {
            SymbolKind::FUNCTION
        } else {
            SymbolKind::VARIABLE
        };
        out.push(sym(
            d.name.clone(),
            ty,
            kind,
            root_range(&p, s, e),
            root_range(&p, s, name_end),
        ));
    }
    out
}

/// Every definition in every file reachable from any of `roots`, for
/// `workspace/symbol`.
///
/// `symbols` answers for one document, because `textDocument/documentSymbol` is
/// defined that way. A *workspace* symbol is the other question — "where is
/// `revenue` defined, in any file" — and answering it with the root's definitions
/// would show a short list without saying so, the same failure `references_across`
/// had.
///
/// The prelude is skipped: its definitions are the language's, they live in a file the
/// user does not have, and a search for `sum` should not send them to `<prelude>:504`.
/// The path is what says so, which is the same test `definition` uses.
///
/// "Go to symbol" is a project-wide question, and the workspace has one root while
/// the editor has one per tab. Searching the root's imports answered only the tab
/// that was last selected: with `a.cagara` and an unrelated `b.cagara` open,
/// `alpha` in `a` could not be found at all. `check` rather than
/// `check_reachable` because the union of the roots is the set being asked about,
/// and it is the set the server passes.
pub fn workspace_symbols_across(
    ws: &Workspace,
    roots: &[usize],
) -> Vec<(PathBuf, Range, String, SymbolKind)> {
    let tc = check(ws);
    let reachable = reachable_union(ws, roots);
    let mut out = Vec::new();
    for (m, reachable) in reachable.into_iter().enumerate() {
        if !reachable {
            continue;
        }
        let md = &ws.modules[m];
        if md.path.to_string_lossy().starts_with('<') {
            // `<prelude>` and `<input>`: no file to open. A location naming a path the
            // editor cannot open is worse than no result.
            continue;
        }
        let p = Positions::new(&md.text);
        for (i, d) in md.module.defs.iter().enumerate() {
            let Some((s, e)) = trimmed(&md.text, d.span) else {
                continue;
            };
            let name_end = (s + d.name.len()).min(e);
            let ty = tc.type_of(m, i).map(str::to_string);
            let kind = if ty.as_deref().is_some_and(|t| t.contains("->")) {
                SymbolKind::FUNCTION
            } else {
                SymbolKind::VARIABLE
            };
            out.push((
                md.path.clone(),
                root_range(&p, s, name_end),
                d.name.clone(),
                kind,
            ));
        }
    }
    // A stable order, so two runs of the same tree answer the same way — the editor
    // keeps the list between keystrokes and a reshuffle is a flicker.
    out.sort_by(|a, b| {
        a.2.cmp(&b.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.start.line.cmp(&b.1.start.line))
    });
    out
}
