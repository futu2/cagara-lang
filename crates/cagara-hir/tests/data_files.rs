//! Data readers: `values (csv "ids.csv")` and its siblings.
//!
//! A reader turns a file into the rows of a `values` table at compile time, so
//! what these tests observe is what a fallible file read and a parse can do to
//! a query: the inferred columns, the literals in the relation, the diagnostic
//! a missing file produces, and what a save to the data file changes.

use cagara_hir::{check, root_queries, Workspace};
use std::io::Write;
use std::path::{Path, PathBuf};

fn fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cagara-data-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    std::fs::File::create(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

/// Every query's relation, rendered without locations, or the diagnostic.
fn queries(ws: &Workspace) -> Vec<(String, Result<String, String>)> {
    root_queries(ws)
        .into_iter()
        .map(|(name, result)| {
            (
                name,
                result
                    .map(|rel| format!("{rel:?}"))
                    .map_err(|diag| diag.message),
            )
        })
        .collect()
}

fn query(ws: &Workspace, name: &str) -> String {
    let found = queries(ws);
    let (_, result) = found
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no query `{name}` in {found:?}"));
    result
        .as_ref()
        .unwrap_or_else(|message| panic!("`{name}` did not compile: {message}"))
        .clone()
}

fn type_of(ws: &Workspace, def: usize) -> String {
    let checked = check(ws);
    assert!(
        checked.errors().is_empty(),
        "unexpected diagnostics: {:?}",
        checked
            .errors()
            .iter()
            .map(|e| &e.diag.message)
            .collect::<Vec<_>>()
    );
    checked.type_of(ws.root, def).unwrap().to_string()
}

#[test]
fn a_csv_column_of_account_numbers_stays_text() {
    let dir = fixture("csv");
    write(
        &dir.join("data/ids.csv"),
        "cino\n170290003760669\n170290003710224\n",
    );
    write(
        &dir.join("main.cagara"),
        "ids = values (csv \"data/ids.csv\")\nmain = ids & select { .cino }\n",
    );
    let ws = Workspace::open(&dir.join("main.cagara"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert_eq!(type_of(&ws, 0), "query { cino = string }");
    let relation = query(&ws, "main");
    assert!(relation.contains("170290003760669"), "{relation}");
    assert!(
        relation.contains("Str(\"170290003760669\")"),
        "the digits are a string literal, not a number: {relation}"
    );
}

#[test]
fn every_format_is_a_reader() {
    let dir = fixture("formats");
    write(
        &dir.join("data/rows.json"),
        r#"[{"id": 1, "name": "ada"}, {"id": 2, "name": "bob"}]"#,
    );
    write(
        &dir.join("data/rows.toml"),
        "[[row]]\nid = 1\nname = \"ada\"\n[[row]]\nid = 2\nname = \"bob\"\n",
    );
    write(
        &dir.join("data/rows.yaml"),
        "- id: 1\n  name: ada\n- id: 2\n  name: bob\n",
    );
    write(
        &dir.join("main.cagara"),
        concat!(
            "j = values (json \"data/rows.json\")\n",
            "t = values (toml \"data/rows.toml\")\n",
            "y = values (yaml \"data/rows.yaml\")\n",
            "main = y\n",
        ),
    );
    let ws = Workspace::open(&dir.join("main.cagara"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    for def in 0..3 {
        assert_eq!(type_of(&ws, def), "query { id = int, name = string }");
    }
}

#[test]
fn a_nullable_column_is_maybe_and_its_values_are_just() {
    let dir = fixture("maybe");
    write(
        &dir.join("data/rows.json"),
        r#"[{"id": 1, "note": "x"}, {"id": 2, "note": null}]"#,
    );
    write(
        &dir.join("main.cagara"),
        "rows = values (json \"data/rows.json\")\nmain = rows\n",
    );
    let ws = Workspace::open(&dir.join("main.cagara"));
    assert_eq!(type_of(&ws, 0), "query { id = int, note = maybe string }");
}

#[test]
fn a_reader_path_is_relative_to_the_file_that_writes_it() {
    let dir = fixture("imported");
    std::fs::create_dir_all(dir.join("lib/data")).unwrap();
    write(&dir.join("lib/data/ids.csv"), "cino\n7\n");
    write(
        &dir.join("lib/table.cagara"),
        "ids = values (csv \"data/ids.csv\")\n",
    );
    write(
        &dir.join("main.cagara"),
        "import \"lib/table.cagara\" as t\nmain = t.ids\n",
    );
    let ws = Workspace::open(&dir.join("main.cagara"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert!(query(&ws, "main").contains("Str(\"7\")"));
}

#[test]
fn a_missing_data_file_is_a_diagnostic_at_the_reader() {
    let dir = fixture("missing");
    write(
        &dir.join("main.cagara"),
        "ids = values (csv \"data/ids.csv\")\nmain = ids\n",
    );
    let ws = Workspace::open(&dir.join("main.cagara"));
    let message = ws
        .diags
        .iter()
        .find(|diag| diag.message.contains("ids.csv"))
        .map(|diag| diag.message.clone())
        .unwrap_or_else(|| panic!("no data diagnostic in {:?}", ws.diags));
    assert!(message.contains("cannot read"), "{message}");
    assert!(
        message.contains(&dir.join("data/ids.csv").display().to_string()),
        "the message names the resolved path: {message}"
    );
}

#[test]
fn a_save_to_the_data_file_changes_the_query() {
    let dir = fixture("reload");
    let data = dir.join("data/ids.csv");
    write(&data, "cino\n170290003760669\n");
    write(
        &dir.join("main.cagara"),
        "ids = values (csv \"data/ids.csv\")\nmain = ids\n",
    );
    let mut ws = Workspace::open(&dir.join("main.cagara"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert!(query(&ws, "main").contains("170290003760669"));

    write(&data, "cino\n170290003760670\n");
    assert!(ws.reload_from_disk(), "a data save leaves the graph usable");
    let relation = query(&ws, "main");
    assert!(relation.contains("170290003760670"), "{relation}");
    assert!(!relation.contains("170290003760669"), "{relation}");
}

#[test]
fn a_data_file_created_later_satisfies_a_reader() {
    let dir = fixture("created");
    let data = dir.join("data/ids.csv");
    write(
        &dir.join("main.cagara"),
        "ids = values (csv \"data/ids.csv\")\nmain = ids\n",
    );
    let mut ws = Workspace::open(&dir.join("main.cagara"));
    assert!(!ws.diags.is_empty());

    write(&data, "cino\n42\n");
    assert!(ws.reload_from_disk());
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert!(query(&ws, "main").contains("Str(\"42\")"));
}

#[test]
fn an_open_data_buffer_wins_over_the_file() {
    let dir = fixture("overlay");
    let data = dir.join("data/ids.csv");
    write(&data, "cino\n1\n");
    let main = dir.join("main.cagara");
    write(&main, "ids = values (csv \"data/ids.csv\")\nmain = ids\n");
    let mut buffers = std::collections::HashMap::new();
    buffers.insert(data.clone(), "cino\n2\n".to_string());
    let text = std::fs::read_to_string(&main).unwrap();
    let ws = Workspace::open_with_buffers(&main, text, &buffers);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let relation = query(&ws, "main");
    assert!(relation.contains("Str(\"2\")"), "{relation}");
    assert!(!relation.contains("Str(\"1\")"), "{relation}");
}

#[test]
fn a_local_definition_shadows_a_reader_name() {
    let dir = fixture("shadow");
    write(&dir.join("data/ids.csv"), "cino\n1\n");
    write(
        &dir.join("main.cagara"),
        "csv = x => x\nmain = csv \"not-a-file.csv\"\n",
    );
    let ws = Workspace::open(&dir.join("main.cagara"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
}
