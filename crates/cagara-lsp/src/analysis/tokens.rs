//! Semantic tokens and folding ranges.

use super::positions::*;
use super::resolution::*;
use cagara_hir::check::check_reachable;
use cagara_hir::workspace::{Binding, Workspace};
use lsp_types::{FoldingRange, FoldingRangeKind};

/// The token types this server reports, in the order its indices refer to.
///
/// Only what a grammar cannot know is here. A TextMate grammar already highlights
/// strings, numbers and comments — they are lexical, and the editor does that well.
/// What it cannot know is whether `users` in `.name` is a table, a column or a
/// parameter: that is *resolution*, and it is the only thing worth sending.
pub const TOKEN_TYPES: &[&str] = &["function", "variable", "parameter", "namespace", "type"];

pub(super) const TY_FUNCTION: u32 = 0;

pub(super) const TY_VARIABLE: u32 = 1;

pub(super) const TY_PARAMETER: u32 = 2;

pub(super) const TY_NAMESPACE: u32 = 3;

pub(super) const TY_TYPE: u32 = 4;

/// One semantic token, in source order, before delta encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub line: u32,
    pub start: u32,
    /// Length in UTF-16 units, which is what the protocol counts.
    pub len: u32,
    pub kind: u32,
}

/// The resolved names in the root file, classified.
///
/// The classification is `occurrences`' own: a lambda parameter is a `parameter`, an
/// import alias is a `namespace`, a definition's name or use is a `function` when its
/// type is one and a `variable` when it is not, and a name that resolves to nothing —
/// a column, a record field — is a `property`. The last one is the common case and the
/// reason this exists at all: a column is not bound, so nothing but the checker knows
/// it is a column rather than a name that happens to be spelled that way.
pub fn semantic_tokens(ws: &Workspace) -> Vec<Token> {
    let md = &ws.modules[ws.root];
    let p = Positions::new(&md.text);
    let tc = check_reachable(ws);
    let mut out: Vec<Token> = Vec::new();
    for o in occurrences(ws, ws.root) {
        let kind = match &o.target {
            Target::Local(_) => TY_PARAMETER,
            Target::Global(Binding::Module(_)) => TY_NAMESPACE,
            Target::Global(b @ (Binding::Def(..) | Binding::Overloads(..))) => {
                // An overload set is one name with several signatures; the first is
                // enough to say whether it is applied, which is all this decides.
                let (m, first) = match b {
                    Binding::Def(m, i) => (*m, Some(*i)),
                    Binding::Overloads(m, is) => (*m, is.first().copied()),
                    Binding::Module(_) => unreachable!("matched on Def or Overloads"),
                };
                let rendered = first.and_then(|i| tc.type_of(m, i));
                match rendered {
                    Some(t) if t.contains("->") => TY_FUNCTION,
                    Some(_) => TY_VARIABLE,
                    // No recorded type: the definition is broken, and guessing would
                    // colour it wrongly with confidence. `type` is the neutral choice.
                    None => TY_TYPE,
                }
            } // `Binding` has exactly three variants and all three are handled above, so
              // there is no fallback. A column is *not* an occurrence at all — it has no
              // binding — so it never reaches this function, which is why there is no
              // "column" token type: the grammar colours those, and a type nothing can
              // produce would be a lie in the legend.
        };
        let start = p.position(o.start);
        let end = p.position(o.end);
        // A name does not span lines, so the length is the difference on one line.
        out.push(Token {
            line: start.line,
            start: start.character,
            len: end.character.saturating_sub(start.character),
            kind,
        });
    }
    // The protocol requires source order, and `occurrences` returns them in the order
    // it resolved them, which is not the same thing.
    out.sort_by_key(|t| (t.line, t.start));
    out
}

