//! The prelude is many files by topic and one module to the checker.
//!
//! The split is a fact about where the text lives, not about how it resolves:
//! `cagara_syntax::PRELUDE_SRC` joins every file, in a fixed order, and the
//! checker parses the result as a single module. These tests hold that up —
//! the file list and the directory agree, the order is the one the constant
//! spells, every name lives in exactly one file, and the small functional base
//! stays small.

use cagara_hir::{check, primitive::PRIMS, Workspace};
use cagara_syntax::ast::{lower_source, ExprKind, Module};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The prelude files, in the order `PRELUDE_SRC` joins them.
///
/// Spelled out independently of `cagara_syntax::PRELUDE_SRC` on purpose: this
/// is the expectation the constant is checked against, so a file added to one
/// and not the other is a failure rather than a silent omission.
const FILES: &[&str] = &[
    "core.cagara",
    "query.cagara",
    "join.cagara",
    "aggregate.cagara",
    "scalar.cagara",
    "text.cagara",
    "math.cagara",
    "cast.cagara",
    "date.cagara",
    "shorthand.cagara",
];

fn prelude_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../prelude")
}

fn read(name: &str) -> String {
    let path = prelude_dir().join(name);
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
    let core_names = names(&core);

    let expected = ["_&_", "_$_", "_>>>_", "_<<<_", "id"]
        .into_iter()
        .collect::<BTreeSet<_>>();
    assert_eq!(core_names, expected, "core should stay intentionally small");

    assert!(
        core.defs
            .iter()
            .all(|d| !matches!(d.body.kind, ExprKind::Primitive(_) | ExprKind::Sql(_))),
        "core contains no SQL implementation surface"
    );
}

/// The SQL and query vocabulary belongs to the topic files, not to core.
#[test]
fn the_sql_vocabulary_is_in_the_topic_files() {
    let mut std_names = BTreeSet::new();
    for file in &FILES[1..] {
        std_names.extend(names(&module(file)).into_iter().map(str::to_owned));
    }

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
        assert!(std_names.contains(name), "`{name}` belongs in a topic file");
    }
}

/// Every name has exactly one home.
///
/// The checker would catch a name defined twice, but it would report it as an
/// overload ambiguity at a use site rather than as "this definition is in two
/// files"; and it cannot catch a name that *should* be somewhere and is not,
/// beyond the unknown-name error at its first use. This is the layout's
/// invariant stated directly.
#[test]
fn every_prelude_name_lives_in_exactly_one_file() {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for file in FILES {
        for name in names(&module(file)) {
            if let Some(first) = seen.insert(name.to_string(), (*file).to_string()) {
                panic!("`{name}` is defined in both {first} and {file}");
            }
        }
    }
    assert!(seen.len() > 100, "the prelude listing looks empty");
}

/// The compiler primitives the prelude exposes are exactly the registered ones.
#[test]
fn the_primitive_surface_is_exactly_what_is_registered() {
    // A `primitive "…"` body may carry a **tag** (`__set:union`), so the
    // comparison is on the primitive each body names, not on its spelling:
    // `resolve` rejects an unknown base or an unknown tag, and the base is what
    // the registered table lists once.
    let mut std_primitives = BTreeSet::new();
    for file in FILES {
        for def in module(file).defs.iter() {
            let ExprKind::Primitive(name) = &def.body.kind else {
                continue;
            };
            let (prim, _tag) = cagara_hir::primitive::resolve(name)
                .unwrap_or_else(|why| panic!("prelude primitive `{name}`: {why}"));
            let base = PRIMS
                .iter()
                .find(|&&(_, p)| p == prim)
                .map(|&(name, _)| name)
                .expect("a resolved primitive is registered");
            std_primitives.insert(base.to_string());
        }
    }
    let registered = PRIMS.iter().map(|&(name, _)| name.to_string()).collect();
    assert_eq!(
        std_primitives, registered,
        "the prelude should expose exactly the compiler primitives"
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

/// `PRELUDE_SRC` is exactly the files in `FILES`, in that order.
///
/// This is what makes the list a contract rather than a comment: a file the
/// human forgot, or an order that was edited in one place and not the other,
/// fails here.
#[test]
fn the_checker_loads_the_files_in_the_order_they_are_listed() {
    let joined = cagara_hir::workspace::PRELUDE_SRC;
    let mut expected = String::new();
    for (i, file) in FILES.iter().enumerate() {
        if i > 0 {
            expected.push('\n');
        }
        expected.push_str(&read(file));
    }
    assert_eq!(
        joined, expected,
        "PRELUDE_SRC is not the listed files, in order"
    );
}

/// The directory holds the listed files and nothing else.
///
/// A prelude file that is not in `FILES` would never be compiled, so its
/// definitions would simply not exist — which shows up as an unknown name at
/// a use site, far from the cause. A stray file is a build failure instead.
#[test]
fn the_prelude_directory_holds_exactly_the_listed_files() {
    let mut found: Vec<String> = std::fs::read_dir(prelude_dir())
        .expect("read prelude directory")
        .map(|entry| {
            entry
                .expect("read dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".cagara"))
        .collect();
    found.sort();
    let mut listed: Vec<String> = FILES.iter().map(|name| (*name).to_string()).collect();
    listed.sort();
    assert_eq!(
        found, listed,
        "the prelude directory and the `FILES` list disagree"
    );
}
