//! The prelude split keeps a small functional base apart from the SQL library.

use std::collections::BTreeSet;

fn read(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../prelude")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every name a file defines, with overloads deduplicated.
fn names(src: &str) -> BTreeSet<String> {
    src.lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('\t'))
        .filter_map(|l| l.split_once(':'))
        .map(|(n, _)| n.trim().to_string())
        .filter(|n| !n.is_empty() && !n.contains(' '))
        .collect()
}

#[test]
fn core_is_only_general_function_combinators() {
    let core = read("core.cagara");
    let std = read("std.cagara");
    let core_names = names(&core);
    let std_names = names(&std);

    let expected = ["_&_", "_$_", "_>>>_", "_<<<_", "id"]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    assert_eq!(core_names, expected, "core should stay intentionally small");

    // SQL and query vocabulary belongs to the standard prelude, including its
    // primitive-backed boundary definitions and the stage shorthands.
    for name in [
        "table",
        "where",
        "whereTrue",
        "select",
        "update",
        "agg",
        "order",
        "innerJoin",
        "join",
        "crossJoin",
        "union",
        "group",
        "count",
        "sum",
        "rowNumber",
        "rows",
        "_&?_",
        "_==_",
        "_+_",
        "coalesce",
        "_??_",
        "just",
        "isNull",
        "upper",
        "trim",
        "abs",
        "round",
        "toString",
        "toInt",
        "tryDate",
        "addDays",
        "truncMonth",
        "yearOfDate",
        "monthOfYear",
        "daysBetween",
        "_++_",
        "concat",
        "eqMaybe",
        "nullIf",
        "countOfMaybe",
    ] {
        assert!(std_names.contains(name), "`{name}` belongs in std");
    }

    let both: Vec<&String> = core_names.intersection(&std_names).collect();
    assert!(both.is_empty(), "defined in both files: {both:?}");
    assert!(
        !core.contains("primitive \"") && !core.contains("sql \""),
        "core contains no SQL implementation surface"
    );
    assert!(
        std.matches("primitive \"").count() > 30,
        "the SQL prelude owns the compiler boundary"
    );
}

#[test]
fn the_checker_loads_core_then_the_standard_prelude() {
    // `PRELUDE_SRC` is `core.cagara` then `std.cagara`; std can use the
    // combinators, and parsing sees one module with every library definition.
    let joined = cagara_hir::workspace::PRELUDE_SRC;
    let core = read("core.cagara");
    let std = read("std.cagara");
    assert!(
        joined.starts_with(core.trim_end()),
        "the prelude starts with core"
    );
    assert!(
        joined.trim_end().ends_with(std.trim_end()),
        "and ends with the standard library"
    );
}
