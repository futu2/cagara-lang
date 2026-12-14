//! Turning a data file into the literal rows a query can be built from.
//!
//! Cagara embeds data in the SQL it emits: a `values` table's rows are written
//! out at compile time. This crate is the part that reads a file and answers
//! "which rows, which columns, which values" — it knows CSV, JSON, TOML and
//! YAML and nothing about Cagara. The compiler decides what a column's type is
//! and how a row becomes an expression; this layer only keeps values as the
//! file wrote them, distinguishing the four scalar kinds the language has
//! literals for (`int`, `float`, `string`, `bool`) and carrying `NULL` and
//! arrays through.
//!
//! The row model is deliberately narrow. A data file is *tabular*: a header or
//! the union of the objects' keys names the columns, every row has a cell per
//! column, and a nested object is refused rather than flattened or stringified.
//! Guessing a shape from a nested document would make the query depend on data
//! the reader cannot see in the source.

use std::fmt;

mod csv;
mod objects;
mod toml_rows;
mod yaml;

/// A file format a data reader can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Format {
    Csv,
    Json,
    Toml,
    Yaml,
}

impl Format {
    /// Every reader name, in the order the reference lists them.
    pub const READERS: &'static [(&'static str, Format)] = &[
        ("csv", Format::Csv),
        ("json", Format::Json),
        ("toml", Format::Toml),
        ("yaml", Format::Yaml),
    ];

    /// The reader a source name spells, if it is one.
    pub fn reader(name: &str) -> Option<Self> {
        Self::READERS
            .iter()
            .find(|(reader, _)| *reader == name)
            .map(|(_, format)| *format)
    }

    /// The source name a diagnostic prints.
    pub fn name(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Toml => "toml",
            Format::Yaml => "yaml",
        }
    }

    /// A small integer for a caller that has to key a cache by format.
    pub fn index(self) -> u8 {
        match self {
            Format::Csv => 0,
            Format::Json => 1,
            Format::Toml => 2,
            Format::Yaml => 3,
        }
    }

    /// The inverse of [`Format::index`]. Only panic-free for a value `index`
    /// produced; a foreign byte is a caller bug, not user input.
    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Format::Csv),
            1 => Some(Format::Json),
            2 => Some(Format::Toml),
            3 => Some(Format::Yaml),
            _ => None,
        }
    }
}

/// One value in a data cell.
///
/// The variants are exactly the literal kinds the language can spell, plus the
/// absent value and a nested list. Keeping the file's four scalar kinds apart
/// is what lets `1` in JSON be an `int` while `1` in CSV stays the text `"1"`:
/// CSV carries no type information, so inventing one would silently reinterpret
/// a code that happens to be all digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// `NULL`: an empty unquoted CSV field, a JSON/TOML/YAML `null`, or a key
    /// missing from one row of a document whose objects need not agree.
    Null,
    Bool(bool),
    Int(i64),
    /// The literal's text, so a value like `0.1` reaches SQL as written rather
    /// than as the shortest round-trip of an `f64`.
    Float(String),
    Str(String),
    /// A JSON/TOML/YAML array. CSV has no nesting.
    List(Vec<Cell>),
}

impl Cell {
    /// Is this the absent value? The one question the row builder asks before
    /// deciding whether a column can be non-null.
    pub fn is_null(&self) -> bool {
        matches!(self, Cell::Null)
    }
}

/// A data file as a table: the columns in file order, and one value per column
/// per row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

impl Table {
    /// Nothing at all: an empty file, or an empty JSON array. It has no columns
    /// of its own, so the query that uses it needs an annotation.
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.rows.is_empty()
    }
}

/// Why a data file could not be read as a table.
///
/// The message is the whole diagnostic: it names the row or column it could,
/// because the compiler can only point at the reader call in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// The literal text of a finite `f64`, shaped like Cagara's float token.
///
/// The text is the shortest one that round-trips (`Debug` for `f64`), with one
/// normalisation: an exponent form gets a `.0` before the `e`, because the
/// language's float token is `[0-9]+\.[0-9]+([eE][+-]?[0-9]+)?` and `1e300`
/// alone would lex as an integer followed by a name. Writing `1.0e300` keeps
/// the value fractional and the literal legal.
///
/// A data column holds SQL literals, and SQL has no infinity or NaN, so a
/// non-finite value is a diagnostic rather than text that reaches the query.
pub(crate) fn float_text(value: f64, row: usize, column: &str) -> Result<Cell, Error> {
    if !value.is_finite() {
        return Err(Error::new(format!(
            "row {row}, column `{column}`: `{value}` is not a finite float, and a data column has \
             no infinity"
        )));
    }
    let text = format!("{value:?}");
    let text = match text.find(['e', 'E']) {
        Some(index) if !text[..index].contains('.') => {
            format!("{}.0{}", &text[..index], &text[index..])
        }
        _ => text,
    };
    Ok(Cell::Float(text))
}

