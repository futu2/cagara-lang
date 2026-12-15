//! Quick fixes and suggestions the editor offers for a diagnostic at the cursor.

use super::diagnostics::*;
use super::positions::*;
use cagara_hir::compile_diagnostics;
use cagara_hir::workspace::Workspace;
use cagara_syntax::ast::Span;
use lsp_types::{Position, Range, TextEdit};
use std::collections::HashSet;

/// One fix the language server can offer for a diagnostic at the cursor.
pub struct Fix {
    pub title: String,
    /// The edits to apply together. A rename touches two places — the operand
    /// and every reference to the renamed column in the predicate — so a fix is
    /// a list, not one edit.
    pub edits: Vec<TextEdit>,
}

/// Text edits for the diagnostics that overlap `range`.
///
/// Two sources, in this order:
///
/// 1. The **suggestion the diagnostic carries** (`Diag::suggestions`). The
///    checker knows the span and the rewrite — a join's shared column can be
///    renamed in the operand and in the predicate, and a nullable mismatch wraps
///    the column it refused — so the edit is data, not a guess.
/// 2. The rules that are read off the message, for the diagnostics that carry
///    no suggestion: a sort key that does not say its direction, a `maybe` used
///    where a present value is wanted (wrap it in `coalesce`), and a name a
///    "did you mean" already resolved.
///
/// A `maybe` mismatch is in *both*: the checker keeps the span of every column
/// access, so the projection's refusal can name the column it refused and the
/// suggestion arrives with the diagnostic. The message rule stays as the
/// fallback for a diagnostic that arrives without one.
pub fn code_actions(ws: &Workspace, range: Range) -> Vec<Fix> {
    let md = &ws.modules[ws.root];
    let p = Positions::new(&md.text);
    let root = md.path.display().to_string();
    let mut out = Vec::new();
    // What the diagnostic itself knows first: a suggestion is a span and a
    // rewrite the checker decided, so it needs no reading of the message.
    let mut answered: HashSet<(Range, String)> = HashSet::new();
    for d in compile_diagnostics(ws).iter().filter(|d| d.path == root) {
        if d.suggestions.is_empty() {
            continue;
        }
        let r = diag_range(&p, d);
        if !overlaps(&r, &range) {
            continue;
        }
        for s in &d.suggestions {
            let Some(edits) = suggestion_edits(&p, &md.text, s) else {
                continue;
            };
            answered.insert((r, s.title.clone()));
            out.push(Fix {
                title: s.title.clone(),
                edits,
            });
        }
    }
    // Then the rules that are read off the message, for the diagnostics that
    // carry no suggestion.
    for Report {
        range: r, message, ..
    } in diagnostics_with(ws, cagara_sql::Dialect::Ansi)
    {
        if answered.iter().any(|(ar, _)| *ar == r) {
            continue;
        }
        if !overlaps(&r, &range) {
            continue;
        }
        let (Some(start), Some(end)) = (p.offset(r.start), p.offset(r.end)) else {
            continue;
        };
        let (Some(text), full) = (md.text.get(start..end), md.text.as_str()) else {
            continue;
        };
        if message.contains("a sort key must say its direction") {
            for (word, title) in [
                ("asc", "Say `asc`: `asc (…)`"),
                ("desc", "Say `desc`: `desc (…)`"),
            ] {
                out.push(Fix {
                    title: title.to_string(),
                    edits: vec![TextEdit {
                        range: r,
                        new_text: format!("{word} ({text})"),
                    }],
                });
            }
        } else if let Some(fix) = nullable_wrap(&message, full, &p, &r) {
            out.push(fix);
        } else if let Some(name) = suggested_name(&message) {
            // The message resolved the typo already; the edit renames the token
            // it means, which is the one closest to that name in the range.
            if let Some((s, e)) = closest_token(text, &name) {
                out.push(Fix {
                    title: format!("Rename to `{name}`"),
                    edits: vec![TextEdit {
                        range: root_range(&p, start + s, start + e),
                        new_text: name,
                    }],
                });
            }
        }
    }
    out
}

