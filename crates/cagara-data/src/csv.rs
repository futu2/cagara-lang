//! CSV: a header record, then one record per row.
//!
//! The reader is deliberately small and complete for the RFC 4180 shape:
//! comma-separated fields, `"` quoting with `""` for a literal quote, a quoted
//! field may hold a comma or a newline. CRLF and LF both end a record.
//!
//! Two decisions are the language's, not the format's:
//!
//! * Every cell is a **string**, because a CSV cell has no type. A column of
//!   account numbers must not become an `int` because its digits happen to
//!   parse — the leading zeros would be gone and the comparison would silently
//!   mean something else. The query converts with `toInt`/`toFloat`/`toDate`.
//! * An **empty unquoted** cell is `NULL`; an empty *quoted* cell is the empty
//!   string. That is the only way a CSV file can tell the two apart, and both
//!   are common in exports.

use crate::{Cell, Error, Table};

/// One field of one record.
struct Field {
    text: String,
    /// Written inside quotes. It decides what an empty field means.
    quoted: bool,
}

/// One source record, with the one fact the field list cannot express: whether
/// it was written as a blank line. A blank line is a one-field record whose
/// cell is the absent value; for a multi-column header it is still ignored, as
/// arbitrary blank lines between records are not data.
struct Record {
    fields: Vec<Field>,
    blank: bool,
}

pub(crate) fn parse(text: &str) -> Result<Table, Error> {
    let records = records(text)?;
    let Some(header) = records.first() else {
        return Err(Error::new(
            "the CSV file is empty: it has no header row to name its columns",
        ));
    };
    let mut columns: Vec<String> = Vec::with_capacity(header.fields.len());
    for (index, field) in header.fields.iter().enumerate() {
        if field.text.is_empty() {
            return Err(Error::new(format!(
                "the CSV header has no name for column {}",
                index + 1
            )));
        }
        if columns.iter().any(|name| name == &field.text) {
            return Err(Error::new(format!(
                "the CSV header names the column `{}` twice; every column must have one name",
                field.text
            )));
        }
        columns.push(field.text.clone());
    }
    let width = columns.len();
    let mut rows = Vec::with_capacity(records.len().saturating_sub(1));
    for (index, record) in records.iter().enumerate().skip(1) {
        let row = index + 1;
        // A blank line is a one-column NULL row; with several columns there is
        // no width for it to match, and blank lines between records stay
        // ignored as before.
        if record.blank && width != 1 {
            continue;
        }
        if record.fields.len() != width {
            return Err(Error::new(format!(
                "row {row} of the CSV file has {} field{}, but the header has {width}",
                record.fields.len(),
                if record.fields.len() == 1 { "" } else { "s" }
            )));
        }
        rows.push(
            record
                .fields
                .iter()
                .map(|field| match (field.quoted, field.text.is_empty()) {
                    // A quoted empty field is the empty string; an unquoted one
                    // is the absent value. Neither can be told from the other
                    // any other way. A blank line in a one-column file is such
                    // an unquoted empty field, which is how SQL NULL is written
                    // when there is no comma to separate it from the next cell.
                    (false, true) => Cell::Null,
                    (_, _) => Cell::Str(field.text.clone()),
                })
                .collect(),
        );
    }
    Ok(Table { columns, rows })
}

