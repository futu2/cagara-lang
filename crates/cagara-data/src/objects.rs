//! JSON and YAML share one shape: a sequence of objects, one per row.
//!
//! Both formats carry types, so a cell becomes the literal it is: numbers are
//! `int` or `float`, strings are strings, `null` is absent, an array is a list.
//! A nested object is refused: a column is a value, and this language has no
//! record value — the only record-like thing it has is a row of a query.
//!
//! Object keys are a **union**: a key missing from one object is `NULL` in that
//! row, and the columns are the keys in first-seen order. Exports that omit an
//! absent field rather than writing `null` are the common case, and requiring
//! every object to name every key would reject them.

use crate::{float_text, Cell, Error, Table};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{Number, Value};
use std::fmt;

/// One parsed object: its keys in document order and their cells.
pub(crate) type Row = Vec<(String, Cell)>;

pub(crate) fn parse_json(text: &str) -> Result<Table, Error> {
    // Deserialize through a value that keeps an object's entries as a list:
    // serde_json's `Map` silently overwrites a duplicate key, and in a data
    // file that is a lost column value, not a harmless merge. A duplicate key
    // in one object is an error naming it instead.
    let UniqueValue(value) =
        serde_json::from_str(text).map_err(|e| Error::new(format!("invalid JSON: {e}")))?;
    from_value(value, "JSON")
}

/// A `serde_json::Value` whose object deserialization rejects duplicate keys.
struct UniqueValue(Value);

impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = UniqueValue;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::Bool(value)))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::Number(Number::from(value))))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::Number(Number::from(value))))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Number::from_f64(value)
            .map(|n| UniqueValue(Value::Number(n)))
            .ok_or_else(|| E::custom(format!("number `{value}` is not finite")))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::String(value.to_string())))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::String(value)))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::Null))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(UniqueValue(Value::Null))
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut items = Vec::new();
        while let Some(UniqueValue(item)) = seq.next_element::<UniqueValue>()? {
            items.push(item);
        }
        Ok(UniqueValue(Value::Array(items)))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut object = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom(format!("duplicate key `{key}`")));
            }
            let UniqueValue(value) = map.next_value::<UniqueValue>()?;
            object.insert(key, value);
        }
        Ok(UniqueValue(Value::Object(object)))
    }
}

/// Turn a parsed document into a table.
///
/// Shared by JSON and YAML because `serde_saphyr` deserialises YAML into this
/// same `serde_json::Value` — one value model, one row rule, two syntaxes.
pub(crate) fn from_value(value: Value, format: &str) -> Result<Table, Error> {
    let Value::Array(items) = value else {
        return Err(Error::new(format!(
            "a {format} data file must be an array of objects, one object per row"
        )));
    };
    let mut rows: Vec<Row> = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let row_number = index + 1;
        let Value::Object(object) = item else {
            return Err(Error::new(format!(
                "row {row_number} of the {format} data file is {}, but every row must be an object",
                describe(&item)
            )));
        };
        let mut row: Row = Vec::with_capacity(object.len());
        for (key, value) in object {
            let cell = cell(value, row_number, &key)?;
            row.push((key, cell));
        }
        rows.push(row);
    }
    table_from_rows(rows)
}

fn cell(value: Value, row: usize, column: &str) -> Result<Cell, Error> {
    Ok(match value {
        Value::Null => Cell::Null,
        Value::Bool(b) => Cell::Bool(b),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Cell::Int(int)
            } else if let Some(uint) = number.as_u64() {
                // The language has no unsigned literal, so a value above `i64`
                // can only be approximated as a float. That approximation is the
                // current behaviour; what must not leak is the raw integer text,
                // which would lex as an integer (or not at all). Going through
                // `float_text` keeps the cell a legal, fractional literal.
                float_text(uint as f64, row, column)?
            } else if let Some(float) = number.as_f64() {
                float_text(float, row, column)?
            } else {
                return Err(Error::new(format!(
                    "row {row}, column `{column}`: the number `{number}` cannot be represented"
                )));
            }
        }
        Value::String(text) => Cell::Str(text),
        Value::Array(items) => {
            let mut cells = Vec::with_capacity(items.len());
            for (index, item) in items.into_iter().enumerate() {
                if matches!(item, Value::Object(_)) {
                    return Err(Error::new(format!(
                        "row {row}, column `{column}`, element {}: a nested object cannot be a \
                         column value; a data column holds scalars or lists of them",
                        index + 1
                    )));
                }
                cells.push(cell(item, row, column)?);
            }
            Cell::List(cells)
        }
        Value::Object(_) => {
            return Err(Error::new(format!(
                "row {row}, column `{column}`: an object cannot be a column value; a data column \
                 holds scalars or lists of them"
            )));
        }
    })
}

