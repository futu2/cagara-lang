//! One byte-offset → line/column rule for the whole workspace.
//!
//! The lexer, the parser's layout and the documentation model treat `\n`,
//! `\r\n` and a bare `\r` as one line break. A line index used for diagnostics
//! has to agree: a CR-only file (an old Mac export, a generator with the wrong
//! newline) is rare but real, and counting only `\n` would put every
//! diagnostic in it on line 1. The same rule is used by `cagara-hir`'s line
//! table, the formatter's error positions and `docs`, so there is one answer to
//! "which line is this byte on".
//!
//! Columns are **characters**, one-based, not bytes: `docs/DIAGNOSTICS.md`
//! promises a character column, and a byte column moves after every multi-byte
//! character. A caller that needs bytes (the language server slices text) asks
//! the byte offset separately.

/// The content range of every line, in order.
///
/// The break itself (`\n`, `\r\n` or `\r`) is not part of the range. A text
/// ending in a break has a final empty line, so `spans().len()` is the number
/// of lines a reader sees.
pub fn line_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 32 + 1);
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes.get(i) {
            Some(b'\n') => {
                out.push((start, i));
                i += 1;
                start = i;
            }
            Some(b'\r') => {
                out.push((start, i));
                i += 1;
                if bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                start = i;
            }
            Some(_) => i += 1,
            None => break,
        }
    }
    out.push((start, bytes.len()));
    out
}

/// The byte offset where each line starts, always including `0`.
pub fn line_starts(text: &str) -> Vec<usize> {
    line_spans(text)
        .into_iter()
        .map(|(start, _)| start)
        .collect()
}

/// The one-based line number of `offset`, given [`line_starts`].
///
/// An offset past the end of the text is the last line's; a line index built
/// from the same text cannot be shorter than the offset's line.
pub fn line_at(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&s| s <= offset).max(1)
}

/// The one-based line and character column of `offset`.
///
/// An offset inside a multi-byte character counts as that character's start;
/// an offset past the text is the text's length. The column is the count of
/// characters between the line's start and `offset`, plus one, so the first
/// character of a line is column 1.
pub fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let starts = line_starts(text);
    let line = line_at(&starts, offset);
    let line_start = starts.get(line - 1).copied().unwrap_or(0);
    let col = text
        .get(line_start..offset)
        .map_or(1, |before| before.chars().count() + 1);
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newline_ends_a_line() {
        assert_eq!(line_spans("a\nb\n"), vec![(0, 1), (2, 3), (4, 4)]);
        assert_eq!(line_starts("a\nb\n"), vec![0, 2, 4]);
        assert_eq!(line_col("ab\ncé d", 7), (2, 4));
    }

    /// `\r\n` is one break, and the `\r` is not a column of the next line.
    #[test]
    fn a_carriage_return_line_feed_is_one_break() {
        assert_eq!(line_spans("a\r\nb"), vec![(0, 1), (3, 4)]);
        assert_eq!(line_starts("a\r\nb"), vec![0, 3]);
        assert_eq!(line_col("a\r\nb", 3), (2, 1));
    }

    /// A bare `\r` ends a line too: the lexer treats it as a break, so a
    /// diagnostic in a CR-only file must not report line 1 for everything.
    #[test]
    fn a_bare_carriage_return_ends_a_line() {
        assert_eq!(line_spans("a\rb\rc"), vec![(0, 1), (2, 3), (4, 5)]);
        assert_eq!(line_starts("a\rb\rc"), vec![0, 2, 4]);
        assert_eq!(line_col("a\rb\rc", 4), (3, 1));
    }

    /// An offset inside a multi-byte character snaps back to its start, and a
    /// column past the text is the last character's position.
    #[test]
    fn offsets_are_clamped_to_characters_and_the_text() {
        let text = "é\nx";
        assert_eq!(line_col(text, 1), (1, 1), "the second byte of `é`");
        assert_eq!(line_col(text, 999), (2, 2), "past the text");
        assert_eq!(line_col("", 0), (1, 1));
    }
}
