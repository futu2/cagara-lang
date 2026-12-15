use super::{Diag, DiagKind, Severity, Workspace};
use crate::db::SourceFile;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The loaded paths, for a failure message that says which modules exist.
fn paths(ws: &Workspace) -> Vec<String> {
    ws.modules
        .iter()
        .map(|m| m.path.display().to_string())
        .collect()
}

/// A save reloads files in place instead of rebuilding the graph.
#[test]
fn reloading_from_disk_keeps_the_database_and_its_caches() {
    let dir = PathBuf::from("/tmp/cagara-reload");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.cagara");
    let lib = dir.join("lib.cagara");
    std::fs::write(&lib, "value = 1\n").unwrap();
    let root = "import \"lib.cagara\" as lib\nqa = lib.value\n";
    std::fs::write(&a, root).unwrap();

    // Only the root is open in the editor; `lib` comes from disk.
    let buffers = HashMap::from([(a.clone(), root.to_string())]);
    let mut ws = Workspace::open_with_buffers(&a, root.to_string(), &buffers);
    let lib_module = ws.module_for_path(&lib).unwrap();
    let _ = crate::compile_diagnostics(&ws);
    assert!(ws.compilation_diagnostics().is_some());

    // Another root whose compilation must survive the reload.
    std::fs::write(&a, root).unwrap();

    std::fs::write(&lib, "value = 2\n").unwrap();
    assert!(
        ws.reload_from_disk(),
        "a plain text change reloads in place"
    );
    assert_eq!(ws.modules[lib_module].text, "value = 2\n");
    assert!(crate::check(&ws).errors().is_empty(), "{:?}", ws.diags);

    // An import changed, so the graph no longer describes the files and
    // the caller has to rebuild it.
    std::fs::write(&lib, "import \"other.cagara\"\nvalue = 3\n").unwrap();
    assert!(!ws.reload_from_disk(), "an import change needs a rebuild");
}

/// Editing one open document must not throw away another's compilation.
///
/// The language server publishes every open document's diagnostics after
/// each edit, switching the root each time; a single-slot cache made that
/// N full compilations per keystroke.
#[test]
fn an_edit_keeps_the_compilations_of_unrelated_roots() {
    let a = PathBuf::from("/tmp/cagara-cache/a.cagara");
    let b = PathBuf::from("/tmp/cagara-cache/b.cagara");
    let lib = PathBuf::from("/tmp/cagara-cache/lib.cagara");
    let buffers = HashMap::from([
        (
            a.clone(),
            "import \"lib.cagara\" as lib\nqa = lib.value\n".to_string(),
        ),
        (
            b.clone(),
            "import \"lib.cagara\" as lib\nqb = lib.value\n".to_string(),
        ),
        (lib.clone(), "value = 1\n".to_string()),
    ]);
    let mut ws = Workspace::open_with_buffers(&a, buffers[&a].clone(), &buffers);

    // Compile both roots, then edit A.
    assert!(ws.set_root_path(&a));
    let _ = crate::compile_diagnostics(&ws);
    assert!(ws.compilation_diagnostics().is_some(), "A compiled");
    assert!(ws.set_root_path(&b));
    let _ = crate::compile_diagnostics(&ws);
    assert!(ws.compilation_diagnostics().is_some(), "B compiled");

    let ma = ws.module_for_path(&a).unwrap();
    assert!(ws.set_source(ma, buffers[&a].replace("qa = ", "qa2 = ")));
    assert!(ws.set_root_path(&b));
    assert!(
        ws.compilation_diagnostics().is_some(),
        "editing A dropped B's compilation"
    );
    assert!(ws.set_root_path(&a));
    let _ = crate::compile_diagnostics(&ws);

    // Editing the shared import invalidates both, since both can see it.
    let mlib = ws.module_for_path(&lib).unwrap();
    assert!(ws.set_source(mlib, "value = 2\n".to_string()));
    assert!(ws.compilation_diagnostics().is_none(), "A sees lib");
    assert!(ws.set_root_path(&b));
    assert!(ws.compilation_diagnostics().is_none(), "B sees lib");
}

