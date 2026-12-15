//! One byte-offset ↔ LSP UTF-16 position mapping shared by every feature, plus diagnostic ranges.

use cagara_hir::workspace::Diag;
use line_index::{LineIndex, TextRange, TextSize, WideEncoding};
use lsp_types::{Position, Range};

pub(crate) fn root_range(p: &Positions, start: usize, end: usize) -> Range {
    Range {
        start: p.position(start),
        end: p.position(end),
    }
}

/// Byte↔position mapping for one text. Built once per request: line-index
/// scans the text once and binary-searches after, where per-call rescans
/// made hover and highlights O(lines × occurrences) on large files.
pub(crate) struct Positions<'a> {
    text: &'a str,
    idx: LineIndex,
}

impl<'a> Positions<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Positions {
            text,
            idx: LineIndex::new(text),
        }
    }

    /// Byte offset of an LSP position (UTF-16 columns), clamped to the
    /// line's end; None for a line the text does not have.
    pub(crate) fn offset(&self, pos: Position) -> Option<usize> {
        let line = self.idx.line(pos.line)?;
        let end = self.line_end(line);
        let wide = line_index::WideLineCol {
            line: pos.line,
            col: pos.character,
        };
        let Some(lc) = self.idx.to_utf8(WideEncoding::Utf16, wide) else {
            // A column so large the wide-character walk overflows: the line
            // end, where a per-unit walk would also stop.
            return Some(end);
        };
        // The byte offset is the line's start plus the UTF-8 column, added in
        // `usize`. `LineIndex::offset` does the same sum in `u32` — the type
        // LSP columns and `TextSize` are both made of — so a column near
        // `u32::MAX` on any line but the first overflowed it: a panic in a debug
        // build, and in release a *wrapped* offset that landed on an earlier
        // line and answered about the wrong text. Saturating here leaves the
        // clamp below to do its job.
        let mut offset = usize::from(line.start()).saturating_add(lc.col as usize);
        // `to_utf8` does not clamp the column to the line: a column past the
        // end would land in the next line or past the text.
        if offset > end {
            return Some(end);
        }
        // A column inside a multi-byte character rounds up to its end, like
        // walking the line's UTF-16 units does.
        if !self.text.is_char_boundary(offset) {
            offset += self.text[offset..].chars().next()?.len_utf8();
        }
        Some(offset)
    }

    /// Where a walk over a line's characters stops: its content end, before
    /// the newline that line-index's range includes.
    pub(crate) fn line_end(&self, line: TextRange) -> usize {
        let end = usize::from(line.end());
        if end > usize::from(line.start()) && self.text.as_bytes().get(end - 1) == Some(&b'\n') {
            end - 1
        } else {
            end
        }
    }

    /// Byte offset where a zero-based line starts, or `None` when the text has
    /// no such line.
    pub(crate) fn line_start(&self, line: u32) -> Option<usize> {
        self.idx.line(line).map(|r| usize::from(r.start()))
    }

    /// Byte offset where a zero-based line's content ends, before its newline.
    pub(crate) fn content_end(&self, line: u32) -> Option<usize> {
        self.idx.line(line).map(|r| self.line_end(r))
    }

    /// LSP position of a byte offset, floored to a char boundary.
    pub(crate) fn position(&self, offset: usize) -> Position {
        let mut offset = offset.min(usize::from(self.idx.len()));
        let lc = loop {
            match self.idx.try_line_col(TextSize::new(offset as u32)) {
                Some(lc) => break lc,
                // Inside a multi-byte character: floor to its start.
                None => offset -= 1,
            }
        };
        Position {
            line: lc.line,
            character: self
                .idx
                .to_wide(WideEncoding::Utf16, lc)
                .map_or(lc.col, |w| w.col),
        }
    }
}

/// A diagnostic's range from its line, byte column, and width in chars.
///
/// The diagnostic stores a 1-based **byte** column (`Diag::col`) and a width in
/// **characters**; the protocol counts UTF-16 units, so the conversion is
/// [`Positions`]' job — the same one hover and highlights use. This function
/// only turns the column into a byte offset and the width into an end offset
/// inside the line; it must not compute a UTF-16 column itself, because a byte
/// column and a character column agree on ASCII and stop agreeing exactly where
/// a second implementation would be wrong.
pub(crate) fn diag_range(p: &Positions, d: &Diag) -> Range {
    // `line: 0` means "no position" (see `Diag`'s `Display`): the file could
    // not be read, so there is no line to point at. The range stays the first
    // unit of line 0, which is what this function always returned for it.
    if d.line == 0 {
        return Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 1,
            },
        };
    }
    let line = (d.line - 1) as u32;
    let Some(line_start) = p.line_start(line) else {
        // A line the text does not have: no offset can name it, so point at the
        // document's start rather than at a position the client would reject.
        return Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 0,
            },
        };
    };
    // `d.source` is the line with its trailing whitespace trimmed, and the
    // underline never reached into that tail: it ends where the excerpt ends.
    let line_end = line_start
        .saturating_add(d.source.len())
        .min(p.content_end(line).unwrap_or(line_start));
    // The start is the line's first byte plus the 1-based byte column. A column
    // that lands past the visible line (a diagnostic in the trimmed tail) is
    // clamped to the line's end, and a byte inside a character is floored to
    // that character's start, so the slicing below is always valid UTF-8.
    let mut start = line_start
        .saturating_add(d.col.saturating_sub(1))
        .min(line_end);
    while !p.text.is_char_boundary(start) {
        start -= 1;
    }
    // The width is a character count: take that many characters from the start,
    // never past the line, and convert the end byte offset the same way.
    let mut end = start;
    for _ in 0..d.width.max(1) {
        let Some(c) = p.text[end..line_end].chars().next() else {
            break;
        };
        end += c.len_utf8();
    }
    let start = p.position(start);
    let end = p.position(end);
    Range {
        start,
        // An empty line (or a width that runs off it) still underlines one
        // unit, which is what the old arithmetic did.
        end: if end == start {
            Position {
                line: start.line,
                character: start.character + 1,
            }
        } else {
            end
        },
    }
}