/// The column set of a document: the union of its keys, in first-seen order,
/// and every row widened to that set (missing keys are `NULL`).
pub(crate) fn table_from_rows(rows: Vec<Row>) -> Result<Table, Error> {
    let mut columns: Vec<String> = Vec::new();
    for row in &rows {
        for (key, _) in row {
            if !columns.iter().any(|column| column == key) {
                columns.push(key.clone());
            }
        }
    }
    let mut rows: Vec<Vec<Cell>> = rows
        .into_iter()
        .map(|row| {
            columns
                .iter()
                .map(|column| {
                    row.iter()
                        .find(|(key, _)| key == column)
                        .map(|(_, cell)| cell.clone())
                        .unwrap_or(Cell::Null)
                })
                .collect()
        })
        .collect();
    // A column has one type in the language, even when a document writer let a
    // whole number and a fractional one sit in the same column. Promote every
    // integer to a float when the column holds both; refuse the mixtures where
    // there is no wider type (a string beside a number, a list beside a scalar)
    // with the row and column the reader can fix.
    for (index, column) in columns.iter().enumerate() {
        let mut kinds: Vec<CellKind> = Vec::new();
        for row in &rows {
            let kind = row[index].kind();
            if kind != CellKind::Null && !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        match kinds.as_slice() {
            // A list column's element type is decided by every element in the
            // column, so one fractional value makes the column's lists `list
            // float` rather than leaving one row `list int`.
            [CellKind::List] => {
                // A list has one element type, recursively. Comparing only the
                // top-level `List` kind accepted `[1, "a"]` and rows whose
                // lists disagreed, leaving the type checker to reject
                // compiler-generated data with no row/column to point at.
                let mut shape = Shape::Unknown;
                for (row_index, row) in rows.iter().enumerate() {
                    let row_shape = shape_of_list(&row[index], row_index + 1, column)?;
                    shape = merge_shapes(shape, row_shape).map_err(|(left, right)| {
                        Error::new(format!(
                            "row {}, column `{column}`: this list holds {} while earlier rows \
                             hold {}; a list's elements must have one type",
                            row_index + 1,
                            right.name(),
                            left.name()
                        ))
                    })?;
                }
                let mut elements: Vec<CellKind> = Vec::new();
                for row in &rows {
                    collect_kinds(&row[index], &mut elements);
                }
                if elements.contains(&CellKind::Int) && elements.contains(&CellKind::Float) {
                    for row in &mut rows {
                        promote_ints(&mut row[index]);
                    }
                }
                continue;
            }
            // Every number in the column becomes fractional; a whole number is
            // exact as a float, and the alternative is refusing the file.
            [CellKind::Int, CellKind::Float] | [CellKind::Float, CellKind::Int] => {
                for row in &mut rows {
                    promote_ints(&mut row[index]);
                }
                continue;
            }
            // One kind, or none at all, is one type already.
            [] | [_] => continue,
            _ => {}
        }
        let row = rows
            .iter()
            .position(|row| {
                let kind = row[index].kind();
                kind != CellKind::Null && kind != kinds[0]
            })
            .map(|row| row + 1)
            .unwrap_or(1);
        let kinds: Vec<&str> = kinds.iter().map(|kind| kind.name()).collect();
        return Err(Error::new(format!(
            "row {row}, column `{column}`: this column holds {}; a column has one type, so make \
             every value the same kind (quote them all to make the column text)",
            kinds.join(", ")
        )));
    }
    Ok(Table { columns, rows })
}

/// The shape of a list's elements, recursively. `Int` and `Float` merge to
/// `Float` the way scalar columns do; any other mixture is an error.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    Unknown,
    Bool,
    Int,
    Float,
    Str,
    List(Box<Shape>),
}