/// Split the text into records of fields.
fn records(text: &str) -> Result<Vec<Record>, Error> {
    let mut records = Vec::new();
    let mut record: Vec<Field> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut in_quotes = false;
    // A closing quote ends the field: only a delimiter or a record terminator
    // may follow. Without this, `"x"y` was silently read as `xy`.
    let mut after_quote = false;
    // Whether this record has consumed a character other than its terminator.
    // It is how a blank line is told from a one-field row.
    let mut started = false;
    let mut row = 1usize;
    let mut chars = text.chars().peekable();

    let end_field = |record: &mut Vec<Field>, field: &mut String, quoted: &mut bool| {
        record.push(Field {
            text: std::mem::take(field),
            quoted: *quoted,
        });
        *quoted = false;
    };

    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        in_quotes = false;
                        after_quote = true;
                    }
                }
                _ => field.push(c),
            }
            continue;
        }
        if after_quote && !matches!(c, ',' | '\r' | '\n') {
            return Err(Error::new(format!(
                "row {row} of the CSV file has text after a closing quote; \
                 a quoted field ends at its closing quote, before a comma or the end of the row"
            )));
        }
        match c {
            '"' => {
                if !field.is_empty() || quoted {
                    return Err(Error::new(format!(
                        "row {row} of the CSV file has a quote inside an unquoted field; \
                         quote the whole field to include one"
                    )));
                }
                quoted = true;
                in_quotes = true;
                after_quote = false;
                started = true;
            }
            ',' => {
                end_field(&mut record, &mut field, &mut quoted);
                after_quote = false;
                started = true;
            }
            '\r' | '\n' => {
                after_quote = false;
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                let was_blank = !started && record.is_empty();
                end_field(&mut record, &mut field, &mut quoted);
                if was_blank {
                    // Keep the blank as a one-field record: `parse` decides
                    // whether that is a one-column NULL row or an ignored
                    // divider, once the header has told it the width.
                    records.push(Record {
                        fields: std::mem::take(&mut record),
                        blank: true,
                    });
                    row += 1;
                } else if started || record.len() > 1 {
                    records.push(Record {
                        fields: std::mem::take(&mut record),
                        blank: false,
                    });
                    row += 1;
                } else {
                    record.clear();
                }
                started = false;
            }
            _ => {
                field.push(c);
                started = true;
            }
        }
    }
    if in_quotes {
        return Err(Error::new(format!(
            "row {row} of the CSV file has an unclosed quoted field; \
             a literal quote is written `\"\"`"
        )));
    }
    if started || !record.is_empty() || !field.is_empty() {
        end_field(&mut record, &mut field, &mut quoted);
        records.push(Record {
            fields: record,
            blank: false,
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        parse(text).unwrap()
    }

    #[test]
    fn a_header_and_rows() {
        let t = table("cino,name\n170290003760669,Ada\n170290003710224,Bob\n");
        assert_eq!(t.columns, ["cino", "name"]);
        assert_eq!(
            t.rows[0],
            [Cell::Str("170290003760669".into()), Cell::Str("Ada".into())]
        );
        assert_eq!(t.rows.len(), 2);
    }

    #[test]
    fn text_after_a_closing_quote_is_rejected() {
        for bad in ["a\n\"x\"y\n", "a\n\"x\" y\n"] {
            let e = parse(bad).expect_err("a field cannot continue after its closing quote");
            assert!(e.to_string().contains("after a closing quote"), "{e}");
        }
        // The delimiters that may follow a closing quote still work.
        assert_eq!(
            parse("a,b\n\"x\",y\n").unwrap().rows[0],
            [Cell::Str("x".into()), Cell::Str("y".into())]
        );
        assert_eq!(
            parse("a\n\"x\"\n").unwrap().rows[0],
            [Cell::Str("x".into())]
        );
    }

    #[test]
    fn a_trailing_newline_is_not_a_row() {
        assert_eq!(table("a\n1\n").rows.len(), 1);
        assert_eq!(table("a\n1").rows.len(), 1);
        assert_eq!(table("a\n").rows.len(), 0);
    }

    #[test]
    fn quoting_keeps_commas_quotes_and_newlines() {
        let t = table("a,b\n\"x,y\",\"he said \"\"hi\"\"\"\n\"two\nlines\",\n");
        assert_eq!(t.rows[0][0], Cell::Str("x,y".into()));
        assert_eq!(t.rows[0][1], Cell::Str("he said \"hi\"".into()));
        assert_eq!(t.rows[1][0], Cell::Str("two\nlines".into()));
        assert_eq!(t.rows[1][1], Cell::Null);
    }

    #[test]
    fn an_empty_quoted_cell_is_the_empty_string() {
        let t = table("a\n\"\"\n");
        assert_eq!(t.rows, vec![vec![Cell::Str(String::new())]]);
    }

    #[test]
    fn a_blank_line_is_a_one_column_null() {
        let t = table("a\n\n");
        assert_eq!(t.rows, vec![vec![Cell::Null]]);
        let t = table("a\n1\n\n");
        assert_eq!(t.rows, vec![vec![Cell::Str("1".into())], vec![Cell::Null]]);
        // With more than one column a blank line is still just a divider.
        let t = table("a,b\n1,2\n\n3,4\n");
        assert_eq!(t.rows.len(), 2);
    }

    #[test]
    fn a_header_only_file_has_columns_and_no_rows() {
        let t = table("a,b\n");
        assert_eq!(t.columns, ["a", "b"]);
        assert!(t.rows.is_empty());
    }

    #[test]
    fn windows_line_endings() {
        let t = table("a\r\n1\r\n2\r\n");
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[1][0], Cell::Str("2".into()));
    }

    #[test]
    fn a_short_row_names_itself() {
        let e = parse("a,b\n1\n").unwrap_err();
        assert!(e.message().contains("row 2"), "{e}");
        assert!(e.message().contains("header has 2"), "{e}");
    }

    #[test]
    fn an_unclosed_quote_is_an_error() {
        let e = parse("a\n\"x\n").unwrap_err();
        assert!(e.message().contains("unclosed"), "{e}");
    }

    #[test]
    fn an_empty_file_is_an_error() {
        assert!(parse("").is_err());
    }

    #[test]
    fn a_duplicate_header_is_an_error() {
        let e = parse("a,a\n1,2\n").unwrap_err();
        assert!(e.message().contains("twice"), "{e}");
    }
}
