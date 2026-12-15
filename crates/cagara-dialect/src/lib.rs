//! The target vocabulary Cagara exposes: which dialects a run accepts, their
//! published names, and the canonical spelling a message or configuration
//! prints.
//!
//! This crate sits below both shells and the SQL backend. `cagara-config` only
//! needs to validate a `cagara.toml` dialect against the same list the CLI and
//! the language server accept, and it should not depend on the SQL backend to
//! do that. `cagara-sql` re-exports these items, so existing callers keep one
//! spelling and one list.
//!
//! The enum itself is sqlglot's: re-exporting it keeps one canonical type and
//! avoids a second, hand-copied target enum that would have to be converted at
//! every backend boundary. What lives here is Cagara's **surface** policy:

pub use sqlglot_rust::Dialect;

/// Look up a dialect by name (`ansi`, `postgres`, `duckdb`, ...).
///
/// Upstream recognizes 30 dialects but calls 12 of them *Community*; Cagara
/// exposes the 18 **Official** ones only. An alias still resolves to its listed
/// spelling (`postgresql` → `postgres`, `mssql` → `tsql`), while a Community
/// name (`doris`, `materialize`, `prql`, `tableau`, …) is refused like any other
/// unknown target. The surface stays one list a reader can hold in their head,
/// and a Community dialect cannot become a target by accident through a parser
/// that happens to know its spelling.
pub fn dialect(name: &str) -> Option<Dialect> {
    let d = Dialect::from_str(name)?;
    let canonical = self::name(d);
    DIALECT_NAMES.contains(&canonical).then_some(d)
}

/// Every dialect name [`dialect()`] accepts: the upstream **Official** dialects,
/// in the order the upstream enum lists them.
///
/// `sqlglot_rust::Dialect` has no iterator, so a caller that has to *list* the
/// targets — the `--dialect` usage error, the engine-verification table in
/// `cagara-sql`'s tests — needs one. This is that one, and it is deliberately
/// smaller than the enum: see [`dialect()`].
pub const DIALECT_NAMES: &[&str] = &[
    "ansi",
    "athena",
    "bigquery",
    "clickhouse",
    "databricks",
    "duckdb",
    "hive",
    "mysql",
    "oracle",
    "postgres",
    "presto",
    "redshift",
    "snowflake",
    "spark",
    "sqlite",
    "starrocks",
    "trino",
    "tsql",
];

/// The dialect's own name, for a message that has to name the target.
///
/// `sqlglot-rust`'s `Dialect` has no `Display` or `name()`, so this is the one
/// place the spelling lives. Exhaustive for the same reason the capability table
/// in `cagara-sql` is: a new upstream dialect becomes a compile error here
/// rather than a target with no printable name.
pub fn name(d: Dialect) -> &'static str {
    use Dialect::*;
    match d {
        Ansi => "ansi",
        Athena => "athena",
        BigQuery => "bigquery",
        ClickHouse => "clickhouse",
        Databricks => "databricks",
        Doris => "doris",
        Dremio => "dremio",
        Drill => "drill",
        Druid => "druid",
        DuckDb => "duckdb",
        Exasol => "exasol",
        Fabric => "fabric",
        Hive => "hive",
        Materialize => "materialize",
        Mysql => "mysql",
        Oracle => "oracle",
        Postgres => "postgres",
        Presto => "presto",
        Prql => "prql",
        Redshift => "redshift",
        RisingWave => "risingwave",
        SingleStore => "singlestore",
        Snowflake => "snowflake",
        Spark => "spark",
        Sqlite => "sqlite",
        StarRocks => "starrocks",
        Tableau => "tableau",
        Teradata => "teradata",
        Trino => "trino",
        Tsql => "tsql",
    }
}

#[cfg(test)]
mod tests {
    use super::{dialect, DIALECT_NAMES};

    /// The published name list and the parser agree, with no duplicates.
    ///
    /// `DIALECT_NAMES` exists because `sqlglot_rust::Dialect` has no iterator, and
    /// the CLI's usage error and the engine-verification table both need to *list*
    /// the targets. A name that is in the list but not accepted would print an
    /// unusable suggestion; a duplicate would print one twice.
    #[test]
    fn the_published_dialect_names_all_parse() {
        let mut seen = std::collections::HashSet::new();
        for name in DIALECT_NAMES {
            assert!(
                dialect(name).is_some(),
                "`{name}` is listed but `dialect()` does not accept it"
            );
            assert!(seen.insert(*name), "`{name}` is listed twice");
        }
        // The aliases upstream accepts map to the listed spelling, so a suggestion
        // and a successful parse never name the same target differently.
        for (alias, listed) in [
            ("postgresql", "postgres"),
            ("mssql", "tsql"),
            ("sqlserver", "tsql"),
        ] {
            assert_eq!(
                dialect(alias),
                dialect(listed),
                "`{alias}` should mean `{listed}`"
            );
        }
    }

    /// Cagara exposes the 18 upstream **Official** dialects, not all 30 names the
    /// parser knows.
    ///
    /// `sqlglot_rust::Dialect::from_str` accepts the Community dialects too; the
    /// list is what makes one selectable. This is the stable surface a user sees in
    /// `--dialect` and the LSP settings, so an upstream addition cannot widen it by
    /// accident.
    #[test]
    fn only_the_official_dialects_are_exposed() {
        assert_eq!(DIALECT_NAMES.len(), 18);
        for name in [
            "doris",
            "dremio",
            "drill",
            "druid",
            "exasol",
            "fabric",
            "materialize",
            "prql",
            "risingwave",
            "singlestore",
            "tableau",
            "teradata",
        ] {
            assert!(
                dialect(name).is_none(),
                "`{name}` is an upstream Community dialect and must not be selectable"
            );
        }
    }
}