impl Shape {
    fn name(&self) -> String {
        match self {
            Shape::Unknown => "only nulls".to_string(),
            Shape::Bool => "a boolean".to_string(),
            Shape::Int => "a whole number".to_string(),
            Shape::Float => "a fractional number".to_string(),
            Shape::Str => "text".to_string(),
            Shape::List(inner) => format!("a list of {}", inner.name()),
        }
    }
}

/// The shape of one list cell, checking its elements match each other.
fn shape_of_list(cell: &Cell, row: usize, column: &str) -> Result<Shape, Error> {
    let Cell::List(items) = cell else {
        return Ok(Shape::Unknown);
    };
    let mut shape = Shape::Unknown;
    for item in items {
        let item_shape = match item {
            Cell::List(_) => shape_of_list(item, row, column)?,
            Cell::Null => Shape::Unknown,
            Cell::Bool(_) => Shape::Bool,
            Cell::Int(_) => Shape::Int,
            Cell::Float(_) => Shape::Float,
            Cell::Str(_) => Shape::Str,
        };
        shape = merge_shapes(shape, item_shape).map_err(|(left, right)| {
            Error::new(format!(
                "row {row}, column `{column}`: this list holds {} and {}; a list's elements \
                 must have one type",
                left.name(),
                right.name()
            ))
        })?;
    }
    Ok(Shape::List(Box::new(shape)))
}

/// Unify two element shapes. `Unknown` (only nulls so far) takes the other
/// shape; numeric kinds widen to float; lists unify element-wise.
fn merge_shapes(left: Shape, right: Shape) -> Result<Shape, (Shape, Shape)> {
    match (left, right) {
        (Shape::Unknown, other) | (other, Shape::Unknown) => Ok(other),
        (Shape::Int, Shape::Float) | (Shape::Float, Shape::Int) => Ok(Shape::Float),
        (Shape::List(a), Shape::List(b)) => match merge_shapes(*a, *b) {
            Ok(inner) => Ok(Shape::List(Box::new(inner))),
            Err((a, b)) => Err((Shape::List(Box::new(a)), Shape::List(Box::new(b)))),
        },
        (a, b) if a == b => Ok(a),
        (a, b) => Err((a, b)),
    }
}

/// The type of a column as the file wrote it, ignoring the absent value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellKind {
    Null,
    Bool,
    Int,
    Float,
    Str,
    List,
}

impl CellKind {
    fn name(self) -> &'static str {
        match self {
            CellKind::Null => "null",
            CellKind::Bool => "a boolean",
            CellKind::Int => "a whole number",
            CellKind::Float => "a fractional number",
            CellKind::Str => "text",
            CellKind::List => "a list",
        }
    }
}

impl Cell {
    fn kind(&self) -> CellKind {
        match self {
            Cell::Null => CellKind::Null,
            Cell::Bool(_) => CellKind::Bool,
            Cell::Int(_) => CellKind::Int,
            Cell::Float(_) => CellKind::Float,
            Cell::Str(_) => CellKind::Str,
            Cell::List(_) => CellKind::List,
        }
    }
}

