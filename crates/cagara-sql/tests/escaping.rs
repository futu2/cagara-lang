//! A string literal survives the trip to every target.
//!
//! String escaping is the one place where a backend bug is invisible to a
//! text-only dialect test: the SQL is well-formed either way, and only the
//! *value* differs. ClickHouse was the case that mattered — this pass doubled
//! a backslash and sqlglot's ClickHouse generator doubled it again, so a source
//! value with one `\` reached the server as two. No test read the literal back.
//!
//! So this file does not compare SQL text. It compiles one program per target,
//! decodes each string literal under that target's own escaping rules, and
//! asserts the decoded value is the one the source wrote.

use cagara_hir::{root_queries, Workspace};
use cagara_sql::{compile, dialect, Dialect, Options};

/// The two characters that have a spelling in a string literal: the quote that
/// ends it and the backslash that some targets read as an escape. A single
/// backslash is what exposed the ClickHouse bug; a quote beside it makes the
/// decoder exercise both rules at once.
const SOURCE: &str = r#"main = values [{ s = "a\\b", t = "it's" }]"#;

/// The value the source writes: `a\b` and `it's`.
const VALUES: [&str; 2] = ["a\\b", "it's"];

#[test]
fn every_target_receives_the_literal_the_source_wrote() {
    let ws = Workspace::from_source(SOURCE);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let queries = root_queries(&ws);
    let (_, rel) = queries
        .iter()
        .find(|(name, _)| name == "main")
        .unwrap_or_else(|| panic!("no `main`: {:?}", queries));
    let rel = rel
        .as_ref()
        .unwrap_or_else(|d| panic!("`main`: {}", d.message));

    for name in cagara_sql::DIALECT_NAMES {
        let to = dialect(name).unwrap_or_else(|| panic!("`{name}` is not a target"));
        let sql = compile(
            rel,
            Options {
                dialect: to,
                ..Options::default()
            },
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let literals = string_literals(&sql);
        assert_eq!(
            literals.len(),
            VALUES.len(),
            "{name}: expected {} string literals in `{sql}`",
            VALUES.len()
        );
        for (i, want) in VALUES.iter().enumerate() {
            // ClickHouse's literals really are backslash-escaped; every other
            // target on this list reads a backslash literally.
            let backslash = !matches!(
                to,
                Dialect::Ansi
                    | Dialect::Postgres
                    | Dialect::Redshift
                    | Dialect::DuckDb
                    | Dialect::Sqlite
                    | Dialect::Trino
                    | Dialect::Presto
                    | Dialect::Athena
                    | Dialect::Tsql
                    | Dialect::Oracle
            );
            let got = decode(&literals[i], backslash);
            assert_eq!(
                &got,
                want,
                "{name}: literal {} decoded to `{got}`, not `{want}`; SQL is `{sql}`",
                i + 1
            );
        }
    }
}

/// A string ending in a backslash must not make the post-generation scanner
/// think the closing quote is escaped. PostgreSQL, DuckDB and Trino read that
/// backslash literally, and the scanner then masked every internal
/// `CAGARA_*` marker after the literal, emitting it to the database.
#[test]
fn a_trailing_backslash_does_not_hide_finalize_markers() {
    let src = r#"main = values [{ s = "tail\\" }]"#;
    for to in [Dialect::DuckDb, Dialect::Postgres, Dialect::Trino] {
        let sql = compile_source(src, to);
        assert!(
            !sql.contains("CAGARA_"),
            "{to:?} leaked an internal marker: {sql}"
        );
    }

    // The same literal ahead of a DuckDB lambda marker.
    let src = r#"t : query { id = int, xs = list int } = values [ { id = 1, xs = [1, 2] } ]
main = t & select { s = "tail\\", ys = listMap (x => x * 2) .xs }"#;
    let sql = compile_source(src, Dialect::DuckDb);
    assert!(
        !sql.contains("CAGARA_") && sql.contains("lambda "),
        "DuckDB lambda marker was masked: {sql}"
    );
}

fn compile_source(src: &str, to: Dialect) -> String {
    let ws = Workspace::from_source(src);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let queries = root_queries(&ws);
    let (_, rel) = queries
        .iter()
        .find(|(name, _)| name == "main")
        .unwrap_or_else(|| panic!("no `main`: {:?}", queries));
    let rel = rel
        .as_ref()
        .unwrap_or_else(|d| panic!("`main`: {}", d.message));
    compile(
        rel,
        Options {
            dialect: to,
            ..Options::default()
        },
    )
    .unwrap_or_else(|e| panic!("{to:?}: {e}"))
}

/// Every single-quoted literal in `sql`, in source order, without the quotes.
///
/// The programs here contain no escaped quote outside a literal, so a literal
/// ends at the first quote not doubled by a second one. Backslash escapes are
/// left to [`decode`], which is where the target's rules live.
fn string_literals(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\'' {
            i += 1;
            continue;
        }
        let start = i + 1;
        i += 1;
        while i < chars.len() {
            if chars[i] == '\\' {
                // The escaped character, whatever it is, cannot end the literal.
                i += 2;
                continue;
            }
            if chars[i] == '\'' {
                if chars.get(i + 1) == Some(&'\'') {
                    i += 2;
                    continue;
                }
                break;
            }
            i += 1;
        }
        out.push(chars[start..i.min(chars.len())].iter().collect());
        i += 1;
    }
    out
}

/// Read `literal` back under the target's rules: a doubled quote is always a
/// quote, and a backslash introduces the next character on the targets that
/// treat it as an escape.
fn decode(literal: &str, backslash: bool) -> String {
    let chars: Vec<char> = literal.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\'' if chars.get(i + 1) == Some(&'\'') => {
                out.push('\'');
                i += 2;
            }
            '\\' if backslash => {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                } else {
                    out.push('\\');
                    i += 1;
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// The decoder is the oracle the assertions rest on, so pin it directly: an
/// over-escaped literal must not decode back to the same value.
#[test]
fn the_decoder_separates_the_escaping_classes() {
    // Backslash-escaping target: `\\` is one backslash, `''` is a quote.
    assert_eq!(decode(r"a\\b", true), "a\\b");
    assert_eq!(decode("it''s", true), "it's");
    // A literal-backslash target: `\\` stays two characters.
    assert_eq!(decode(r"a\\b", false), r"a\\b");
}
