//! Turning a whole-file formatting result into the edits that produce it.
//!
//! `cagara_fmt` formats a file as a unit, and the language server used to hand
//! the client one edit spanning line 0 to the end of the file. An editor pays
//! for that edit in full: every token, fold and bracket guide is invalidated,
//! the undo entry is a copy of the whole file, the cursor and selection move,
//! and a client that mirrors the buffer elsewhere — a vim or neovim extension —
//! is handed every line to push back. Formatting one definition of a thousand
//! therefore cost the editor a whole-file change, which is the one thing
//! formatting a single definition should never cost.
//!
//! The edits here cover only the lines that differ. They are found with
//! `similar`'s line-level patience diff: a line that occurs exactly once in
//! both texts is one the formatter neither duplicated nor dropped, so it
//! anchors the two and the gaps between anchors are compared again. A
//! re-laid-out definition becomes one small edit, and the definitions around it
//! are not touched at all.

use lsp_types::{Position, Range, TextEdit};
use similar::{Algorithm, TextDiff};

/// Edits that turn `old` into `new`, one per run of changed lines.
///
/// Ranges are in `old` and ascending, so a client applies them back to front,
/// and applying all of them reproduces `new`: outside the hunks both texts have
/// the same lines, and a hunk's `new_text` is the run of new lines that
/// replaced its old ones.
pub fn between(old: &str, new: &str) -> Vec<TextEdit> {
    let old_lines = split(old);
    let new_lines = split(new);
    let end_of_old = end_position(&old_lines);
    // Diff the same LF-split lines the ranges below index. `diff_lines`
    // tokenises on `\r`, `\r\n` and `\n` while `split` and the LSP position
    // mapping here count only `\n`; a lone `\r` then made hunk indices point
    // past the end of `old_lines`/`new_lines` and panicked.
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .diff_slices(&old_lines, &new_lines);
    diff.grouped_ops(0)
        .into_iter()
        .filter_map(|group| {
            let first = group.first()?;
            let last = group.last()?;
            let old_start = first.old_range().start;
            let old_end = last.old_range().end;
            let new_start = first.new_range().start;
            let new_end = last.new_range().end;
            (old_start != old_end || new_start != new_end).then(|| TextEdit {
                range: Range {
                    start: Position {
                        line: old_start as u32,
                        character: 0,
                    },
                    // A hunk that runs to the end of the old text ends where the
                    // text ends, which is a column past the last character when
                    // the file does not end with a newline.
                    end: if old_end == old_lines.len() {
                        Position {
                            line: end_of_old.0,
                            character: end_of_old.1,
                        }
                    } else {
                        Position {
                            line: old_end as u32,
                            character: 0,
                        }
                    },
                },
                new_text: new_lines[new_start..new_end].concat(),
            })
        })
        .collect()
}