#[test]
fn open_buffers_override_imports_and_share_a_graph() {
    let root = PathBuf::from("/tmp/cagara-shared/root.cagara");
    let imported = PathBuf::from("/tmp/cagara-shared/lib.cagara");
    let mut buffers: HashMap<PathBuf, String> = HashMap::new();
    buffers.insert(
        root.clone(),
        "import \"lib.cagara\" as lib\nq = lib.value\n".into(),
    );
    buffers.insert(imported.clone(), "value = 42\n".into());
    let ws = Workspace::open_with_buffers(&root, buffers[&root].clone(), &buffers);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert!(ws
        .module_for_path(Path::new("/tmp/cagara-shared/lib.cagara"))
        .is_some());
    assert_eq!(ws.modules[ws.root].module.defs[0].name, "q");
}

/// One file is one module, however many buffers name it.
///
/// When several documents are open and neither of the other two is the
/// root, the root imports one of them and the loader also visits both as
/// buffers. The buffer list used to be filtered *before* the loop, so a
/// document already pulled in as an import was loaded a second time: two
/// modules for one path, with `by_path` pointing at the copy the importers
/// did not use. An edit then went to the copy nobody read, and the analysis
/// silently kept the old text.
#[test]
fn a_buffer_reached_as_an_import_is_not_loaded_twice() {
    let root = PathBuf::from("/tmp/cagara-dup/root.cagara");
    let middle = PathBuf::from("/tmp/cagara-dup/b.cagara");
    let leaf = PathBuf::from("/tmp/cagara-dup/c.cagara");
    let buffers = HashMap::from([
        (
            root.clone(),
            "import \"b.cagara\" as b\nq = b.value\n".to_string(),
        ),
        (
            middle.clone(),
            "import \"c.cagara\" as c\nvalue = c.value\n".to_string(),
        ),
        (leaf.clone(), "value = 1\n".to_string()),
    ]);
    let mut ws = Workspace::open_with_buffers(&root, buffers[&root].clone(), &buffers);

    // One module per path — the prelude is module 0, then the three files,
    // each exactly once.
    assert_eq!(ws.modules.len(), 4, "{:?}", paths(&ws));
    for p in [&root, &middle, &leaf] {
        let seen = paths(&ws)
            .iter()
            .filter(|s| s.ends_with(p.file_name().unwrap().to_str().unwrap()))
            .count();
        assert_eq!(seen, 1, "one module for {p:?}: {:?}", paths(&ws));
    }
    let leaf_module = ws.module_for_path(&leaf).expect("the leaf is loaded");

    // And an edit reaches the copy its importer reads.
    assert!(ws.set_source(leaf_module, "value = 2\n".into()));
    assert!(crate::check::check(&ws).errors().is_empty());
    assert_eq!(ws.modules[leaf_module].text, "value = 2\n");
}

#[test]
fn edits_share_unchanged_scopes_and_preserve_previous_exports() {
    use std::sync::Arc;

    let root = PathBuf::from("/tmp/cagara-scopes/root.cagara");
    let lib = root.with_file_name("lib.cagara");
    let source = "import \"lib.cagara\"\nq = value\n";
    let buffers = HashMap::from([(lib.clone(), "value = 42\n".into())]);
    let mut ws = Workspace::open_with_buffers(&root, source.into(), &buffers);
    let imported = ws.module_for_path(&lib).unwrap();
    let exports = Arc::clone(&ws.modules[imported].own);
    let scope = Arc::clone(&ws.modules[imported].scope);

    assert!(ws.set_source(ws.root, source.replace("q = value", "q = value + 1")));
    assert!(Arc::ptr_eq(&exports, &ws.modules[imported].own));
    assert!(Arc::ptr_eq(&scope, &ws.modules[imported].scope));
    assert!(crate::check::check(&ws).errors().is_empty());

    assert!(ws.set_source(imported, "other = 42\n".into()));
    assert!(exports.contains_key("value"));
    assert!(!exports.contains_key("other"));
    assert!(!ws.modules[ws.root].scope.contains_key("value"));
    assert!(ws.modules[ws.root].scope.contains_key("other"));
    assert!(!crate::check::check(&ws).errors().is_empty());
}