/// Do the two ranges touch? Line-only overlap is enough: the client asks about
/// the cursor's selection, and a diagnostic one line away is not it.
pub(super) fn overlaps(a: &Range, b: &Range) -> bool {
    a.end.line >= b.start.line && b.end.line >= a.start.line
}

/// Turn one suggestion into the edits the client applies.
///
/// `Retoken` is the one that reads the text: it rewrites every occurrence of a
/// token *inside* a span, which is how a join predicate's `.<id` follows the
/// column it was renamed to.
pub(super) fn suggestion_edits(
    p: &Positions,
    text: &str,
    s: &cagara_hir::workspace::Suggestion,
) -> Option<Vec<TextEdit>> {
    use cagara_hir::workspace::SuggestionEdit;
    let mut edits = Vec::new();
    for e in &s.edits {
        match e {
            SuggestionEdit::Surround {
                span,
                before,
                after,
            } => {
                let r = span_range(p, *span)?;
                edits.push(TextEdit {
                    range: Range {
                        start: r.start,
                        end: r.start,
                    },
                    new_text: before.clone(),
                });
                edits.push(TextEdit {
                    range: Range {
                        start: r.end,
                        end: r.end,
                    },
                    new_text: after.clone(),
                });
            }
            SuggestionEdit::Retoken { span, from, to } => {
                let (start, end) = (span.start as usize, span.end as usize);
                let body = text.get(start..end)?;
                for (i, _) in body.match_indices(from.as_str()) {
                    edits.push(TextEdit {
                        range: span_range(
                            p,
                            Span {
                                start: (start + i) as u32,
                                end: (start + i + from.len()) as u32,
                            },
                        )?,
                        new_text: to.clone(),
                    });
                }
            }
        }
    }
    (!edits.is_empty()).then_some(edits)
}

pub(super) fn span_range(p: &Positions, span: Span) -> Option<Range> {
    let (start, end) = (span.start as usize, span.end as usize);
    (start <= end).then(|| root_range(p, start, end))
}