/// The lines of `text`, each keeping its newline, so concatenating a run of
/// them reproduces exactly the bytes between two line boundaries.
fn split(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// The position just past the last character: the start of the line after the
/// last one when the text ends with a newline, otherwise the column after the
/// last character.
fn end_position(lines: &[&str]) -> (u32, u32) {
    match lines.last() {
        None => (0, 0),
        Some(last) if last.ends_with('\n') => (lines.len() as u32, 0),
        // UTF-16 code units, not characters or bytes: the protocol counts in
        // UTF-16, so an astral character at the end of the last line is two
        // columns. Counting `chars()` put the range one unit short of the end,
        // and a client that applies the edit in UTF-16 units left the final
        // character's low surrogate behind — a corrupted file.
        Some(last) => ((lines.len() - 1) as u32, last.encode_utf16().count() as u32),
    }
}

/// Splicing edits back into the text, the way a client does.
///
/// Kept next to the code that mints the ranges, so the round trip is checked
/// against the same reading of a position that produced them.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn apply(old: &str, edits: &[TextEdit]) -> String {
        // UTF-16 columns, the same reading of a position the ranges were minted
        // with: counting chars would shift every edit after a non-BMP character.
        let positions = crate::analysis::Positions::new(old);
        let mut out = old.to_string();
        // Back to front: each range is in the old text, so applying a later
        // one first leaves the earlier offsets valid.
        for edit in edits.iter().rev() {
            let start = positions.offset(edit.range.start).unwrap();
            let end = positions.offset(edit.range.end).unwrap();
            out.replace_range(start..end, &edit.new_text);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::apply;
    use super::*;

    /// An edit as `(start_line, end_line, text)`, so a failure says what the
    /// edits were rather than just that two structs differ. Every edit is
    /// checked to start at a line boundary on the way; the one exception, an
    /// edit ending past the last character, has its own test.
    fn shape(edits: &[TextEdit]) -> Vec<(u32, u32, String)> {
        edits
            .iter()
            .map(|e| {
                assert_eq!(e.range.start.character, 0, "an edit starts at a line");
                assert_eq!(e.range.end.character, 0, "an edit ends at a line");
                (e.range.start.line, e.range.end.line, e.new_text.clone())
            })
            .collect()
    }

    #[test]
    fn identical_text_needs_no_edits() {
        assert!(between("a\nb\n", "a\nb\n").is_empty());
        assert!(between("", "").is_empty());
    }

    #[test]
    fn a_changed_line_is_one_edit() {
        let edits = between("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(shape(&edits), vec![(1, 2, "B\n".to_string())]);
    }

    #[test]
    fn a_line_that_becomes_three_is_one_edit() {
        let edits = between("a\nq = x & y\nc\n", "a\nq = x\n  & y\nc\n");
        assert_eq!(shape(&edits), vec![(1, 2, "q = x\n  & y\n".to_string())]);
    }

    #[test]
    fn changed_lines_that_are_far_apart_stay_apart() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nB\nc\nd\ne\nf\nG\nh\n";
        let edits = between(old, new);
        assert_eq!(
            shape(&edits),
            vec![(1, 2, "B\n".to_string()), (6, 7, "G\n".to_string())]
        );
        assert_eq!(apply(old, &edits), new);
    }

    #[test]
    fn a_repeated_line_does_not_pair_up_wrongly() {
        // `}` appears three times on each side, so it anchors nothing; the one
        // changed line between the second and third is still found on its own.
        let old = "x\n}\ny\n}\nz\n}\n";
        let new = "x\n}\ny\n}\nZ\n}\n";
        let edits = between(old, new);
        assert_eq!(shape(&edits), vec![(4, 5, "Z\n".to_string())]);
        assert_eq!(apply(old, &edits), new);
    }

    #[test]
    fn appending_uses_the_document_end() {
        let edits = between("a\nb\n", "a\nb\nc\n");
        assert_eq!(shape(&edits), vec![(2, 2, "c\n".to_string())]);
        assert_eq!(apply("a\nb\n", &edits), "a\nb\nc\n");
    }

    #[test]
    fn a_file_without_a_final_newline_ends_at_its_last_column() {
        let edits = between("a\nb", "a\nbc");
        let [edit] = edits.as_slice() else {
            panic!("{edits:?}")
        };
        assert_eq!(
            edit.range.start,
            Position {
                line: 1,
                character: 0
            }
        );
        assert_eq!(
            edit.range.end,
            Position {
                line: 1,
                character: 1
            }
        );
        assert_eq!(apply("a\nb", &edits), "a\nbc");
    }

    #[test]
    fn the_end_of_a_text_is_chars_not_bytes() {
        // The last line holds a two-byte character and no newline: the end
        // position is column 2, not byte 3.
        let edits = between("a\né", "a\néé");
        let [edit] = edits.as_slice() else {
            panic!("{edits:?}")
        };
        assert_eq!(
            edit.range.end,
            Position {
                line: 1,
                character: 1
            }
        );
        assert_eq!(apply("a\né", &edits), "a\néé");
    }

    #[test]
    fn a_cr_inside_a_comment_does_not_misindex_the_diff() {
        // The formatter preserves a lone CR inside a block comment. `similar`'s
        // line tokenizer treats CR as a line break while this module and the
        // LSP position mapping count only LF; the hunk indices used to point
        // past the end of the split vectors and panic.
        let old = "x = 1 {- a\rb -}  +  2\n";
        let new = cagara_fmt::format(old).expect("parses").text;
        let edits = between(old, &new);
        assert_eq!(apply(old, &edits), new);
    }

    #[test]
    fn an_empty_file_becomes_the_formatted_one() {
        let edits = between("", "main = 1\n");
        assert_eq!(shape(&edits), vec![(0, 0, "main = 1\n".to_string())]);
        assert_eq!(apply("", &edits), "main = 1\n");
    }

    #[test]
    fn edits_reproduce_what_the_formatter_wrote() {
        // Whole-file layout changes, a comment moving, and a definition left
        // alone, which is the mix a real format request sees.
        let old = "--- A table.\nusers : query { id = int } = table \"p\" \"users\"\n\n\
                   q = users & where .id > 1 & select { x = .id }\n\n\
                   already_formatted = 1\n";
        let new = cagara_fmt::format(old).expect("parses").text;
        assert_ne!(
            old, new,
            "the sample has to change for this to test anything"
        );
        let edits = between(old, &new);
        assert_eq!(apply(old, &edits), new);
        assert!(
            edits.len() <= 3,
            "a re-laid-out file is a handful of edits, not {}",
            edits.len()
        );
    }
}
