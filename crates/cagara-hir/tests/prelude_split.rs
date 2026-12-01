//! The prelude split keeps a small functional base apart from the SQL library.

use cagara_hir::{check, primitive::PRIMS, Workspace};
use cagara_syntax::ast::{lower_source, ExprKind, Module};
use std::collections::BTreeSet;

fn read(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../prelude")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn module(file: &str) -> Module {
    let (module, errors) = lower_source(&read(file));
    assert!(errors.is_empty(), "{file}: {errors:?}");
    module
}

/// Every name a file defines, with overloads deduplicated.
fn names(module: &Module) -> BTreeSet<&str> {
    module.defs.iter().map(|def| def.name.as_str()).collect()
}

#[test]
fn core_is_only_general_function_combinators() {
    let core = module("core.cagara");
    let std = module("std.cagara");
    let core_names = names(&core);
    let std_names = names(&std);

    let expected = ["_&_", "_$_", "_>>>_", "_<<<_", "id"]
        .into_iter()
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

    let both: Vec<_> = core_names.intersection(&std_names).collect();
    assert!(both.is_empty(), "defined in both files: {both:?}");
    assert!(
        core.defs
            .iter()
            .all(|d| !matches!(d.body.kind, ExprKind::Primitive(_) | ExprKind::Sql(_))),
        "core contains no SQL implementation surface"
    );
    let std_primitives = std
        .defs
        .iter()
        .filter_map(|def| match &def.body.kind {
            ExprKind::Primitive(name) => Some(name.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let registered = PRIMS.iter().map(|&(name, _)| name).collect();
    assert_eq!(
        std_primitives, registered,
        "std should expose exactly the compiler primitives"
    );
}

#[test]
fn unknown_primitives_are_rejected_even_in_unused_definitions() {
    for name in ["__merge", "__wher"] {
        let src = format!("-- no prelude\nunused : int -> int = primitive \"{name}\"\n");
        let ws = Workspace::from_source(&src);
        let result = check(&ws);
        let errors = result.errors();
        assert_eq!(errors.len(), 1, "{errors:?}");
        let diag = &errors[0].diag;
        assert!(
            diag.message
                .contains(&format!("unknown primitive `{name}`")),
            "{}",
            diag.message
        );
        assert_eq!(diag.line, 2);
        let line = src.lines().nth(diag.line - 1).unwrap();
        assert_eq!(&line[diag.col - 1..], format!("primitive \"{name}\""));
    }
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
