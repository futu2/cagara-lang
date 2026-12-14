//! TOML: one array of tables, each table a row.
//!
//! TOML's root is always a table, so a tabular file needs one key that holds
//! the rows. Both spellings of that key are the same value:
//!
//! ```toml
//! [[row]]
//! cino = "170290003760669"
//! ```
//!
//! and the inline `rows = [{ cino = "…" }]`. The reader does not care what the
//! key is called, and refuses a file with more than one such array: a data file
//! with two tables is not one table, and picking one silently would drop the
//! other's rows.

use crate::objects::{table_from_rows, Row};
use crate::{float_text, Cell, Error, Table};
use toml::Value;

pub(crate) fn parse(text: &str) -> Result<Table, Error> {
    let value: Value =
        toml::from_str(text).map_err(|e| Error::new(format!("invalid TOML: {e}")))?;
    let Value::Table(root) = value else {
        return Err(Error::new(
            "a TOML data file must be an array of tables, e.g. `[[row]]`",
        ));
    };
    let arrays: Vec<(&String, &Vec<Value>)> = root
        .iter()
        .filter_map(|(key, value)| match value {
            Value::Array(items) if items.iter().all(Value::is_table) => Some((key, items)),
            _ => None,
        })
        .collect();
    let (key, items) = match arrays.as_slice() {
        [] => {
            return Err(Error::new(
                "a TOML data file must be an array of tables, e.g. `[[row]]` followed by one \
                 table per row",
            ))
        }
        [one] => *one,
        many => {
            let names: Vec<String> = many.iter().map(|(key, _)| format!("`{key}`")).collect();
            return Err(Error::new(format!(
                "the TOML data file has more than one array of tables ({}); a data file is one \
                 table, so keep exactly one",
                names.join(", ")
            )));
        }
    };
    if root.len() != 1 {
        let extra: Vec<String> = root
            .keys()
            .filter(|name| *name != key)
            .map(|name| format!("`{name}`"))
            .collect();
        return Err(Error::new(format!(
            "the TOML data file has {}, but a data file is one array of tables (here `{key}`) \
             and nothing beside it",
            extra.join(", ")
        )));
    }
    let mut rows: Vec<Row> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let row_number = index + 1;
        let Value::Table(table) = item else {
            unreachable!("the array was checked to hold tables")
        };
        let mut row: Row = Vec::with_capacity(table.len());
        for (name, value) in table {
            let cell = cell(value, row_number, name)?;
            row.push((name.clone(), cell));
        }
        rows.push(row);
    }
    table_from_rows(rows)
}

fn cell(value: &Value, row: usize, column: &str) -> Result<Cell, Error> {
    Ok(match value {
        Value::String(text) => Cell::Str(text.clone()),
        Value::Integer(int) => Cell::Int(*int),
        Value::Float(float) => float_text(*float, row, column)?,
        Value::Boolean(boolean) => Cell::Bool(*boolean),
        // A TOML datetime is text as far as SQL is concerned; `toDate` and
        // `toTimestamp` decide which type the query wants it to be.
        Value::Datetime(datetime) => Cell::Str(datetime.to_string()),
        Value::Array(items) => {
            let mut cells = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                if item.is_table() {
                    return Err(Error::new(format!(
                        "row {row}, column `{column}`, element {}: a nested table cannot be a \
                         column value; a data column holds scalars or arrays of them",
                        index + 1
                    )));
                }
                cells.push(cell(item, row, column)?);
            }
            Cell::List(cells)
        }
        Value::Table(_) => {
            return Err(Error::new(format!(
                "row {row}, column `{column}`: a nested table cannot be a column value; a data \
                 column holds scalars or arrays of them"
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        parse(text).unwrap()
    }

    #[test]
    fn an_array_of_tables() {
        let t =
            table("[[row]]\ncino = \"170290003760669\"\nn = 1\n[[row]]\ncino = \"2\"\nn = 2.5\n");
        assert_eq!(t.columns, ["cino", "n"]);
        assert_eq!(
            t.rows[0],
            [
                Cell::Str("170290003760669".into()),
                Cell::Float("1.0".into())
            ]
        );
        assert_eq!(
            t.rows[1],
            [Cell::Str("2".into()), Cell::Float("2.5".into())]
        );
    }

    #[test]
    fn a_float_is_written_as_a_fractional_literal() {
        let t = table("[[row]]\nx = 1.0\n");
        assert_eq!(t.rows[0][0], Cell::Float("1.0".into()));
    }

    #[test]
    fn non_finite_floats_are_refused_by_row_and_column() {
        for text in ["inf", "-inf", "nan", "+inf"] {
            let e = parse(&format!("[[row]]\nx = {text}\n")).unwrap_err();
            assert!(e.message().contains("row 1"), "{text}: {e}");
            assert!(e.message().contains("column `x`"), "{text}: {e}");
            assert!(e.message().contains("not a finite float"), "{text}: {e}");
        }
    }

    #[test]
    fn the_key_may_be_anything() {
        let t = table("[[r]]\na = 1\n");
        assert_eq!(t.columns, ["a"]);
    }

    #[test]
    fn an_inline_array_of_tables() {
        let t = table("rows = [{ a = 1 }, { a = 2 }]\n");
        assert_eq!(t.rows.len(), 2);
    }

    #[test]
    fn two_arrays_are_refused() {
        let e = parse("[[a]]\nx = 1\n[[b]]\ny = 2\n").unwrap_err();
        assert!(e.message().contains("more than one"), "{e}");
    }

    #[test]
    fn a_scalar_beside_the_rows_is_refused() {
        let e = parse("version = 1\n[[row]]\na = 1\n").unwrap_err();
        assert!(e.message().contains("version"), "{e}");
    }

    #[test]
    fn a_nested_table_is_refused() {
        let e = parse("[[row]]\nx = { y = 1 }\n").unwrap_err();
        assert!(e.message().contains("column `x`"), "{e}");
    }

    #[test]
    fn a_datetime_is_a_string() {
        let t = table("[[row]]\nd = 2025-01-01T00:00:00Z\n");
        assert_eq!(t.rows[0][0], Cell::Str("2025-01-01T00:00:00Z".into()));
    }

    #[test]
    fn arrays_become_lists() {
        let t = table("[[row]]\nxs = [1, 2]\n");
        assert_eq!(t.rows[0][0], Cell::List(vec![Cell::Int(1), Cell::Int(2)]));
    }
}