/// The db text and the workspace text must always be the same text:
/// spans come from the parsed db text while diagnostics are rendered
/// against the workspace's, so a difference means the two phases are
/// analyzing different programs (and can panic on a char boundary).
fn assert_texts_agree(ws: &Workspace) {
    for (m, md) in ws.modules.iter().enumerate() {
        let file: SourceFile = *ws.inputs[m].file(&ws.db);
        assert_eq!(
            file.text(&ws.db),
            md.text.as_str(),
            "module {m} ({}) desynced",
            md.path.display()
        );
        assert_eq!(
            crate::lower::parse_module(&ws.db, file).module.defs.len(),
            md.module.defs.len(),
            "module {m} parsed differently in the two phases"
        );
    }
}

#[test]
fn a_rejected_edit_leaves_both_texts_alone() {
    let mut ws = Workspace::from_source("q = 1\n");
    let root = ws.root;
    assert_texts_agree(&ws);
    // Changing the imports is refused, and the db must not keep the new
    // text: the workspace was not updated for it, so keeping it would
    // leave the two phases analyzing different programs.
    let longer = "import \"missing.cagara\"\nq = 1\nr = 2\n";
    assert!(!ws.set_source(root, longer.to_string()));
    assert_texts_agree(&ws);
    assert_eq!(ws.modules[root].text, "q = 1\n");
    // The workspace still works after the refused edit.
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert!(ws.set_source(root, "w = 9\n".to_string()));
    assert_texts_agree(&ws);
}

#[test]
fn an_accepted_edit_keeps_both_texts_in_step() {
    let mut ws = Workspace::from_source("q = 1\n");
    let root = ws.root;
    // Growing, shrinking, and a multi-byte edit all stay in step.
    for text in [
        "q = 1\nr = 2\ns = 3\n",
        "q =\n",
        "q = \"héllo wörld\"\n",
        "x = 1\n",
    ] {
        assert!(ws.set_source(root, text.to_string()), "{text:?}");
        assert_texts_agree(&ws);
    }
    // Diagnostics render against the same text the span came from, so an
    // offset that is not a char boundary of it cannot panic.
    let _ = ws.diag(root, 7, "boom", DiagKind::Other);
}

#[test]
fn a_diagnostic_offset_inside_a_character_is_snapped() {
    // A span from a parse of another text can land inside a multi-byte
    // character; rendering must not panic.
    let ws = Workspace::from_source("q = \"héllo\"\n");
    let diag = ws.diag(ws.root, 7, "boom", DiagKind::Other);
    assert_eq!(diag.line, 1, "{diag:?}");
    let diag = ws.diag(
        ws.root,
        "q = \"héllo\"\n".len() - 1,
        "boom",
        DiagKind::Other,
    );
    assert_eq!(diag.line, 1, "{diag:?}");
}

/// A bare `\r` ends a line in a diagnostic too.
///
/// The lexer and the parser's layout have always treated `\r` as a line
/// break; the diagnostic line table counted only `\n`, so every position in
/// a CR-only file reported line 1. One rule (cagara-syntax's line index)
/// now serves both.
#[test]
fn a_diagnostic_line_counts_a_bare_carriage_return() {
    let text = "a = 1\rb = 2\r";
    let ws = Workspace::from_source(text);
    let offset = text.find("b").expect("b");
    let d = ws.diag(ws.root, offset, "x", DiagKind::Other);
    assert_eq!(d.line, 2, "{d:?}");
    assert_eq!(d.col, 1, "{d:?}");
}

/// The cached line index must give the same line and column as counting
/// newlines in the text directly, at every offset of a multi-line file
/// with multi-byte characters and no trailing newline.
#[test]
fn diagnostic_lines_match_a_direct_count_at_every_offset() {
    let text = "a = 1\nb = \"héllo\"\nc = 3";
    let ws = Workspace::from_source(text);
    for offset in 0..=text.len() {
        if !text.is_char_boundary(offset) {
            continue;
        }
        let d = ws.diag(ws.root, offset, "x", DiagKind::Other);
        let before = &text[..offset];
        let expected_line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        assert_eq!(d.line, expected_line, "line at offset {offset}");
        assert_eq!(d.col, offset - line_start + 1, "col at offset {offset}");
    }
}

