//! Inlay hints for inferred definition types the source does not spell.

use super::positions::*;
use super::resolution::*;
use cagara_hir::check::check_reachable;
use cagara_hir::workspace::Workspace;
use lsp_types::Range;

/// The type of every definition that does not write one, as an inlay hint after
/// its name.
///
/// An annotation is left alone: the user already said it, and a hint repeating
/// it is noise. A definition whose type is still open is skipped rather than
/// shown as `?` — the editor is not the place for the compiler's uncertainty.
pub fn type_hints(ws: &Workspace) -> Vec<(Range, String)> {
    let tc = check_reachable(ws);
    let md = &ws.modules[ws.root];
    let p = Positions::new(&md.text);
    let mut out = Vec::new();
    for (i, d) in md.module.defs.iter().enumerate() {
        if d.ty.is_some() {
            continue;
        }
        let Some(ty) = tc.type_of(ws.root, i) else {
            continue;
        };
        let Some((s, e)) = trimmed(&md.text, d.span) else {
            continue;
        };
        let name_end = (s + d.name.len()).min(e);
        out.push((root_range(&p, name_end, name_end), format!(": {ty}")));
    }
    out
}
