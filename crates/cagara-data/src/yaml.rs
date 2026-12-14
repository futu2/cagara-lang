//! YAML: a sequence of mappings, one mapping per row.
//!
//! The rows are the same value model JSON uses, which is why the conversion is
//! one function: `serde_saphyr` feeds YAML's scalars, sequences and mappings
//! through serde's data model, and `serde_json::Value` (with order preserved)
//! receives them. A YAML-specific feature that has no value here — anchors
//! that merge mappings, tags a reader does not know, a document that is not a
//! sequence — is refused by the parser with its own location rather than
//! guessed at.

use crate::objects::from_value;
use crate::{Error, Table};

pub(crate) fn parse(text: &str) -> Result<Table, Error> {
    // `strict_booleans` keeps YAML 1.1's `y`/`n`/`yes`/`on` from being read as
    // booleans. A data column named `status` with the value `y` is a string,
    // and calling it `true` would change what the query means the day one row
    // happens to hold it. Quoting is still how a reader writes a boolean in a
    // position that also holds text.
    let mut options = serde_saphyr::Options::default();
    options.strict_booleans = true;
    let value: serde_json::Value = serde_saphyr::from_str_with_options(text, options)
        .map_err(|e| Error::new(format!("invalid YAML: {e}")))?;
    from_value(value, "YAML")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cell;

    fn table(text: &str) -> Table {
        parse(text).unwrap()
    }

    #[test]
    fn a_sequence_of_mappings() {
        let t = table("- cino: \"170290003760669\"\n  n: 1\n- cino: \"2\"\n  n: 2.5\n");
        assert_eq!(t.columns, ["cino", "n"]);
        assert_eq!(t.rows[0][0], Cell::Str("170290003760669".into()));
        assert_eq!(t.rows[1][1], Cell::Float("2.5".into()));
    }

    #[test]
    fn a_float_is_written_as_a_fractional_literal() {
        let t = table("- n: 1.0\n");
        assert_eq!(t.rows[0][0], Cell::Float("1.0".into()));
    }

    #[test]
    fn a_yaml_infinity_is_refused() {
        // Either saphyr refuses to put a non-finite value in the shared value
        // model, or the float contract refuses it. It must not pass silently.
        let e = parse("- n: .inf\n").unwrap_err();
        assert!(e.message().contains("inf"), "{e}");
        let e = parse("- n: -.inf\n").unwrap_err();
        assert!(e.message().contains("inf"), "{e}");
    }

    #[test]
    fn null_and_missing_are_absent() {
        let t = table("- a: null\n  b: 1\n- a: 2\n");
        assert_eq!(t.columns, ["a", "b"]);
        assert_eq!(t.rows[0][0], Cell::Null);
        assert_eq!(t.rows[1][1], Cell::Null);
    }

    #[test]
    fn a_null_value_is_not_the_empty_string() {
        let t = table("- a:\n");
        assert_eq!(t.rows[0][0], Cell::Null);
    }

    #[test]
    fn lists_become_lists() {
        let t = table("- xs: [1, 2]\n");
        assert_eq!(t.rows[0][0], Cell::List(vec![Cell::Int(1), Cell::Int(2)]));
    }

    #[test]
    fn the_root_must_be_a_sequence() {
        let e = parse("a: 1\n").unwrap_err();
        assert!(e.message().contains("array of objects"), "{e}");
    }
}