/// A diagnostic prints character columns, while `col` stays a byte offset
/// for the language server.
#[test]
fn a_rendered_column_counts_characters() {
    let diag = Diag {
        suggestions: Vec::new(),
        severity: Severity::Error,
        kind: DiagKind::Other,
        path: "q.cagara".into(),
        line: 1,
        col: 12,
        message: "boom".into(),
        source: "q = \"é\" & nope".into(),
        width: 4,
    };
    let rendered = diag.to_string();
    assert!(
        rendered.starts_with("q.cagara:1:11: error: boom"),
        "{rendered}"
    );
    assert_eq!(diag.col, 12, "the stored offset must stay a byte offset");
}

/// A wide glyph is two columns on screen, so the caret is drawn under the
/// text it names rather than one column to the left.
#[test]
fn a_wide_glyph_takes_two_columns_of_excerpt() {
    let diag = Diag {
        suggestions: Vec::new(),
        severity: Severity::Error,
        kind: DiagKind::Other,
        path: "q.cagara".into(),
        line: 1,
        // The 1-based byte column of `nope`: `-- ` is 3 bytes, each CJK
        // glyph is 3, and the space after them is 1.
        col: 11,
        message: "boom".into(),
        source: "-- 中文 nope".into(),
        width: 4,
    };
    let rendered = diag.to_string();
    assert!(
        rendered.starts_with("q.cagara:1:7: error: boom"),
        "{rendered}"
    );
    let caret = rendered.lines().last().expect("caret line");
    // `-- ` is 3 display columns, `中文` is 4, and the space after them is
    // 1: the four carets start at column 8, not at character 6.
    assert_eq!(&caret["   | ".len()..], "        ^^^^", "{rendered}");
}

/// A long source line is clipped around the caret rather than printed in
/// full.
#[test]
fn a_long_diagnostic_line_is_clipped() {
    let source: String = "a".repeat(1000);
    let diag = Diag {
        suggestions: Vec::new(),
        severity: Severity::Error,
        kind: DiagKind::Other,
        path: "q.cagara".into(),
        line: 1,
        col: 500,
        message: "boom".into(),
        source,
        width: 3,
    };
    let rendered = diag.to_string();
    assert!(rendered.contains('…'), "{rendered}");
    assert!(
        rendered
            .lines()
            .nth(1)
            .is_some_and(|line| line.chars().count() < 250),
        "the excerpt was not clipped: {rendered}"
    );
}

/// A UTF-8 BOM is accepted and never enters a span or excerpt.
#[test]
fn a_bom_is_not_source_text() {
    let src = "\u{feff}main = 1\n";
    let ws = Workspace::from_source(src);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert_eq!(ws.modules[ws.root].text, "main = 1\n");
    assert!(crate::check::check(&ws).errors().is_empty());

    let mut ws = Workspace::from_source("q = 1\n");
    let root = ws.root;
    assert!(ws.set_source(root, "\u{feff}q = 2\n".to_string()));
    assert_eq!(ws.modules[root].text, "q = 2\n");
}

/// Fixity cannot be declared, because the table is fixed.
///
/// `infixl` and `infixr` are no longer part of the language, so a line
/// that reads like a declaration is an ordinary definition — and one that
/// cannot shadow an operator, because the table is not built from source
/// at all.
#[test]
fn fixity_is_not_declarable() {
    // `infixl` is an ordinary name here, so this is a definition of it.
    let ws = Workspace::from_source("infixl = 1\nq = 1\n");
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);

    // A spelling outside the table still cannot be used as an operator.
    let ws = Workspace::from_source("q = a ~= b\n");
    assert!(
        ws.diags
            .iter()
            .any(|d| d.message.contains("unknown operator")),
        "{:?}",
        ws.diags
    );
}