/// The name after "did you mean `…`?", if the message has one.
pub(super) fn suggested_name(message: &str) -> Option<String> {
    let rest = message.split("did you mean `").nth(1)?;
    let name = rest.split('`').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// The identifier inside `text` that is closest to `target`, by Levenshtein
/// distance, if any is close enough to be the typo rather than a coincidence.
/// The `coalesce` / `just` fix for a nullable mismatch, read off the message.
///
/// The message names both sides — `expected string, found maybe string` — and the
/// column it happened at (`field \`s\``), so both the direction and the token to
/// rewrite are in the text the diagnostic covers.
///
/// **This is a fallback, and nothing reaches it.** The checker does carry this
/// suggestion now (`check::ty::nullable_fix` builds it from the same message plus
/// the diagnostic's span), so `code_actions` finds it in `d.suggestions` and skips
/// this rule. Measured rather than assumed: instrumenting the guard below and
/// running the whole language-server suite showed the rule called once, with a
/// message that failed the guard, and the body never reached at all. It is kept
/// because it is the only thing that would cover "the checker had a suggestion but
/// the editor could not apply it" (`suggestion_edits` returning `None` skips
/// `answered`), which is a real if unexercised path — but the next reader should
/// know it is unproven rather than assume a test covers it.
///
/// When it *is* reached, the message must still be chained: it takes the last
/// `field \`…\`` as the column to wrap, which is why the checker's message for a
/// value inside a call is `field \`x\`: field \`s\`: …`. A message with a single
/// label names the projection field, and `.x` is not on the line — the column is.
pub(super) fn nullable_wrap(
    message: &str,
    text: &str,
    p: &Positions<'_>,
    r: &Range,
) -> Option<Fix> {
    if !message.contains("only one side is nullable") {
        return None;
    }
    let rest = message.split("expected ").nth(1)?;
    let (expected, found) = rest.split_once(", found ")?;
    // A type can contain spaces (`maybe string`, `list int`): cut at the `;`
    // that introduces the hint, not at the first space.
    let found = found.split(';').next().unwrap_or(found).trim();
    let expected = expected.trim();
    // The innermost field is the last one named: the outer prefix is the field
    // the expression sits in, the inner one is the value that would be wrapped.
    let field = message
        .match_indices("field `")
        .filter_map(|(i, _)| {
            let tail = &message[i + 7..];
            tail.find('`').map(|j| &tail[..j])
        })
        .last()?;
    let default = scalar_default(expected);
    let (before, after, title) = match (expected.starts_with("maybe "), found.starts_with("maybe "))
    {
        (false, true) => {
            let d = default?;
            // The infix fallback, the way it is written by hand — `(.s ?? "")`,
            // parenthesized so the rewrite is safe wherever the value sat.
            (
                "(".to_string(),
                format!(" ?? {d})"),
                format!("Use `?? {d}`"),
            )
        }
        (true, false) => (
            "just (".to_string(),
            ")".to_string(),
            "Wrap in `just`".to_string(),
        ),
        _ => return None,
    };
    // The column can sit anywhere on the line, not only inside the diagnostic's
    // range: the range covers the field the expression is in, and the type
    // mismatch is about the value inside it.
    let line_start = p.offset(Position {
        line: r.start.line,
        character: 0,
    })?;
    let line_end = p.offset(Position {
        line: r.start.line,
        character: u32::MAX,
    })?;
    let line = text.get(line_start..line_end)?;
    let (at, len) = column_span(line, field)?;
    let (from, to) = (line_start + at, line_start + at + len);
    Some(Fix {
        title,
        edits: vec![TextEdit {
            range: Range {
                start: p.position(from),
                end: p.position(to),
            },
            new_text: format!("{before}{}{after}", &text[from..to]),
        }],
    })
}

/// The offset and length of a column reference in `text`, preferring `.name`.
pub(super) fn column_span(text: &str, name: &str) -> Option<(usize, usize)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut bare = None;
    let mut i = 0;
    while let Some(j) = text[i..].find(name) {
        let at = i + j;
        let end = at + name.len();
        let before_ok = at == 0 || !is_word(text[..at].chars().next_back()?);
        let after_ok = text[end..].chars().next().is_none_or(|c| !is_word(c));
        if before_ok && after_ok {
            // `.name` is the reference a rewrite wants; keep looking for one.
            if text[..at].ends_with('.') {
                return Some((at - 1, name.len() + 1));
            }
            if bare.is_none() {
                bare = Some((at, name.len()));
            }
        }
        i = end;
        if i >= text.len() {
            break;
        }
    }
    bare
}

/// A value a missing one can stand for, per scalar type.
pub(super) fn scalar_default(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "string" => "\"\"",
        "int" => "0",
        "float" => "0.0",
        "bool" => "false",
        "date" => "currentDate",
        "timestamp" => "now",
        _ => return None,
    })
}

pub(super) fn closest_token(text: &str, target: &str) -> Option<(usize, usize)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut best: Option<(usize, usize, usize)> = None;
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (is_word(c), start) {
            (true, None) => start = Some(i),
            (true, Some(_)) => {}
            (false, Some(s)) => {
                let token = &text[s..i];
                if token != target {
                    let d = cagara_hir::suggest::edit_distance(token, target);
                    let limit = cagara_hir::suggest::typo_limit(target);
                    if d <= limit && best.is_none_or(|(_, _, b)| d < b) {
                        best = Some((s, i, d));
                    }
                }
                start = None;
            }
            (false, None) => {}
        }
    }
    if let Some(s) = start {
        let token = &text[s..];
        if token != target {
            let d = cagara_hir::suggest::edit_distance(token, target);
            let limit = cagara_hir::suggest::typo_limit(target);
            if d <= limit && best.is_none_or(|(_, _, b)| d < b) {
                best = Some((s, text.len(), d));
            }
        }
    }
    best.map(|(s, e, _)| (s, e))
}