/// Every whole number in this cell becomes a fractional literal, recursively.
fn promote_ints(cell: &mut Cell) {
    match cell {
        Cell::Int(value) => *cell = Cell::Float(format!("{value}.0")),
        Cell::List(items) => {
            for item in items {
                promote_ints(item);
            }
        }
        _ => {}
    }
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Every non-absent kind a list cell holds, recursively.
fn collect_kinds(cell: &Cell, out: &mut Vec<CellKind>) {
    match cell {
        Cell::List(items) => {
            for item in items {
                let kind = item.kind();
                if kind != CellKind::Null && !out.contains(&kind) {
                    out.push(kind);
                }
                collect_kinds(item, out);
            }
        }
        other => {
            let kind = other.kind();
            if kind != CellKind::Null && !out.contains(&kind) {
                out.push(kind);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        parse_json(text).unwrap()
    }

    #[test]
    fn list_elements_must_have_one_type() {
        for bad in [
            r#"[{"xs": [1, "a"]}]"#,
            r#"[{"xs": [1]}, {"xs": ["a"]}]"#,
            r#"[{"xs": [[1], ["a"]]}]"#,
        ] {
            let e = parse_json(bad).expect_err("heterogeneous lists must be refused");
            let message = e.to_string();
            assert!(
                message.contains("row") && message.contains("`xs`"),
                "the error names the row and column: {message}"
            );
        }
        // Int and float still widen, at every depth.
        let t = table(r#"[{"xs": [1, 2.5], "ys": [[1], [2.5]]}]"#);
        assert_eq!(
            t.rows[0][0],
            Cell::List(vec![Cell::Float("1.0".into()), Cell::Float("2.5".into())])
        );
        assert!(
            matches!(&t.rows[0][1], Cell::List(items) if matches!(&items[0], Cell::List(inner) if inner == &[Cell::Float("1.0".into())]))
        );
    }

    #[test]
    fn typed_cells() {
        let t = table(r#"[{"i": 1, "f": 1.5, "s": "x", "b": true, "n": null}]"#);
        assert_eq!(t.columns, ["i", "f", "s", "b", "n"]);
        assert_eq!(t.rows[0][0], Cell::Int(1));
        assert_eq!(t.rows[0][1], Cell::Float("1.5".into()));
        assert_eq!(t.rows[0][2], Cell::Str("x".into()));
        assert_eq!(t.rows[0][3], Cell::Bool(true));
        assert_eq!(t.rows[0][4], Cell::Null);
    }

    #[test]
    fn a_float_is_written_as_a_fractional_literal() {
        for (text, expected) in [
            ("1.0", "1.0"),
            ("-0.0", "-0.0"),
            ("1e300", "1.0e300"),
            ("1e-300", "1.0e-300"),
            ("0.1", "0.1"),
        ] {
            let t = table(&format!(r#"[{{"x": {text}}}]"#));
            assert_eq!(t.rows[0][0], Cell::Float(expected.into()), "{text}");
        }
    }

    #[test]
    fn a_u64_above_i64_is_a_legal_float_literal() {
        let t = table(r#"[{"x": 18446744073709551615}]"#);
        let Cell::Float(text) = &t.rows[0][0] else {
            panic!("expected a float, got {:?}", t.rows[0][0]);
        };
        assert!(text.contains('.') && text.len() < 30, "{text}");
        let parsed: f64 = text.parse().unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(parsed, 18446744073709551615u64 as f64);
    }

    #[test]
    fn keys_are_a_union_in_first_seen_order() {
        let t = table(r#"[{"b": 1}, {"a": 2, "b": 3}]"#);
        assert_eq!(t.columns, ["b", "a"]);
        assert_eq!(t.rows[1], [Cell::Int(3), Cell::Int(2)]);
        assert_eq!(t.rows[0][1], Cell::Null);
    }

    #[test]
    fn arrays_become_lists() {
        let t = table(r#"[{"xs": [1, 2], "ys": []}]"#);
        assert_eq!(t.rows[0][0], Cell::List(vec![Cell::Int(1), Cell::Int(2)]));
        assert_eq!(t.rows[0][1], Cell::List(vec![]));
    }

    #[test]
    fn a_nested_object_is_refused() {
        let e = parse_json(r#"[{"x": {"y": 1}}]"#).unwrap_err();
        assert!(e.message().contains("column `x`"), "{e}");
    }

    #[test]
    fn a_row_must_be_an_object() {
        let e = parse_json("[1]").unwrap_err();
        assert!(e.message().contains("row 1"), "{e}");
    }

    #[test]
    fn the_root_must_be_an_array() {
        let e = parse_json(r#"{"a": 1}"#).unwrap_err();
        assert!(e.message().contains("array of objects"), "{e}");
    }

    #[test]
    fn an_empty_array_has_no_columns() {
        let t = table("[]");
        assert!(t.columns.is_empty() && t.rows.is_empty());
    }
    #[test]
    fn a_duplicate_object_key_is_an_error() {
        let e = parse_json(r#"[{"a": 1, "a": 2}]"#).unwrap_err();
        assert!(e.message().contains("duplicate key `a`"), "{e}");
        // Different rows may of course both carry the same key: the union of
        // their columns is the normal case.
        let t = table(r#"[{"a": 1}, {"a": 2}]"#);
        assert_eq!(t.columns, ["a"]);
        assert_eq!(t.rows.len(), 2);
    }
}