/// `-- no prelude` on the first line removes the implicit import, and with
/// it every name the prelude defines — but not the grammar.
///
/// That split is the whole point: `&`, `where` and `+` are the compiler's
/// syntax, so they still parse, while `_&_`, `where` and `_+_` are names
/// the module no longer has. A user prelude is then just a module to
/// import.
#[test]
fn the_prelude_can_be_turned_off() {
    // Unknown names are a *checker* result, not a load diagnostic, so the
    // assertions below ask the checker.
    let msgs = |src: &str| -> Vec<String> {
        let ws = Workspace::from_source(src);
        let load: Vec<String> = ws.diags.iter().map(|d| d.message.clone()).collect();
        let tc = crate::check::check(&ws);
        load.into_iter()
            .chain(tc.errors().iter().map(|e| e.diag.message.clone()))
            .collect()
    };

    let errors = msgs("-- no prelude\nq = table \"s\" \"t\"\n");
    assert!(
        errors.iter().any(|m| m.contains("unknown name `table`")),
        "{errors:?}"
    );
    // No syntax error: the pipeline grammar does not depend on the prelude.
    assert!(
        !errors.iter().any(|m| m.contains("syntax error")),
        "the grammar must survive turning the prelude off: {errors:?}"
    );

    // A module that opts out can define the names itself — including the
    // `primitive` form, which needs no import because it is a body form
    // rather than a name.
    let errors = msgs(
        "-- no prelude\n\
             table : string -> string -> query ?r = primitive \"__table\"\n\
             t : query { a = int } = table \"s\" \"t\"\n",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

/// The `__` vocabulary belongs to the `primitive` body form, not to any
/// module's scope, so it is not a name a module can refer to.
#[test]
fn primitives_are_not_names_in_scope() {
    for src in [
        // In the prelude itself: the form is spelled, not the name.
        "q = __where\n",
        // And in a module that opted out.
        "-- no prelude\nq = __where\n",
    ] {
        let ws = Workspace::from_source(src);
        let tc = crate::check::check(&ws);
        assert!(
            tc.errors()
                .iter()
                .any(|e| e.diag.message.contains("unknown name `__where`")),
            "{src:?}: {:?}",
            tc.errors()
        );
    }
}

/// The exact marker, and only it, turns the prelude off.
///
/// The check is textual, so it has to be strict: a loose match would let
/// an ordinary comment disable the prelude by accident, and the symptom
/// would be a hundred unknown names rather than a word about the marker.
#[test]
fn the_opt_out_marker_is_exact() {
    for src in [
        // Leading whitespace, or anything after it, is not the marker.
        " -- no prelude\nq = 1\n",
        "# no prelude \nq = 1\n",
        "# no prelude, please\nq = 1\n",
        // Not on the first line.
        "# a comment\n-- no prelude\nq = 1\n",
    ] {
        // `upper` is the prelude's, so it resolving proves the prelude is
        // still there.
        let ws = Workspace::from_source(&format!(
            "{src}r : expr ?g ?r string -> expr ?g ?r string = upper\n"
        ));
        let tc = crate::check::check(&ws);
        assert!(
            !tc.errors()
                .iter()
                .any(|e| e.diag.message.contains("unknown name `upper`")),
            "{src:?} opted out but should not have: {:?}",
            tc.errors()
        );
    }
    // A trailing `\r` from a CRLF file is the one thing tolerated.
    let ws = Workspace::from_source("-- no prelude\r\nq = table \"s\" \"t\"\n");
    let tc = crate::check::check(&ws);
    assert!(
        tc.errors()
            .iter()
            .any(|e| e.diag.message.contains("unknown name `table`")),
        "CRLF must still opt out: {:?}",
        tc.errors()
    );
}

/// A save that changed no file invalidates nothing.
///
/// The editor watched-files and save paths both call `reload_from_disk`,
/// and their cost used to be the cost of reading the project: every loaded
/// module, back from disk, to compare texts. A save now costs one `stat`
/// per module, and a module that did not move keeps its memoized check and
/// every root's compilation with it.
#[test]
fn a_reload_that_changes_nothing_keeps_every_compilation() {
    let dir = PathBuf::from("/tmp/cagara-stamps");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.cagara");
    let lib = dir.join("lib.cagara");
    std::fs::write(&lib, "value = 1\n").unwrap();
    let root = "import \"lib.cagara\"\nq = value\n";
    std::fs::write(&a, root).unwrap();
    let buffers = HashMap::from([(a.clone(), root.to_string())]);
    let mut ws = Workspace::open_with_buffers(&a, root.to_string(), &buffers);
    let _ = crate::compile_diagnostics(&ws);
    assert!(ws.compilation_diagnostics().is_some());
    ws.take_needs_publish();

    // Written again with the same bytes, which is what an editor's
    // format-on-save does when the file is already formatted.
    std::fs::write(&lib, "value = 1\n").unwrap();
    assert!(ws.reload_from_disk());
    assert!(
        ws.compilation_diagnostics().is_some(),
        "a save of unchanged text dropped the compilation"
    );
    assert!(
        ws.take_needs_publish().is_empty(),
        "an unchanged file asked for a republish"
    );

    // A file of the same length, written later, is a change.
    std::fs::write(&lib, "value = 2\n").unwrap();
    assert!(ws.reload_from_disk());
    assert_eq!(
        ws.modules[ws.module_for_path(&lib).unwrap()].text,
        "value = 2\n"
    );
    assert!(
        ws.compilation_diagnostics().is_none(),
        "an edited import left the root's compilation in place"
    );
    assert_eq!(
        ws.take_needs_publish(),
        vec![ws.root],
        "the root that reads the edited file must be republished"
    );
}

/// Opening a document adds a module; it does not recompile the others.
///
/// The language server opened documents by rebuilding the graph around
/// them, so the Nth tab cost the checks of all N and every open document's
/// compilation was thrown away. Adding the buffer to the live database
/// leaves the other roots exactly as they were.
#[test]
fn adding_a_buffer_keeps_the_other_roots_compiled() {
    let dir = PathBuf::from("/tmp/cagara-add-buffer");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.cagara");
    let b = dir.join("b.cagara");
    let lib = dir.join("lib.cagara");
    std::fs::write(&lib, "value = 1\n").unwrap();
    let a_src = "import \"lib.cagara\"\nqa = value\n";
    std::fs::write(&a, a_src).unwrap();
    let buffers = HashMap::from([(a.clone(), a_src.to_string())]);
    let mut ws = Workspace::open_with_buffers(&a, a_src.to_string(), &buffers);

    assert!(ws.set_root_path(&a));
    let _ = crate::compile_diagnostics(&ws);
    assert!(ws.compilation_diagnostics().is_some(), "A compiled");
    ws.take_needs_publish();

    // Opening b: a new module, and a new root, in the same database.
    assert!(ws.add_buffer(&b, "qb = 1 + 1\n".to_string()));

    assert!(ws.set_root_path(&a));
    assert!(
        ws.compilation_diagnostics().is_some(),
        "opening a second document dropped the first one's compilation"
    );
    assert_eq!(
        ws.take_needs_publish(),
        vec![ws.module_for_path(&b).unwrap()]
    );

    assert!(ws.set_root_path(&b));
    let _ = crate::compile_diagnostics(&ws);
    assert!(ws.compilation_diagnostics().is_some(), "B compiles");
    assert!(
        crate::check::check(&ws).errors().is_empty(),
        "{:?}",
        ws.diags
    );
}

/// Closing a document goes back to its file without a rebuild.
#[test]
fn closing_a_buffer_returns_to_the_file_on_disk() {
    let dir = PathBuf::from("/tmp/cagara-drop-buffer");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.cagara");
    std::fs::write(&a, "q = 1\n").unwrap();
    let buffers = HashMap::from([(a.clone(), "q = 1\n".to_string())]);
    let mut ws = Workspace::open_with_buffers(&a, "q = 1\n".to_string(), &buffers);
    let m = ws.module_for_path(&a).unwrap();

    // An unsaved edit, then the document closes.
    assert!(ws.add_buffer(&a, "q = 2\n".to_string()));
    assert_eq!(ws.modules[m].text, "q = 2\n");
    assert!(ws.drop_buffer(&a));
    assert_eq!(ws.modules[m].text, "q = 1\n", "the disk text is back");

    // And a file that never existed has nothing to go back to.
    let ghost = dir.join("ghost.cagara");
    assert!(ws.add_buffer(&ghost, "q = 3\n".to_string()));
    assert!(ws.drop_buffer(&ghost), "a buffer with no file just goes");
    // Its absence is not a reason to rebuild the graph on the next save.
    assert!(
        ws.reload_from_disk(),
        "a document closed without ever being saved made the graph unreadable"
    );
}
