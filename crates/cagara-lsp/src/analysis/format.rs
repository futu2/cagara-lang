//! Document formatting as per-line edits.

use cagara_hir::workspace::Workspace;
use lsp_types::TextEdit;

/// Formatting edits for the root file: the lines that change, or none if it is
/// already formatted. Definitions with syntax errors are left as written, so
/// formatting works while a file is being edited.
///
/// The edits are per changed line ([`crate::edits::between`]), not one range
/// over the whole file. A whole-file range is the most expensive thing an
/// editor can be asked to apply: every token, fold and undo entry goes, the
/// cursor and selection move, and a client that mirrors the buffer elsewhere
/// hands the file to whatever mirrors it. Formatting one definition used to
/// cost the editor exactly what reformatting the file by hand costs.
pub fn format(ws: &Workspace) -> Result<Vec<TextEdit>, cagara_fmt::FmtError> {
    let text = &ws.modules[ws.root].text;
    let out = cagara_fmt::format(text)?.text;
    if &out == text {
        return Ok(vec![]);
    }
    Ok(crate::edits::between(text, &out))
}