/// Read `text` as `format`.
///
/// The text is a UTF-8 file's content. A leading BOM is transport metadata and
/// is dropped before parsing, for every format.
pub fn parse(format: Format, text: &str) -> Result<Table, Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match format {
        Format::Csv => csv::parse(text),
        Format::Json => objects::parse_json(text),
        Format::Toml => toml_rows::parse(text),
        Format::Yaml => yaml::parse(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reader_round_trips_through_its_name() {
        for (name, format) in Format::READERS {
            assert_eq!(Format::reader(name), Some(*format));
            assert_eq!(format.name(), *name);
            assert_eq!(Format::from_index(format.index()), Some(*format));
        }
        assert_eq!(Format::reader("xlsx"), None);
    }

    #[test]
    fn a_bom_is_not_part_of_the_first_column() {
        let table = parse(Format::Csv, "\u{feff}id\n1\n").unwrap();
        assert_eq!(table.columns, ["id"]);
    }

    #[test]
    fn a_float_text_round_trips_and_looks_fractional() {
        let values = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.1,
            1e300,
            -1e300,
            1e-300,
            f64::MIN_POSITIVE,
            f64::MAX,
            1e16,
            1234567890123456.0,
        ];
        for value in values {
            let Cell::Float(text) = float_text(value, 1, "x").unwrap() else {
                unreachable!("float_text only builds a float cell")
            };
            let parsed: f64 = text
                .parse()
                .unwrap_or_else(|e| panic!("{text:?} for {value:?} does not parse: {e}"));
            if value == 0.0 {
                assert_eq!(
                    parsed.is_sign_negative(),
                    value.is_sign_negative(),
                    "{text:?}"
                );
            } else {
                assert_eq!(parsed, value, "{text:?}");
            }
            assert!(
                text.contains('.') || text.contains('e') || text.contains('E'),
                "{text:?} does not look like a float"
            );
        }
        let Cell::Float(negative_zero) = float_text(-0.0, 1, "x").unwrap() else {
            unreachable!()
        };
        assert_eq!(negative_zero, "-0.0");
    }

    #[test]
    fn a_non_finite_float_names_the_cell_it_came_from() {
        for (value, text) in [
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
            (f64::NAN, "NaN"),
        ] {
            let error = float_text(value, 3, "x").unwrap_err();
            assert!(error.message().contains("row 3"), "{error}");
            assert!(error.message().contains("column `x`"), "{error}");
            assert!(error.message().contains(text), "{error}");
        }
    }

    #[test]
    fn every_format_reads_the_same_two_rows() {
        let cases = [
            ("csv", "id,name\n1,ada\n2, bob\n", vec!["1", "2"]),
            (
                "json",
                r#"[{"id": 1, "name": "ada"}, {"id": 2, "name": " bob"}]"#,
                vec!["1", "2"],
            ),
            (
                "toml",
                "[[row]]\nid = 1\nname = \"ada\"\n[[row]]\nid = 2\nname = \" bob\"\n",
                vec!["1", "2"],
            ),
            (
                "yaml",
                "- id: 1\n  name: ada\n- id: 2\n  name: ' bob'\n",
                vec!["1", "2"],
            ),
        ];
        for (name, text, ids) in cases {
            let format = Format::reader(name).unwrap();
            let table = parse(format, text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(table.columns, ["id", "name"], "{name}");
            assert_eq!(table.rows.len(), 2, "{name}");
            for (row, id) in table.rows.iter().zip(ids) {
                let cell = &row[0];
                let text = match cell {
                    Cell::Str(s) => s.clone(),
                    Cell::Int(i) => i.to_string(),
                    other => panic!("{name}: {other:?}"),
                };
                assert_eq!(text, id, "{name}");
            }
        }
    }
}