/// Delta-encode tokens the way `SemanticTokens.data` wants them.
///
/// Each token is `[deltaLine, deltaStart, length, tokenType, tokenModifiers]`, where
/// `deltaStart` is relative to the previous token *on the same line* and absolute when
/// the line changed. Getting that wrong is the classic semantic-token bug: the editor
/// paints the file correctly for the first line and progressively further off after
/// that.
pub fn encode_tokens(tokens: &[Token]) -> Vec<[u32; 5]> {
    let mut out = Vec::with_capacity(tokens.len());
    let (mut prev_line, mut prev_start) = (0u32, 0u32);
    for t in tokens {
        let delta_line = t.line - prev_line;
        let delta_start = if delta_line == 0 {
            t.start - prev_start
        } else {
            t.start
        };
        out.push([delta_line, delta_start, t.len, t.kind, 0]);
        prev_line = t.line;
        prev_start = t.start;
    }
    out
}

/// The regions of the root file an editor should be able to fold.
///
/// Three kinds, because they are the three things a reader collapses for different
/// reasons:
///
/// - a **definition** whose body runs over more than one line. The range starts at the
///   definition's name, not at its type: folding `q : query { … } = …` should keep `q`
///   visible, which is what an outline of the file is for.
/// - a **`---` doc block**, which is prose and usually the longest thing in the file.
///   `FoldingRangeKind::Comment` is what lets an editor offer "fold all comments"
///   separately from "fold all definitions".
/// - a **`catalog` declaration**, which is a schema's worth of tables in one block.
///
/// A one-line definition gets no range. An editor given a range whose start and end are
/// the same line either ignores it or folds a line into itself, and neither is a fold
/// the reader asked for.
pub fn folding_ranges(ws: &Workspace) -> Vec<FoldingRange> {
    let md = &ws.modules[ws.root];
    let text = &md.text;
    let p = Positions::new(text);
    let mut out: Vec<FoldingRange> = Vec::new();
    for d in &md.module.defs {
        let start = p.position(d.span.start as usize);
        let end = p.position(d.span.end as usize);
        if end.line > start.line {
            out.push(FoldingRange {
                start_line: start.line,
                start_character: Some(start.character),
                end_line: end.line,
                // The body's last line is often `}`, and folding *through* the brace
                // reads better than folding up to it: the closing line is what tells
                // the reader the block ended.
                end_character: Some(end.character),
                kind: None,
                collapsed_text: None,
            });
        }
    }
    // A `catalog "schema" { … }` block. It does not survive lowering as one node —
    // each entry becomes its own table definition — so the *parse tree* is where the
    // block still exists as a block. Re-parsing here is cheap (the file was parsed to
    // open it) and keeps this function independent of how the AST is shaped.
    {
        let parse = cagara_syntax::parse(text);
        for node in parse.syntax().descendants() {
            if node.kind() != cagara_syntax::SyntaxKind::CatalogDecl {
                continue;
            }
            let r = node.text_range();
            let start = p.position(u32::from(r.start()) as usize);
            let end = p.position(u32::from(r.end()) as usize);
            if end.line > start.line {
                out.push(FoldingRange {
                    start_line: start.line,
                    start_character: Some(start.character),
                    end_line: end.line,
                    end_character: Some(end.character),
                    kind: None,
                    collapsed_text: None,
                });
            }
        }
    }
    // The `---` blocks. A block is a run of lines each starting with `---` after
    // indentation; `starts_its_line` is the same rule `cagara_syntax::docs` uses to
    // decide what documents what, so a block folded here is a block that is read as
    // documentation there.
    let mut run: Option<(usize, usize)> = None;
    for (i, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        // The doc marker, from the one place it is defined: the LSP folds the same
        // blocks the parser reads as documentation.
        if trimmed.starts_with(cagara_syntax::docs::ITEM_MARKER) {
            run = match run {
                Some((first, _)) => Some((first, i)),
                None => Some((i, i)),
            };
        } else if let Some((first, last)) = run.take() {
            if last > first {
                out.push(FoldingRange {
                    start_line: first as u32,
                    start_character: None,
                    end_line: last as u32,
                    end_character: None,
                    kind: Some(FoldingRangeKind::Comment),
                    collapsed_text: None,
                });
            }
        }
    }
    if let Some((first, last)) = run {
        if last > first {
            out.push(FoldingRange {
                start_line: first as u32,
                start_character: None,
                end_line: last as u32,
                end_character: None,
                kind: Some(FoldingRangeKind::Comment),
                collapsed_text: None,
            });
        }
    }
    out.sort_by_key(|r| (r.start_line, r.end_line));
    out
}
