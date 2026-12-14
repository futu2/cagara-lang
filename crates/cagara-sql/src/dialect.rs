//! Dialect rewriting for the whole statement.
//!
//! The IR and `sql` templates are ANSI. This walks every block (derived
//! tables, CTE bodies, set-operation branches, join inputs) and every
//! expression slot to lower Cagara's date/string intrinsics (`CAGARA_*`),
//! spell string concatenation (`||` means OR in MySQL, so the MySQL and
//! T-SQL families get `CONCAT(a, b, ...)`), and apply the rewrites that depend
//! on the target's grammar. sqlglot's `dialects::transform` walks the same tree
//! itself since 0.13.2, so it runs once, over the finished statement, rather
//! than once per block.

use crate::stage::transform_deep;
use sqlglot_rust::ast::{
    BinaryOperator, Expr, OrderByItem, QuoteStyle, SelectItem, SelectStatement, TableSource,
    TypedFunction, UnaryOperator,
};
use sqlglot_rust::{Dialect, Statement};

/// The dialect grouping shared by statement rewriting and intrinsic lowering.
///
/// Both phases need "which engine family is this", and they must agree: the
/// MySQL family gets `CONCAT` *and* the MySQL intrinsic spellings. One map here
/// is the single place a new dialect is classified.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fam {
    Ansi,
    Mysql,
    Sqlite,
    Duck,
    Tsql,
    BigQuery,
    Snowflake,
    Trino,
    Spark,
}

/// One thing a target may or may not be able to say.
///
/// This is the *vocabulary* of the capability table below; each variant is a
/// construct Cagara can emit and a target may lack. Every question of the form
/// "does this dialect have X" is asked through [`support`] rather than through a
/// family test, because a family is a *grammar* grouping and capabilities do not
/// follow grammar: T-SQL shares no family with MySQL, yet neither has a `GROUPS`
/// frame, and Doris shares MySQL's family yet has `FULL JOIN`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Cap {
    /// `FULL [OUTER] JOIN`.
    FullJoin,
    /// `GROUP BY ROLLUP(…)` / `CUBE(…)`.
    GroupingSets,
    /// A `GROUPS` window frame.
    GroupsFrame,
    /// A `RANGE` window frame **with the ORDER BY this compiler writes**.
    RangeFrame,
    /// A `QUALIFY` clause — a filter that runs after the window functions.
    Qualify,
    /// An aggregate's `FILTER (WHERE …)` clause.
    Filter,
    /// A `list` value, which needs an array type.
    Arrays,
    /// An exact `DECIMAL(p, s)`.
    ExactDecimal,
    /// A decimal mean computed without floating point or silent rounding.
    ExactDecimalAvg,
}

/// What a target can do with one construct.
///
/// The four answers are kept distinct on purpose. Collapsing `Unverified` into
/// `Native` is how a dialect gets a claim nobody checked; collapsing `Emulated`
/// into `Unsupported` is how a language loses a construct for no reason.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Support {
    /// The target has the construct and Cagara emits it.
    Native,
    /// The target lacks it and Cagara rewrites it into equivalent SQL. The
    /// rewrite lives in [`crate::emulate`]; the result runs anywhere the
    /// original would have, which is the point.
    Emulated,
    /// Cagara emits the construct and no run has shown this target accepts it.
    /// It is not a claim of support — it is the honest name for "untested", and
    /// the dialect documentation lists these separately.
    Unverified,
    /// The target lacks the construct and no equivalent spelling exists, so the
    /// query is refused with a message naming what to write instead.
    Unsupported,
}

impl Support {
    /// Whether Cagara writes the construct out for this target.
    ///
    /// `Unverified` does: the alternative is refusing a construct on a target
    /// that may well have it, and the refusal would be indistinguishable from a
    /// real one. What it is *not* is a promise that the target reads it.
    pub(crate) fn emits(self) -> bool {
        matches!(self, Support::Native | Support::Unverified)
    }
}

/// The capability table: what `d` can do with `cap`.
///
/// Every function below matches on `Dialect` **exhaustively**, with no `_` arm.
/// That is deliberate and is the whole difference from the family tests this
/// replaced: `sqlglot-rust` adding a dialect is then a compile error here rather
/// than a new target that silently inherits whichever family happened to claim
/// it. The entries are grouped by answer, so each variant appears exactly once
/// per capability and the answer is readable as a list.
pub(crate) fn support(cap: Cap, d: Dialect) -> Support {
    match cap {
        Cap::FullJoin => full_join(d),
        Cap::GroupingSets => grouping_sets(d),
        Cap::GroupsFrame => groups_frame(d),
        Cap::RangeFrame => range_frame(d),
        Cap::Qualify => qualify(d),
        Cap::Filter => filter(d),
        Cap::Arrays => arrays(d),
        Cap::ExactDecimal => exact_decimal(d),
        Cap::ExactDecimalAvg => exact_decimal_avg(d),
    }
}

/// The dialect's own name, for a message that has to name the target.
///
/// `sqlglot-rust`'s `Dialect` has no `Display` or `name()`, so this is the one
/// place the spelling lives. Exhaustive for the same reason the table is.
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

/// `FULL [OUTER] JOIN`.
///
/// MySQL has only `LEFT`/`RIGHT` joins, and so do the engines that keep its
/// grammar. They are listed as a group because the group is what shares the
/// *join grammar* — and the emulation is correct on any target, so a member that
/// has since gained `FULL JOIN` loses nothing but a little brevity.
fn full_join(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        Mysql | Doris | SingleStore | StarRocks => Support::Emulated,
        // Not SQL targets in any checkable sense.
        Prql | Tableau => Support::Unverified,
        Ansi | Athena | BigQuery | ClickHouse | Databricks | Dremio | Drill | Druid | DuckDb
        | Exasol | Fabric | Hive | Materialize | Oracle | Postgres | Presto | Redshift
        | RisingWave | Snowflake | Spark | Sqlite | Teradata | Trino | Tsql => Support::Native,
    }
}

/// `GROUP BY ROLLUP(…)` / `CUBE(…)`.
///
/// Two targets lack grouping sets, for different reasons, and both get the same
/// emulation — one `agg` per grouping set, `UNION ALL`ed together, which is
/// exactly what the refusals used to tell the reader to write by hand:
///
/// * SQLite has no grouping sets at all.
/// * MySQL has `GROUP BY … WITH ROLLUP`, which is *not* the same operation: it
///   rolls up the whole key list (so a plain key beside the rolled-up ones would
///   gain a grand total it did not ask for) and cannot be combined with `ORDER
///   BY`. Measured on MariaDB 11.4: `Incorrect usage of CUBE/ROLLUP and ORDER BY`.
fn grouping_sets(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        Sqlite | Mysql | Doris | SingleStore | StarRocks => Support::Emulated,
        // ClickHouse has `GROUP BY CUBE`, but its missing keys are the type's
        // default (`0`, `''`), not NULL, so the rows are not the language's.
        // Measured on 24.8: `rollup1` answered `0` where PostgreSQL answers
        // NULL, and plain keys beside a `ROLLUP` are a "Function ROLLUP does
        // not exist" error. The enumeration rewrite is exact, so emulate it.
        ClickHouse => Support::Emulated,
        Drill | Druid | Prql | Tableau => Support::Unverified,
        Ansi | Athena | BigQuery | Databricks | Dremio | DuckDb | Exasol | Fabric | Hive
        | Materialize | Oracle | Postgres | Presto | Redshift | RisingWave | Snowflake | Spark
        | Teradata | Trino | Tsql => Support::Native,
    }
}

/// A `GROUPS` window frame.
///
/// The units are one word apart in the clause, which is exactly the shape that
/// gets assumed wrong: `ROWS` and `RANGE` are near-universal and `GROUPS` is
/// not. Two lists, both from documentation rather than from a family rule:
///
/// * measured on a server — MariaDB 11.4 rejects `GROUPS BETWEEN 1 PRECEDING AND
///   CURRENT ROW` with `ERROR 1064 … near 'GROUPS BETWEEN …'`;
/// * documented as `{ ROWS | RANGE }` — T-SQL, BigQuery, Hive, Redshift,
///   Snowflake and Teradata.
///
/// There is no rewrite: `RANGE` would answer the same only when the order key
/// has no peers within the offset, which is the case `groups` exists to handle.
fn groups_frame(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        Mysql | Doris | SingleStore | StarRocks => Support::Unsupported,
        Tsql | Fabric | BigQuery | Hive | Redshift | Snowflake | Teradata => Support::Unsupported,
        // Measured on Spark 3.5.3: `GROUPS BETWEEN …` is a parse error; the
        // documented frame units are ROWS and RANGE.
        Spark | Databricks => Support::Unsupported,
        // Standard SQL:2011, and measured on the servers this repository runs.
        Ansi | Postgres | DuckDb | Sqlite | Trino | Presto | Athena | Oracle | Materialize
        | RisingWave => Support::Native,
        // Measured on ClickHouse 24.8: "Window frame 'GROUPS' is not implemented".
        ClickHouse => Support::Unsupported,
        Dremio | Drill | Druid | Exasol | Prql | Tableau => Support::Unverified,
    }
}

/// A `RANGE` window frame, **with the ORDER BY this compiler writes**.
///
/// Every target accepts one with a single sort key. The question is whether it
/// accepts the two this compiler writes on the dialects whose `NULLS LAST` is
/// emulated with a leading `CASE WHEN x IS NULL` key — and three of them do not:
///
/// * MariaDB: `RANGE-type frame requires ORDER BY clause with single sort key` (4019).
/// * T-SQL: the emulation's own output, run through DuckDB, says `RANGE frames must
///   have only one ORDER BY expression` — so the translated statement would be
///   refused there too.
///
/// So the answer is derived from [`null_order`] rather than from a second list: a
/// dialect needs the emulation exactly when its entry says there is no `NULLS LAST`
/// syntax. A second list would be a place for the two to disagree.
fn range_frame(d: Dialect) -> Support {
    match null_order(d) {
        Some((_, _, true)) => Support::Native,
        Some((_, _, false)) => Support::Unsupported,
        None => Support::Unverified,
    }
}

/// A `QUALIFY` clause.
///
/// Four targets have it. Everywhere else the filter becomes a derived table,
/// which is what `lower.rs` does: the clause is not rewritten per dialect by
/// sqlglot (it passes `QUALIFY` through to every target, which would be a syntax
/// error on the rest), so the decision has to be made before the statement exists.
/// The derived table is correct on every target, so this is `Emulated` rather than
/// `Unsupported` wherever the clause is missing.
fn qualify(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        DuckDb | Snowflake | BigQuery | Teradata => Support::Native,
        Ansi | Athena | ClickHouse | Databricks | Dremio | Drill | Druid | Doris | Exasol
        | Fabric | Hive | Materialize | Mysql | Oracle | Postgres | Presto | Prql | Redshift
        | RisingWave | SingleStore | Spark | Sqlite | StarRocks | Tableau | Trino | Tsql => {
            Support::Emulated
        }
    }
}

/// An aggregate's `FILTER (WHERE …)` clause.
///
/// Standard SQL since 2003, and every engine here that has it treats it as a
/// suffix of the aggregate call. The ones that do not get the portable spelling
/// instead, applied by [`rewrite`] — `SUM(CASE WHEN p THEN x END)`.
///
/// `CASE` is readable everywhere, so this is `Emulated` and never `Unsupported`.
/// That is also why the `Native` list is short: an engine that *does* have the
/// clause but whose support nobody checked loses nothing but the shorter
/// spelling, and the alternative — emitting `FILTER` on a target that rejects it
/// — is a query that fails at the server.
fn filter(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        Ansi | Postgres | DuckDb | Sqlite | Trino | Presto | Athena | Snowflake | Redshift
        | Materialize | RisingWave => Support::Native,
        BigQuery | ClickHouse | Databricks | Dremio | Drill | Druid | Doris | Exasol | Fabric
        | Hive | Mysql | Oracle | Prql | SingleStore | Spark | StarRocks | Tableau | Teradata
        | Tsql => Support::Emulated,
    }
}

/// A `list` value, which needs an array type.
///
/// The type and its functions are spelled for ANSI, PostgreSQL, DuckDB,
/// Materialize, RisingWave, Trino/Presto/Athena, Spark/Databricks, ClickHouse and
/// BigQuery. A dialect without an array type refuses the query rather than
/// writing JSON text, which would change the column's type without saying so.
///
/// The list is explicit because the spelling is: a target whose intrinsic
/// spelling was never written cannot be handed `ARRAY_AGG` on the strength of
/// "its family has arrays". `unnest` is narrower than this capability — it
/// additionally needs a LATERAL relation — and is refused separately.
fn arrays(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        Ansi | Postgres | DuckDb | Materialize | RisingWave | Trino | Presto | Athena | Spark
        | Databricks | ClickHouse | BigQuery => Support::Native,
        Dremio | Drill | Druid | Doris | Exasol | Fabric | Hive | Mysql | Oracle | Prql
        | Redshift | SingleStore | Snowflake | Sqlite | StarRocks | Tableau | Teradata | Tsql => {
            Support::Unsupported
        }
    }
}

/// An exact `DECIMAL(p, s)`.
///
/// SQLite's `NUMERIC` affinity stores what it is given as INTEGER or REAL, so a
/// value cast to `DECIMAL(10, 2)` there is a binary float wearing the type's
/// name — the one thing this type exists to prevent. Every other target here has
/// a fixed-point type.
fn exact_decimal(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        Sqlite => Support::Unsupported,
        Ansi | Athena | BigQuery | ClickHouse | Databricks | Dremio | Drill | Druid | Doris
        | DuckDb | Exasol | Fabric | Hive | Materialize | Mysql | Oracle | Postgres | Presto
        | Prql | Redshift | RisingWave | SingleStore | Snowflake | Spark | StarRocks | Tableau
        | Teradata | Trino | Tsql => Support::Native,
    }
}

/// These two lowerings have exact integer quotient/remainder and an engine test.
fn exact_decimal_avg(d: Dialect) -> Support {
    use Dialect::*;
    match d {
        DuckDb | Postgres => Support::Emulated,
        Ansi | Materialize | RisingWave | Athena | BigQuery | ClickHouse | Databricks | Dremio
        | Drill | Druid | Doris | Exasol | Fabric | Hive | Mysql | Oracle | Presto | Prql
        | Redshift | SingleStore | Snowflake | Spark | Sqlite | StarRocks | Tableau | Teradata
        | Trino | Tsql => Support::Unsupported,
    }
}

/// Does this target have a `QUALIFY` clause it can read?
///
/// The shorthand `lower.rs` asks for, so a call site does not have to spell out
/// "and not `Unverified`" every time.
pub(crate) fn supports_qualify(d: Dialect) -> bool {
    support(Cap::Qualify, d).emits()
}

pub(crate) fn fam(d: Dialect) -> Fam {
    match d {
        Dialect::Mysql | Dialect::Doris | Dialect::SingleStore | Dialect::StarRocks => Fam::Mysql,
        Dialect::Sqlite => Fam::Sqlite,
        Dialect::DuckDb => Fam::Duck,
        Dialect::Tsql | Dialect::Fabric => Fam::Tsql,
        Dialect::BigQuery => Fam::BigQuery,
        Dialect::Snowflake => Fam::Snowflake,
        Dialect::Trino | Dialect::Presto | Dialect::Athena => Fam::Trino,
        Dialect::Spark | Dialect::Databricks => Fam::Spark,
        _ => Fam::Ansi,
    }
}

pub fn rewrite(stmt: Statement, to: Dialect) -> Result<Statement, String> {
    let Statement::Select(mut sel) = stmt else {
        return Ok(stmt);
    };
    block(&mut sel, to)?;
    if to == Dialect::Ansi {
        return Ok(Statement::Select(sel));
    }
    // sqlglot 0.13.2's `transform` walks every block itself, so it runs once,
    // over the finished statement, instead of once per block.
    let Statement::Select(mut sel) =
        sqlglot_rust::dialects::transform(&Statement::Select(sel), Dialect::Ansi, to)
    else {
        // sqlglot's transform is supposed to pass a SELECT back through; a
        // future version that does not must be an error, not an empty block.
        return Err("internal: dialect transform dropped a SELECT block".into());
    };
    trino_paging(&mut sel, to);
    Ok(Statement::Select(sel))
}

/// Is this the Trino grammar family (`OFFSET` before `LIMIT`)?
fn trino(d: Dialect) -> bool {
    matches!(d, Dialect::Trino | Dialect::Presto | Dialect::Athena)
}

fn tsql(d: Dialect) -> bool {
    fam(d) == Fam::Tsql
}

/// Does the target have a table-valued `VALUES` constructor?
///
/// Only targets whose grammar reads `(VALUES (…), (…)) AS t(cols)` are listed.
/// MySQL, SQLite, BigQuery, ClickHouse and Snowflake have no such form, so they
/// keep the portable `SELECT … UNION ALL` spelling.
pub(crate) fn native_values(d: Dialect) -> bool {
    matches!(
        d,
        Dialect::Trino | Dialect::Presto | Dialect::Athena | Dialect::Postgres | Dialect::DuckDb
    )
}

fn mysql(d: Dialect) -> bool {
    fam(d) == Fam::Mysql
}

pub(crate) fn needs_volatile_offset(dialect: Dialect) -> bool {
    dialect == Dialect::Sqlite || mysql(dialect)
}

fn concat_as_function(d: Dialect) -> bool {
    matches!(fam(d), Fam::Mysql | Fam::Tsql)
}

/// Dialects whose string literals treat `\` as an escape character, so a
/// literal `\'` would end the string early.
///
/// This cuts across [`Fam`] (Hive has no family of its own), so it is its own
/// list rather than a family test.
///
/// ClickHouse belongs to the same class in the language, but not in this pass:
/// sqlglot's generator already doubles a backslash for ClickHouse, and it is
/// the one generator that does. Doubling here too produced four backslashes
/// for a source value with one, so ClickHouse is deliberately absent.
fn backslash_escapes(d: Dialect) -> bool {
    mysql(d)
        || matches!(
            d,
            Dialect::BigQuery
                | Dialect::Snowflake
                | Dialect::Hive
                | Dialect::Spark
                | Dialect::Databricks
        )
}

fn block(sel: &mut SelectStatement, to: Dialect) -> Result<(), String> {
    // Inner blocks first: CTE bodies, then the FROM / JOIN inputs.
    for cte in &mut sel.ctes {
        nested(&mut cte.query, to)?;
    }
    if let Some(from) = &mut sel.from {
        source(&mut from.source, to)?;
    }
    for j in &mut sel.joins {
        source(&mut j.table, to)?;
    }

    // `offset` alone: a lone OFFSET is not valid everywhere, so spell the
    // "no limit" the dialect needs.
    //
    //   * MySQL has no OFFSET of its own; its documented idiom is the largest
    //     BIGINT UNSIGNED as the LIMIT.
    //   * SQLite rejects a bare `OFFSET` outright, and *also* rejects the
    //     MySQL trick above (`datatype mismatch`): its spelling is `LIMIT -1`.
    //   * T-SQL rejects `OFFSET n ROWS` with no FETCH — the two are one
    //     syntactic unit — and additionally requires an ORDER BY. Setting the
    //     limit here is what makes sqlglot emit
    //     `OFFSET n ROWS FETCH NEXT m ROWS ONLY`.
    //
    // The ORDER BY requirement is a *syntax* requirement, not a semantic one, so it
    // is met the way the target spells it rather than by refusing the query: sqlglot
    // writes `ORDER BY (SELECT NULL)`, which is the documented T-SQL idiom for paging
    // with no meaningful order. Refusing instead made acceptance depend on the target
    // — `offset 5` was an error on T-SQL and fine everywhere else — and it was not
    // even consistent within T-SQL: the refusal only fired when there was no limit,
    // so `offset 5 & limit 3` emitted the dummy order and compiled while `offset 5`
    // alone did not. Paging without an `order` is nondeterministic on every engine;
    // that is what `limit` without `order` has always meant here, and T-SQL is not
    // special in needing to be told so.
    if sel.offset.is_some() && sel.limit.is_none() {
        if mysql(to) {
            sel.limit = Some(Expr::Number("18446744073709551615".into()));
        } else if matches!(to, Dialect::Sqlite) {
            sel.limit = Some(Expr::Number("-1".into()));
        } else if tsql(to) {
            // `FETCH NEXT` needs a row count; mimic sqlglot's own choice for
            // "all remaining rows" on this dialect.
            sel.limit = Some(Expr::Number("9223372036854775807".into()));
        }
    }

    // Every expression slot of this block.
    for item in &mut sel.columns {
        if let SelectItem::Expr { expr: e, .. } = item {
            *e = expr(std::mem::replace(e, Expr::Null), to)?;
            // T-SQL has no boolean values, only conditions: a condition as a
            // column becomes 1 / 0, and stays NULL when it is unknown.
            if tsql(to) && is_condition(e) {
                let p = std::mem::replace(e, Expr::Null);
                *e = Expr::Case {
                    operand: None,
                    when_clauses: vec![
                        (p.clone(), Expr::Number("1".into())),
                        (not(p), Expr::Number("0".into())),
                    ],
                    else_clause: None,
                };
            }
        }
    }
    // T-SQL rejects an output alias *inside* an expression: `ORDER BY CASE WHEN
    // label IS NULL …` is "Invalid column name 'label'" even though `ORDER BY
    // label` is fine, and the null-ordering emulation below is exactly that
    // expression. The projection's own expression is what the alias means, so the
    // emulation uses it there and leaves the plain key alone. Measured on SQL
    // Server 2022; `adults` in the report example was the case that found it.
    let aliases: Vec<(String, Expr)> = sel
        .columns
        .iter()
        .filter_map(|item| match item {
            SelectItem::Expr {
                expr,
                alias: Some(alias),
                ..
            } => Some((alias.clone(), expr.clone())),
            _ => None,
        })
        .collect();
    let resolve = |e: &Expr| -> Expr {
        if tsql(to) {
            if let Expr::Column {
                table: None, name, ..
            } = e
            {
                if let Some((_, expr)) = aliases.iter().find(|(a, _)| a == name) {
                    return expr.clone();
                }
            }
        }
        e.clone()
    };
    nulls_last_with(&mut sel.order_by, to, &resolve);
    for e in [&mut sel.where_clause, &mut sel.having]
        .into_iter()
        .flatten()
    {
        *e = expr(std::mem::replace(e, Expr::Null), to)?;
    }
    for e in &mut sel.group_by {
        *e = expr(std::mem::replace(e, Expr::Null), to)?;
    }
    for o in &mut sel.order_by {
        o.expr = expr(std::mem::replace(&mut o.expr, Expr::Null), to)?;
        // T-SQL has no boolean *value*, so a condition cannot be a sort key:
        // `nullsFirst (asc .v)` lowers to `ORDER BY v IS NULL DESC`, which SQL
        // Server rejects ("Incorrect syntax near the keyword 'IS'"). The same
        // 1/0 CASE a boolean column gets keeps the meaning, because 1 (NULL)
        // sorting descending is still first.
        if tsql(to) && is_condition(&o.expr) {
            let p = std::mem::replace(&mut o.expr, Expr::Null);
            o.expr = Expr::Case {
                operand: None,
                when_clauses: vec![
                    (p.clone(), Expr::Number("1".into())),
                    (not(p), Expr::Number("0".into())),
                ],
                else_clause: None,
            };
        }
    }
    for j in &mut sel.joins {
        if let Some(on) = &mut j.on {
            *on = expr(std::mem::replace(on, Expr::Null), to)?;
        }
    }

    Ok(())
}

/// Spell a Trino-family `LIMIT … OFFSET …` pair with the standard clause.
///
/// Trino puts `OFFSET` *before* `LIMIT` — its grammar is `[ OFFSET n [ ROW |
/// ROWS ] ] [ LIMIT n ]`, in that order — and sqlglot writes `LIMIT` then
/// `OFFSET` for every target. `LIMIT 2 OFFSET 1` is a parse error there
/// (`mismatched input 'OFFSET'`), so the pair is spelled with the standard
/// clause instead: `OFFSET 1 FETCH FIRST 2 ROWS ONLY`, which the same generator
/// writes in the right order and Trino reads. Only the pair needs it; a limit
/// alone is `LIMIT n` and an offset alone is `OFFSET n`.
///
/// After the transform, not before: the transform rewrites the statement into
/// the target's own shape, and it turns `fetch_first` back into a `LIMIT` on
/// the way in. sqlglot's transform is recursive, so the fixup is too.
fn trino_paging(sel: &mut SelectStatement, to: Dialect) {
    if trino(to) && sel.limit.is_some() && sel.offset.is_some() {
        sel.fetch_first = sel.limit.take();
    }
    for cte in &mut sel.ctes {
        trino_paging_stmt(&mut cte.query, to);
    }
    if let Some(from) = &mut sel.from {
        trino_paging_source(&mut from.source, to);
    }
    for join in &mut sel.joins {
        trino_paging_source(&mut join.table, to);
        if let Some(on) = &mut join.on {
            trino_paging_expr(on, to);
        }
    }
    for item in &mut sel.columns {
        if let SelectItem::Expr { expr, .. } = item {
            trino_paging_expr(expr, to);
        }
    }
    for e in [&mut sel.where_clause, &mut sel.having, &mut sel.qualify]
        .into_iter()
        .flatten()
    {
        trino_paging_expr(e, to);
    }
    for e in &mut sel.group_by {
        trino_paging_expr(e, to);
    }
    for item in &mut sel.order_by {
        trino_paging_expr(&mut item.expr, to);
    }
}

fn trino_paging_stmt(stmt: &mut Statement, to: Dialect) {
    match stmt {
        Statement::Select(sel) => trino_paging(sel, to),
        Statement::SetOperation(set) => {
            trino_paging_stmt(&mut set.left, to);
            trino_paging_stmt(&mut set.right, to);
        }
        _ => {}
    }
}

fn trino_paging_source(source: &mut TableSource, to: Dialect) {
    match source {
        TableSource::Subquery { query, .. } => trino_paging_stmt(query, to),
        TableSource::Lateral { source } => trino_paging_source(source, to),
        TableSource::Pivot { source, .. } | TableSource::Unpivot { source, .. } => {
            trino_paging_source(source, to);
        }
        TableSource::Table(_) | TableSource::TableFunction { .. } | TableSource::Unnest { .. } => {}
    }
}

/// Reach the statements nested inside an expression (`EXISTS`, `IN`, scalar
/// subqueries); `Expr::transform` covers the expression containers around them.
fn trino_paging_expr(expr: &mut Expr, to: Dialect) {
    let taken = std::mem::replace(expr, Expr::Null);
    *expr = taken.transform(&|e| match e {
        Expr::Subquery(mut query) => {
            trino_paging_stmt(&mut query, to);
            Expr::Subquery(query)
        }
        Expr::Exists {
            mut subquery,
            negated,
        } => {
            trino_paging_stmt(&mut subquery, to);
            Expr::Exists { subquery, negated }
        }
        Expr::InSubquery {
            expr,
            mut subquery,
            negated,
        } => {
            trino_paging_stmt(&mut subquery, to);
            Expr::InSubquery {
                expr,
                subquery,
                negated,
            }
        }
        other => other,
    });
}

/// The last thing done to a statement, after it is generated.
///
/// One fixup lives here, and it is here rather than in the AST because the AST
/// cannot say it: sqlglot's `SetOperationStatement` has a single `all: bool`, so the
/// generator writes `UNION` or `UNION ALL` and nothing else. BigQuery's grammar is
/// `UNION { ALL | DISTINCT }` — plain `UNION` is a *syntax error*, not a default —
/// and the same for `INTERSECT` and `EXCEPT`. Python sqlglot encodes exactly this
/// (`SET_OP_DISTINCT_BY_DEFAULT` is `None` for all three on BigQuery) and writes the
/// keyword out; the Rust crate has no equivalent hook, so the keyword is added to the
/// text.
///
/// The scan is quote-aware, so a `'UNION'` in a string literal or a `"union"` column
/// name is left alone.
/// Rewrite the `CAGARA_VALUES` marker into a table-valued `VALUES` constructor.
///
/// The lowerer emits `CAGARA_VALUES(VALUES_COLUMNS('a', …), (…), (…)) AS t1`
/// because sqlglot's AST has no `VALUES` table source. By the time this runs the
/// generator has rendered each cell in the target's own syntax, so the text only
/// has to move the rows into the standard shape:
///
/// ```text
/// (VALUES (…), (…)) AS t1("a", …)
/// ```
///
/// The scan is quote-aware, and a marker whose text cannot be read back is left
/// alone rather than guessed at (the lowering is the only producer, so that
/// would be an internal error rather than user input).
fn native_values_sql(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 16);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_VALUES") {
            let args = split_top_level_arguments(&inner);
            let names = args.first().and_then(|first| {
                let first = first.trim();
                let inner = first.strip_prefix("VALUES_COLUMNS(")?.strip_suffix(')')?;
                Some(
                    split_top_level_arguments(inner)
                        .into_iter()
                        .map(|name| {
                            let name = name.trim();
                            name.strip_prefix('\'')
                                .and_then(|n| n.strip_suffix('\''))
                                .unwrap_or(name)
                                .replace("''", "'")
                        })
                        .collect::<Vec<_>>(),
                )
            });
            // The generator writes the alias after the table function; without
            // one the output columns could not be named, so leave the marker.
            let mut j = next;
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j += 1;
            }
            if chars
                .get(j..j + 2)
                .is_some_and(|w| w[0].eq_ignore_ascii_case(&'A') && w[1].eq_ignore_ascii_case(&'S'))
            {
                j += 2;
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
            }
            let alias_start = j;
            while chars
                .get(j)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                j += 1;
            }
            if let (Some(names), true) = (names, j > alias_start) {
                let alias: String = chars[alias_start..j].iter().collect();
                out.push_str("(VALUES ");
                for (index, row) in args.iter().skip(1).enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(row.trim());
                }
                out.push_str(") AS ");
                out.push_str(&alias);
                out.push('(');
                for (index, name) in names.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    out.push('"');
                    out.push_str(&name.replace('"', "\"\""));
                    out.push('"');
                }
                out.push(')');
                i = j;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Split a marker call's inner text at top-level commas, quote-aware.
fn split_top_level_arguments(inner: &str) -> Vec<String> {
    let chars: Vec<char> = inner.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                if chars.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(chars[start..i].iter().collect());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(chars[start..].iter().collect());
    out
}

pub(crate) fn finalize(sql: String, to: Dialect) -> String {
    let sql = match to {
        Dialect::BigQuery => bigquery_arrays(&backslash_escaped_literals(
            &explicit_set_operation_distinct(&sql),
        )),
        // Spark, Databricks and Hive read a backslash as an escape and do not
        // read the standard doubled quote: measured on Spark 3.5.3,
        // `SELECT 'it''s'` is the two-character `'it'` next to `'s'` (it
        // concatenates), not `it's`.
        Dialect::Spark | Dialect::Databricks | Dialect::Hive => {
            backslash_escaped_literals(&spark_unnest(&sql))
        }
        // ClickHouse defaults are not SQL defaults in two ways that change
        // answers rather than spellings, so the query states them:
        //
        // * `join_use_nulls = 1` makes the null-extended side of a LEFT/RIGHT/
        //   FULL join actually NULL. With the default (0) it is the type's
        //   default — `0`, `''` — so a LEFT JOIN row that matched nothing would
        //   answer `0` instead of NULL and `countOf` would count it.
        // * `prefer_column_name_to_alias = 1` resolves an identifier to an
        //   input column before an alias declared earlier in the same SELECT.
        //   Without it `SELECT a AS id, id AS a` is a "Cyclic aliases" error and
        //   `SELECT round(a / 3) AS a` reads the *output* `a`.
        //
        // Both are measured on ClickHouse 24.8. `explicit_set_operation_distinct`
        // is shared with BigQuery: ClickHouse also rejects a bare `UNION`.
        Dialect::ClickHouse => {
            let sql = clickhouse_unnest(&explicit_set_operation_distinct(&sql));
            format!("{sql} SETTINGS join_use_nulls = 1, prefer_column_name_to_alias = 1")
        }
        // DuckDB 2 reads `lambda x: body`; sqlglot 0.13 writes the deprecated
        // `x -> body` and has no dialect hook for the spelling. The backend
        // leaves a marker call where a lambda belongs, and this pass turns it
        // into the syntax the current DuckDB accepts.
        Dialect::DuckDb => duckdb_lambdas(&native_values_sql(&sql)),
        // Trino's UNNEST names its one column with a column list; sqlglot's
        // TableSource has only a table alias, so the lowerer leaves a marker
        // call and this pass appends `(value)`.
        Dialect::Trino | Dialect::Presto | Dialect::Athena => {
            trino_unnest(&native_values_sql(&sql))
        }
        Dialect::Postgres => array_subqueries(&pg_unnest_ord(&native_values_sql(&sql))),
        Dialect::Ansi => ansi_list_unnest(&sql),
        Dialect::Materialize | Dialect::RisingWave => array_subqueries(&ansi_list_unnest(&sql)),
        _ => sql,
    };
    param_markers(&sql, to)
}

/// The placeholder text for parameter `index` on `to`, or `None` when the target
/// has only positional `?` placeholders.
///
/// Numbered (or named) forms only: `--bind` reports an ordered parameter list,
/// and a bare `?` cannot state which parameter it is. The supported targets are
/// the ones whose client protocol numbers or names a parameter.
pub(crate) fn placeholder(to: Dialect, index: u32) -> Option<String> {
    Some(match to {
        Dialect::Postgres | Dialect::Redshift | Dialect::DuckDb => format!("${index}"),
        // SQLite's numbered form is `?NNN`, T-SQL's `sp_executesql` names are
        // `@pNNN`, Oracle's bind variables are `:NNN`, and BigQuery's named
        // parameters are `@name`.
        Dialect::Sqlite => format!("?{index}"),
        Dialect::Oracle => format!(":{index}"),
        Dialect::Tsql | Dialect::BigQuery => format!("@p{index}"),
        _ => return None,
    })
}

/// Why `to` cannot carry bind parameters, for the refusal message.
pub(crate) fn bind_refusal(to: Dialect) -> String {
    format!(
        "{} has only positional `?` placeholders, so `--bind` cannot number its parameters. \
         Compile with `--param NAME=VALUE` to inline the values, or pick a target with numbered \
         placeholders (postgres, redshift, duckdb, sqlite, oracle, tsql, bigquery)",
        name(to)
    )
}

/// Replace the lowerer's parameter markers with the target's placeholders.
///
/// The lowerer writes `CAGARA_PARAM_<n>` where a parameter belongs, because a
/// `Parameter` node carries whatever text it is given and the number is not a
/// spelling the generator knows. The scan is quote-aware, so a string literal
/// that happens to spell a marker is left alone; the lowerer is the only
/// producer, so a marker that cannot be read back is left as written rather
/// than guessed at.
fn param_markers(sql: &str, to: Dialect) -> String {
    const PREFIX: &str = "CAGARA_PARAM_";
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if starts_with(&chars, i, PREFIX) {
            let mut j = i + PREFIX.chars().count();
            let start = j;
            while chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
                j += 1;
            }
            let digits: String = chars[start..j].iter().collect();
            match digits.parse::<u32>().ok().and_then(|n| placeholder(to, n)) {
                Some(text) => out.push_str(&text),
                None => out.extend(chars[i..j].iter()),
            }
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn starts_with(chars: &[char], at: usize, prefix: &str) -> bool {
    prefix
        .chars()
        .enumerate()
        .all(|(k, p)| chars.get(at + k) == Some(&p))
}

/// Rewrite BigQuery's list markers: `CAGARA_BQ_ARRAY(…)` to `[…]` literals,
/// `CAGARA_BQ_IN_UNNEST(…)` to `value IN UNNEST(list)`, the `IGNORE NULLS`
/// aggregate spellings, and `CAGARA_BQ_ARRAY_SUBQUERY((SELECT …))` to
/// `ARRAY(SELECT …)`.
///
/// sqlglot writes `ARRAY[…]` for every target; BigQuery's literal is `[…]`, and
/// its nested literal is `[[…]]` as well. It has no node for `ARRAY(subquery)`,
/// so the backend wraps the expression subquery in a marker. The marker keeps
/// both conversions out of the generic generator and the scan is quote-aware
/// and balanced.
fn bigquery_arrays(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 4);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_BQ_ARRAY_SUBQUERY") {
            // The inner text is sqlglot's expression subquery, `(SELECT …)`.
            // `ARRAY` takes the statement without its own parentheses.
            let inner = inner.trim();
            let inner = inner
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(inner);
            out.push_str("ARRAY(");
            out.push_str(&bigquery_arrays(inner));
            out.push(')');
            i = next;
            continue;
        }
        if let Some((inner, next)) =
            marker_arguments(&chars, i, "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS_DISTINCT")
        {
            out.push_str("ARRAY_AGG(DISTINCT ");
            out.push_str(&bigquery_arrays(&inner));
            out.push_str(" IGNORE NULLS)");
            i = next;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS")
        {
            out.push_str("ARRAY_AGG(");
            out.push_str(&bigquery_arrays(&inner));
            out.push_str(" IGNORE NULLS)");
            i = next;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_BQ_ARRAY") {
            out.push('[');
            out.push_str(&bigquery_arrays(&inner));
            out.push(']');
            i = next;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_BQ_IN_UNNEST") {
            if let Some((value, list)) = split_top_level_comma(&inner) {
                out.push_str(&bigquery_arrays(value.trim()));
                out.push_str(" IN UNNEST(");
                out.push_str(&bigquery_arrays(list.trim()));
                out.push(')');
                i = next;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Split one marker's arguments at the first top-level comma.
fn split_top_level_comma(inner: &str) -> Option<(&str, &str)> {
    let chars: Vec<char> = inner.chars().collect();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                if chars.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let byte = chars[..i].iter().map(|c| c.len_utf8()).sum();
                return Some((&inner[..byte], &inner[byte + 1..]));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Rewrite `CAGARA_PG_UNNEST_ORD(xs)` to
/// `UNNEST(xs) WITH ORDINALITY AS cagara_unnest(v, ord)`.
///
/// sqlglot's `TableSource::Unnest` has `with_offset` (BigQuery's `WITH OFFSET`)
/// but no ordinality column. The flat map needs the ordinal to keep the
/// flattened list's order, so the marker carries the unnest and `finalize`
/// writes the clause.
fn pg_unnest_ord(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 48);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_PG_UNNEST_ORD") {
            out.push_str("UNNEST(");
            out.push_str(&pg_unnest_ord(&inner));
            out.push_str(") WITH ORDINALITY AS cagara_unnest(v, ord)");
            i = next;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Rewrite `CAGARA_ARRAY_SUBQUERY((SELECT …))` to `ARRAY(SELECT …)`.
///
/// PostgreSQL, Materialize and RisingWave spell the array constructor over a
/// subquery this way; sqlglot's expression subquery renders only the
/// parentheses, so the marker carries the `ARRAY` and `finalize` writes it.
fn array_subqueries(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_ARRAY_SUBQUERY") {
            let inner = inner.trim();
            let inner = inner
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(inner);
            out.push_str("ARRAY(");
            out.push_str(&array_subqueries(inner));
            out.push(')');
            i = next;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Rewrite the ANSI list markers to standard `UNNEST ... WITH ORDINALITY`.
///
/// `CAGARA_ANSI_UNNEST(xs, 'elem', 'idx')` becomes
/// `UNNEST(xs) WITH ORDINALITY AS cagara_unnest(elem, idx)`; the flat-map marker
/// also expands the body as a correlated `LATERAL UNNEST`, whose own ordinality
/// keeps the inner order. sqlglot's table function has only a table alias, so
/// the column list is written here.
fn ansi_list_unnest(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_ANSI_UNNEST_FLAT") {
            let Some((list, rest)) = split_top_level_comma(&inner) else {
                out.push_str("CAGARA_ANSI_UNNEST_FLAT(");
                out.push_str(&inner);
                out.push(')');
                i = next;
                continue;
            };
            let Some((body, names)) = split_top_level_comma(rest) else {
                out.push_str("CAGARA_ANSI_UNNEST_FLAT(");
                out.push_str(&inner);
                out.push(')');
                i = next;
                continue;
            };
            let Some((elem, idx)) = split_top_level_comma(names) else {
                out.push_str("CAGARA_ANSI_UNNEST_FLAT(");
                out.push_str(&inner);
                out.push(')');
                i = next;
                continue;
            };
            let elem = generated_name(elem);
            let idx = generated_name(idx);
            out.push_str("UNNEST(");
            out.push_str(&ansi_list_unnest(list.trim()));
            out.push_str(") WITH ORDINALITY AS cagara_unnest(");
            out.push_str(elem);
            out.push_str(", ");
            out.push_str(idx);
            out.push_str("), LATERAL UNNEST(");
            out.push_str(&ansi_list_unnest(body.trim()));
            out.push_str(") WITH ORDINALITY AS cagara_unnest_inner(");
            out.push_str(idx);
            out.push_str("_elem, ");
            out.push_str(idx);
            out.push_str("_ord)");
            i = next;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_ANSI_UNNEST") {
            let Some((list, names)) = split_top_level_comma(&inner) else {
                out.push_str("CAGARA_ANSI_UNNEST(");
                out.push_str(&inner);
                out.push(')');
                i = next;
                continue;
            };
            let Some((elem, idx)) = split_top_level_comma(names) else {
                out.push_str("CAGARA_ANSI_UNNEST(");
                out.push_str(&inner);
                out.push(')');
                i = next;
                continue;
            };
            out.push_str("UNNEST(");
            out.push_str(&ansi_list_unnest(list.trim()));
            out.push_str(") WITH ORDINALITY AS cagara_unnest(");
            out.push_str(generated_name(elem));
            out.push_str(", ");
            out.push_str(generated_name(idx));
            out.push(')');
            i = next;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The name from a generated string-literal marker argument.
fn generated_name(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(text)
}

/// Rewrite `CAGARA_LAMBDA(param, body)` markers to DuckDB's `lambda param: body`.
///
/// The scan is quote-aware and the marker's arguments are read with balanced
/// parentheses, so a comma or a `)` inside a nested call, a string, or another
/// marker does not end the argument. Nested markers are rewritten first by
/// recursing into the body; the result is the spelling DuckDB 2 requires.
fn duckdb_lambdas(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((param, body, next)) = parse_lambda_marker(&chars, i) {
            out.push_str("lambda ");
            out.push_str(param.trim());
            out.push_str(": ");
            out.push_str(duckdb_lambdas(body.trim()).trim());
            i = next;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Read one `CAGARA_LAMBDA(param, body)` at `start`, if one is there.
///
/// Returns the two argument slices and the index just past the closing `)`.
fn parse_lambda_marker(chars: &[char], start: usize) -> Option<(String, String, usize)> {
    const NAME: &str = "CAGARA_LAMBDA";
    let name: Vec<char> = NAME.chars().collect();
    if chars.get(start..start + name.len()) != Some(name.as_slice()) {
        return None;
    }
    let mut i = start + name.len();
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    if chars.get(i) != Some(&'(') {
        return None;
    }
    let open = i;
    i += 1;
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    let mut comma = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                if chars.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let inner_start = open + 1;
                    let inner_end = i;
                    let comma = comma?;
                    let param: String = chars[inner_start..comma].iter().collect();
                    let body: String = chars[comma + 1..inner_end].iter().collect();
                    return Some((param, body, i + 1));
                }
            }
            ',' if depth == 1 => comma = Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Rewrite `CAGARA_UNNEST(xs) AS t1` to `UNNEST(xs) AS t1(value)`.
///
/// The table alias is the one part sqlglot's `TableSource::TableFunction` can
/// express and the column list is the part it cannot; the lowerer emits the
/// marker only for the three Trino spellings.
fn trino_unnest(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, "CAGARA_UNNEST") {
            let mut j = next;
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j += 1;
            }
            let as_word: String = chars.get(j..j + 2).unwrap_or(&[]).iter().collect();
            if as_word.eq_ignore_ascii_case("AS") {
                j += 2;
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
                let start = j;
                while chars
                    .get(j)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '"' || *c == '`')
                {
                    j += 1;
                }
                if j > start {
                    let alias: String = chars[start..j].iter().collect();
                    out.push_str("UNNEST(");
                    out.push_str(&trino_unnest(&inner));
                    out.push_str(") AS ");
                    out.push_str(&alias);
                    out.push_str("(value)");
                    i = j;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The text inside `NAME(...)` at `start`, and the index just past its `)`.
fn marker_arguments(chars: &[char], start: usize, name: &str) -> Option<(String, usize)> {
    let name: Vec<char> = name.chars().collect();
    if chars.get(start..start + name.len()) != Some(name.as_slice()) {
        return None;
    }
    let mut i = start + name.len();
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    if chars.get(i) != Some(&'(') {
        return None;
    }
    let inner_start = i + 1;
    i += 1;
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                if chars.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let inner: String = chars[inner_start..i].iter().collect();
                    return Some((inner, i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Rewrite `CROSS JOIN CAGARA_ARRAY_JOIN(xs)` to `ARRAY JOIN xs AS value`.
///
/// ClickHouse's `ARRAY JOIN` is a clause, not a table source, and its column is
/// named by the `AS value` on the array expression rather than by a table alias.
/// The lowerer leaves the marker where the join would be; ClickHouse accepts the
/// clause after the other joins and before WHERE, which is that position.
fn clickhouse_unnest(sql: &str) -> String {
    const MARKER: &str = "CROSS JOIN CAGARA_ARRAY_JOIN";
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, MARKER) {
            out.push_str("ARRAY JOIN ");
            out.push_str(&clickhouse_unnest(&inner));
            out.push_str(" AS value");
            i = next;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Rewrite `CROSS JOIN CAGARA_LATERAL_VIEW(xs) AS t1` to
/// `LATERAL VIEW explode(xs) t1 AS value`.
///
/// Spark's generator is a clause, not a join, and its column is named by the
/// `AS value` after the table alias. `Stage::has_generator` keeps a later join
/// from being placed after this clause.
fn spark_unnest(sql: &str) -> String {
    const MARKER: &str = "CROSS JOIN CAGARA_LATERAL_VIEW";
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                    continue;
                }
            } else if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if let Some((inner, next)) = marker_arguments(&chars, i, MARKER) {
            let mut j = next;
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j += 1;
            }
            let as_word: String = chars.get(j..j + 2).unwrap_or(&[]).iter().collect();
            if as_word.eq_ignore_ascii_case("AS") {
                j += 2;
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
                let start = j;
                while chars
                    .get(j)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '"' || *c == '`')
                {
                    j += 1;
                }
                if j > start {
                    let alias: String = chars[start..j].iter().collect();
                    out.push_str("LATERAL VIEW explode(");
                    out.push_str(&spark_unnest(&inner));
                    out.push_str(") ");
                    out.push_str(&alias);
                    out.push_str(" AS value");
                    i = j;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Write a quote inside a string literal the way BigQuery writes it.
///
/// sqlglot's generator doubles a quote (`''`) for every dialect, which is the
/// standard-SQL spelling and what PostgreSQL, DuckDB, SQLite, MySQL, Trino and T-SQL
/// read. BigQuery does not: it has C-style escapes, and two adjacent string literals
/// are an *error*, not a concatenation —
///
/// ```text
/// ParseError: Adjacent string literals need to be separated by whitespace or comments.
/// ```
///
/// — so a value holding a quote produces SQL BigQuery cannot parse. Only the quote
/// needs rewriting: the crate's dialect transform already escapes backslashes for the
/// targets that read them as escapes, which is why `'a\\b'` is right there and
/// `'it''s'` is not.
///
/// Snowflake and Spark accept the doubled quote too, so they are left alone: this
/// changes what is broken and nothing else.
fn backslash_escaped_literals(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut i = 0;
    let mut in_literal = false;
    while i < chars.len() {
        let c = chars[i];
        if c != '\'' {
            out.push(c);
            i += 1;
            continue;
        }
        if !in_literal {
            in_literal = true;
            out.push(c);
            i += 1;
            continue;
        }
        // Inside a literal, `''` is one quote and BigQuery spells it `\'`; a lone
        // quote closes the literal.
        if chars.get(i + 1) == Some(&'\'') {
            out.push_str("\\'");
            i += 2;
            continue;
        }
        in_literal = false;
        out.push(c);
        i += 1;
    }
    out
}

/// Add `DISTINCT` to a set operation that has neither `ALL` nor `DISTINCT`.
fn explicit_set_operation_distinct(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut i = 0;
    // A quote opens a run that no keyword is looked for in; `''` inside a string is
    // an escaped quote rather than the end of it.
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == q {
                if chars.get(i + 1) == Some(&q) {
                    out.push(q);
                    i += 1;
                } else {
                    quote = None;
                }
            }
            i += 1;
            continue;
        }
        if c == '\'' || c == '"' || c == '`' {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        // A word: read it whole, then decide.
        if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let upper = word.to_ascii_uppercase();
            out.push_str(&word);
            if matches!(upper.as_str(), "UNION" | "INTERSECT" | "EXCEPT") {
                let rest: String = chars[i..].iter().collect();
                let next = rest.trim_start().to_ascii_uppercase();
                if !(next.starts_with("ALL") || next.starts_with("DISTINCT")) {
                    out.push_str(" DISTINCT");
                }
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// A statement nested in a query: a derived table, a CTE body, or a branch of
/// a set operation. A set operation is not a `Select`, so its own ORDER BY /
/// LIMIT / OFFSET are rewritten here; everything else is reached by `block`.
fn nested(s: &mut Statement, to: Dialect) -> Result<(), String> {
    match s {
        Statement::Select(sel) => block(sel, to),
        Statement::SetOperation(set) => {
            nested(&mut set.left, to)?;
            nested(&mut set.right, to)?;
            nulls_last(&mut set.order_by, to);
            for o in &mut set.order_by {
                o.expr = expr(std::mem::replace(&mut o.expr, Expr::Null), to)?;
            }
            for e in [&mut set.limit, &mut set.offset].into_iter().flatten() {
                *e = expr(std::mem::replace(e, Expr::Null), to)?;
            }
            Ok(())
        }
        // Cagara builds only SELECT and set-operation trees.
        _ => Ok(()),
    }
}

/// Rewrite the statements nested inside an expression, however deep the
/// expression puts them.
///
/// sqlglot's AST has three expression forms that carry a `Statement`, and
/// `Expr::transform` does not descend into any of them — it walks expressions,
/// and a statement is not one. So each is rewritten here, by `nested`, which is
/// what every other block already goes through.
fn subqueries(e: Expr, to: Dialect) -> Result<Expr, String> {
    crate::stage::try_transform_deep(e, &|e| {
        Ok(match e {
            Expr::Exists { subquery, negated } => Expr::Exists {
                subquery: Box::new(beside(*subquery, to)?),
                negated,
            },
            Expr::Subquery(sub) => Expr::Subquery(Box::new(beside(*sub, to)?)),
            Expr::InSubquery {
                expr,
                subquery,
                negated,
            } => Expr::InSubquery {
                expr,
                subquery: Box::new(beside(*subquery, to)?),
                negated,
            },
            other => other,
        })
    })
}

/// A statement that lives inside an expression, rewritten in place.
fn beside(mut s: Statement, to: Dialect) -> Result<Statement, String> {
    nested(&mut s, to)?;
    Ok(s)
}

fn source(src: &mut TableSource, to: Dialect) -> Result<(), String> {
    match src {
        TableSource::Subquery { query, .. } => nested(query, to)?,
        // sqlglot writes a table's schema as is, so quote it here.
        TableSource::Table(t) => {
            if let Some(s) = t.schema.as_mut().filter(|s| crate::stage::needs_quotes(s)) {
                *s = quote(s, to);
            }
        }
        // A table function's arguments are expressions like any other: an
        // `UNNEST` argument can be a list literal, and the native `values`
        // marker carries each row as a tuple of cells. Missing this left a
        // `CAGARA_LIST` marker inside the rows of a native `VALUES`.
        TableSource::TableFunction { args, .. } => {
            for arg in args {
                *arg = expr(std::mem::replace(arg, Expr::Null), to)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// An identifier in the dialect's quotes, the quote character doubled.
fn quote(name: &str, to: Dialect) -> String {
    let (open, close) = match QuoteStyle::for_dialect(to) {
        QuoteStyle::Backtick => ('`', '`'),
        QuoteStyle::Bracket => ('[', ']'),
        _ => ('"', '"'),
    };
    let escaped = name.replace(close, &format!("{close}{close}"));
    format!("{open}{escaped}{close}")
}

/// Spell a string↔datetime conversion the way the target does.
///
/// sqlglot emits `TO_CHAR(x, fmt)` / `TO_TIMESTAMP(x, fmt)` for a format
/// conversion, which only PostgreSQL reads. DuckDB and Trino have their own
/// pairs, and both take the same C-style format the template was written with:
/// `STRFTIME`/`STRPTIME` and `DATE_FORMAT`/`DATE_PARSE`.
fn format_call(e: Expr, f: Fam) -> Expr {
    let Expr::TypedFunction { func, filter, over } = e else {
        return e;
    };
    let (name, args) = match (&func, f) {
        (TypedFunction::StrToTime { expr, format }, Fam::Duck) => {
            ("strptime", vec![(**expr).clone(), (**format).clone()])
        }
        (TypedFunction::StrToTime { expr, format }, Fam::Trino) => {
            ("date_parse", vec![(**expr).clone(), (**format).clone()])
        }
        (TypedFunction::TimeToStr { expr, format }, Fam::Duck) => {
            ("strftime", vec![(**expr).clone(), (**format).clone()])
        }
        (TypedFunction::TimeToStr { expr, format }, Fam::Trino) => {
            ("date_format", vec![(**expr).clone(), (**format).clone()])
        }
        _ => {
            return Expr::TypedFunction { func, filter, over };
        }
    };
    Expr::Function {
        name: name.to_string(),
        args,
        distinct: false,
        filter,
        over,
        order_by: Vec::new(),
        within_group: false,
    }
}

/// Rewrite `FILTER (WHERE p)` into the portable `CASE` spelling.
///
/// A filtered aggregate keeps the rows the predicate keeps. Written as `CASE`
/// inside the argument that is the same aggregate for every engine, at the cost
/// of repeating the predicate once per argument — and a filter on `COUNT(*)`,
/// which has no argument, counts a constant instead.
fn fold_filter(e: Expr) -> Expr {
    let case = |p: Expr, then: Expr| Expr::Case {
        operand: None,
        when_clauses: vec![(p, then)],
        else_clause: None,
    };
    match e {
        // A bare call: the filter wraps each argument.
        Expr::Function {
            name,
            args,
            distinct,
            filter: Some(p),
            over,
            order_by,
            within_group,
        } => {
            let p = *p;
            let args = if args.is_empty() {
                vec![case(p, Expr::Number("1".into()))]
            } else {
                args.into_iter().map(|a| case(p.clone(), a)).collect()
            };
            Expr::Function {
                name,
                args,
                distinct,
                filter: None,
                over,
                order_by,
                within_group,
            }
        }
        // A call the parser knows: its argument is its only child, and
        // `COUNT(*)`'s wildcard becomes the constant the predicate counts.
        Expr::TypedFunction {
            func,
            filter: Some(p),
            over,
        } => {
            let p = *p;
            let wrapped = func.transform_children(&|child: Expr| {
                let then = match child {
                    Expr::Wildcard => Expr::Number("1".into()),
                    other => other,
                };
                case(p.clone(), then)
            });
            Expr::TypedFunction {
                func: wrapped,
                filter: None,
                over,
            }
        }
        other => other,
    }
}

/// One expression: intrinsics, concat lowering, then sqlglot's
/// per-expression rewrites (reached by wrapping it in a one-column SELECT).
fn expr(e: Expr, to: Dialect) -> Result<Expr, String> {
    let e = crate::intrinsics::lower(e, to)?;
    // A subquery inside an expression — `EXISTS (…)` from a semi/anti join, and
    // the two other spellings sqlglot's AST has — is a block of its own, and its
    // clauses need the same rewriting as any other. Missing this left a
    // `NULLS LAST` (and, without the statement transform's reach, other ANSI
    // spellings) inside an `EXISTS`, which MySQL and T-SQL cannot read:
    //
    //     WHERE EXISTS (SELECT … FROM (SELECT … ORDER BY id NULLS LAST) AS t1)
    let e = subqueries(e, to)?;
    // A filtered aggregate is `FILTER (WHERE …)` where the target has the
    // clause, and the portable `SUM(CASE WHEN … THEN x END)` where it does not.
    let e = if support(Cap::Filter, to).emits() {
        e
    } else {
        transform_deep(e, &fold_filter)
    };
    if to == Dialect::Ansi {
        return Ok(e);
    }
    let e = if backslash_escapes(to) {
        transform_deep(e, &|e| match e {
            Expr::StringLiteral(s) => Expr::StringLiteral(s.replace('\\', "\\\\")),
            other => other,
        })
    } else {
        e
    };
    let e = if concat_as_function(to) {
        transform_deep(e, &concat)
    } else {
        e
    };
    // PostgreSQL and SQLite have no `TRY_CAST`: it is a syntax error there, not a
    // NULL, and the server only finds out. The generic `ansi` target keeps the
    // spelling (it is the loose one); a named target that rejects it says so at
    // compile time.
    //
    // A `TRY_CAST` reaching here can only be a `sql` template's own text: the
    // prelude's `try*` casts go through `CAGARA_TRY_*`, which emulates the target
    // rather than emitting the keyword, so they never leave a `TryCast` node.
    let mut e = e;
    if matches!(to, Dialect::Postgres | Dialect::Sqlite) {
        let found = std::cell::Cell::new(false);
        let checked = transform_deep(e, &|e| {
            if matches!(e, Expr::TryCast { .. }) {
                found.set(true);
            }
            e
        });
        if found.get() {
            return Err(match to {
                Dialect::Sqlite => {
                    "SQLite has no `TRY_CAST`, so a `sql` template cannot spell one there — the \
                     server would reject the SQL rather than yield NULL. Use the prelude's `try*` \
                     casts (`tryInt`, `tryFloat`, `tryDate`), which emulate it per target"
                        .to_string()
                }
                _ => {
                    "PostgreSQL has no `TRY_CAST`, so a `try*` cast cannot be spelled there — the \
                     server would reject the SQL rather than yield NULL. Write the guard yourself \
                     (`CASE WHEN pg_input_is_valid(x, 'date') THEN CAST(x AS DATE) END`, PostgreSQL \
                     16+), or use a `to*` cast when the input is known to be shaped"
                        .to_string()
                }
            });
        }
        // PostgreSQL needs nothing further here. SQLite does — the `NULLS LAST` and
        // literal rewrites below — so it falls through rather than returning.
        if to == Dialect::Postgres {
            return Ok(checked);
        }
        e = checked;
    }
    // `TO_CHAR`/`TO_TIMESTAMP` are what sqlglot emits for a format conversion,
    // but only PostgreSQL has them spelled that way among the targets here.
    // DuckDB and Trino say `STRFTIME`/`STRPTIME` and `DATE_FORMAT`/`DATE_PARSE`,
    // with the same C-style format string the template already gave.
    let e = match fam(to) {
        Fam::Duck | Fam::Trino => transform_deep(e, &|e| format_call(e, fam(to))),
        _ => e,
    };
    // Window specs sort NULLs last too.
    let e = transform_deep(e, &|e| match e {
        Expr::Function {
            name,
            args,
            distinct,
            filter,
            over: Some(mut spec),
            order_by,
            within_group,
        } => {
            nulls_last(&mut spec.order_by, to);
            Expr::Function {
                name,
                args,
                distinct,
                filter,
                over: Some(spec),
                order_by,
                within_group,
            }
        }
        Expr::TypedFunction {
            func,
            filter,
            over: Some(mut spec),
        } => {
            nulls_last(&mut spec.order_by, to);
            Expr::TypedFunction {
                func,
                filter,
                over: Some(spec),
            }
        }
        other => other,
    });
    let mut sel = empty();
    sel.columns = vec![SelectItem::Expr {
        expr: e.clone(),
        alias: None,
        alias_quote_style: Default::default(),
    }];
    // The same policy as `block`: sqlglot's transform is supposed to hand the
    // SELECT back. Returning the untransformed expression instead would emit
    // ANSI syntax for a dialect where it means something else (`||` is OR in
    // MySQL), which is worse than failing.
    match sqlglot_rust::dialects::transform(&Statement::Select(sel), Dialect::Ansi, to) {
        Statement::Select(s) => match s.columns.into_iter().next() {
            Some(SelectItem::Expr { expr, .. }) => Ok(expr),
            _ => Err("internal: dialect transform dropped an expression".into()),
        },
        _ => Err("internal: dialect transform dropped a SELECT block".into()),
    }
}

/// Where a dialect sorts NULLs by default: `(last when ascending, last when
/// descending, has NULLS FIRST / LAST)`, or `None` when it is not known
/// (ANSI leaves it to the implementation).
fn null_order(d: Dialect) -> Option<(bool, bool, bool)> {
    use Dialect::*;
    Some(match d {
        DuckDb | Trino | Presto | Athena => (true, true, true),
        Postgres | Oracle | Snowflake | Redshift | Materialize | RisingWave => (true, false, true),
        Sqlite | BigQuery | Spark | Databricks | Hive => (false, true, true),
        _ if mysql(d) || tsql(d) => (false, true, false),
        _ => return None,
    })
}

/// Sort keys marked NULLS LAST, for the target: the clause is dropped where
/// it is the default, and emulated with a leading `CASE WHEN x IS NULL`
/// key where the dialect has no such clause.
fn nulls_last(items: &mut Vec<OrderByItem>, to: Dialect) {
    nulls_last_with(items, to, &|e| e.clone());
}

/// [`nulls_last`], with the emulation's leading key passed through `resolve`.
///
/// A target without a `NULLS LAST` clause gets a `CASE WHEN key IS NULL` key. On
/// T-SQL a key that is a select *alias* is fine on its own but not inside an
/// expression, so the caller substitutes the projection's expression for the alias
/// in that key — see `block`'s `resolve`.
fn nulls_last_with(items: &mut Vec<OrderByItem>, to: Dialect, resolve: &dyn Fn(&Expr) -> Expr) {
    let Some((asc_last, desc_last, syntax)) = null_order(to) else {
        return;
    };
    let mut out = Vec::with_capacity(items.len());
    for mut it in std::mem::take(items) {
        if it.nulls_first != Some(false) {
            out.push(it);
            continue;
        }
        let default_last = if it.ascending { asc_last } else { desc_last };
        if default_last {
            it.nulls_first = None;
        } else if !syntax {
            let is_null = Expr::IsNull {
                expr: Box::new(resolve(&it.expr)),
                negated: false,
            };
            out.push(OrderByItem {
                expr: Expr::Case {
                    operand: None,
                    when_clauses: vec![(is_null, Expr::Number("1".into()))],
                    else_clause: Some(Box::new(Expr::Number("0".into()))),
                },
                ascending: true,
                nulls_first: None,
            });
            it.nulls_first = None;
        }
        out.push(it);
    }
    *items = out;
}

/// An expression that is a condition rather than a value in T-SQL.
fn is_condition(e: &Expr) -> bool {
    match e {
        Expr::BinaryOp { op, .. } => matches!(
            op,
            BinaryOperator::Eq
                | BinaryOperator::Neq
                | BinaryOperator::Lt
                | BinaryOperator::Gt
                | BinaryOperator::LtEq
                | BinaryOperator::GtEq
                | BinaryOperator::And
                | BinaryOperator::Or
        ),
        Expr::UnaryOp {
            op: UnaryOperator::Not,
            ..
        } => true,
        Expr::IsNull { .. }
        | Expr::IsBool { .. }
        | Expr::Like { .. }
        | Expr::ILike { .. }
        | Expr::InList { .. }
        | Expr::Between { .. }
        | Expr::Exists { .. } => true,
        Expr::Nested(e) => is_condition(e),
        _ => false,
    }
}

fn not(e: Expr) -> Expr {
    Expr::UnaryOp {
        op: UnaryOperator::Not,
        expr: Box::new(Expr::Nested(Box::new(e))),
    }
}

/// `a || b || c` (any nesting, parenthesized or not) → `CONCAT(a, b, c)`.
fn concat(e: Expr) -> Expr {
    match e {
        Expr::BinaryOp {
            op: BinaryOperator::Concat,
            ..
        } => {
            let mut args = Vec::new();
            flatten(e, &mut args);
            Expr::Function {
                name: "CONCAT".into(),
                args,
                distinct: false,
                filter: None,
                over: None,
                order_by: vec![],
                within_group: false,
            }
        }
        other => other,
    }
}

fn flatten(e: Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Concat,
            right,
        } => {
            flatten(*left, out);
            flatten(*right, out);
        }
        Expr::Function { name, args, .. } if name == "CONCAT" => out.extend(args),
        // A parenthesized concatenation, `x <> (y <> z)`, arrives as
        // `Nested(Function CONCAT)`: the walk above is bottom-up.
        Expr::Nested(inner) if matches!(*inner, Expr::Function { ref name, .. } if name == "CONCAT") => {
            flatten(*inner, out)
        }
        other => out.push(other),
    }
}

fn empty() -> SelectStatement {
    SelectStatement {
        comments: vec![],
        ctes: vec![],
        distinct: false,
        top: None,
        columns: vec![],
        from: None,
        joins: vec![],
        where_clause: None,
        group_by: vec![],
        having: None,
        order_by: vec![],
        limit: None,
        offset: None,
        fetch_first: None,
        qualify: None,
        window_definitions: vec![],
        query_options: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every dialect `sqlglot-rust` knows is classified, for every capability.
    ///
    /// The point of the table is that a new dialect cannot silently inherit an
    /// answer, and that is only true if the table is total. `Dialect::all()` is the
    /// crate's own list, so a variant added there and not here fails this test
    /// rather than defaulting to whatever `fam` would have guessed.
    #[test]
    fn every_dialect_is_classified_for_every_capability() {
        let caps = [
            Cap::FullJoin,
            Cap::GroupingSets,
            Cap::GroupsFrame,
            Cap::RangeFrame,
            Cap::Qualify,
            Cap::Filter,
            Cap::Arrays,
            Cap::ExactDecimal,
            Cap::ExactDecimalAvg,
        ];
        for d in Dialect::all() {
            for cap in caps {
                // `support` matches exhaustively, so reaching here at all is the
                // test; naming the answer keeps the assertion honest.
                let s = support(cap, *d);
                assert!(
                    matches!(
                        s,
                        Support::Native
                            | Support::Emulated
                            | Support::Unverified
                            | Support::Unsupported
                    ),
                    "{d:?} / {cap:?}: {s:?}"
                );
                // Every dialect has a name, and it is the one a message would print.
                assert!(!name(*d).is_empty(), "{d:?}");
            }
        }
    }

    /// T-SQL is not the MySQL family, and it has no `GROUPS` frame either.
    ///
    /// The bug this pins: `supports_groups_frame` was `fam(d) != Fam::Mysql`, so it
    /// accepted T-SQL and the compiler emitted `GROUPS BETWEEN 1 PRECEDING AND
    /// CURRENT ROW` for a server whose frame syntax is `{ ROWS | RANGE }`. A family
    /// test cannot answer this, because the two dialects are in different families
    /// for a reason that has nothing to do with window frames.
    #[test]
    fn tsql_has_no_groups_frame_and_that_is_not_a_family_question() {
        assert_eq!(
            support(Cap::GroupsFrame, Dialect::Tsql),
            Support::Unsupported
        );
        assert_eq!(
            support(Cap::GroupsFrame, Dialect::Fabric),
            Support::Unsupported
        );
        assert_eq!(
            support(Cap::GroupsFrame, Dialect::Mysql),
            Support::Unsupported
        );
        // And the ones that do have it are not "everything else": DuckDB, PostgreSQL,
        // SQLite and Trino were measured to accept it.
        for d in [
            Dialect::DuckDb,
            Dialect::Postgres,
            Dialect::Sqlite,
            Dialect::Trino,
            Dialect::Ansi,
        ] {
            assert_eq!(support(Cap::GroupsFrame, d), Support::Native, "{d:?}");
        }
    }

    /// The two constructs a target can lack and still mean are `Emulated`, not
    /// `Unsupported`: that is the difference between rewriting and refusing.
    #[test]
    fn the_emulated_capabilities_are_emulated_and_not_refused() {
        for d in [
            Dialect::Mysql,
            Dialect::Doris,
            Dialect::SingleStore,
            Dialect::StarRocks,
        ] {
            assert_eq!(support(Cap::FullJoin, d), Support::Emulated, "{d:?}");
        }
        for d in [
            Dialect::Sqlite,
            Dialect::Mysql,
            Dialect::Doris,
            Dialect::SingleStore,
            Dialect::StarRocks,
        ] {
            assert_eq!(support(Cap::GroupingSets, d), Support::Emulated, "{d:?}");
        }
        // A target that has them keeps them: emulation is a fallback, not a policy.
        assert_eq!(support(Cap::FullJoin, Dialect::Postgres), Support::Native);
        assert_eq!(
            support(Cap::GroupingSets, Dialect::Postgres),
            Support::Native
        );
    }

    /// `emits` is the one place "do we write this out" is decided.
    ///
    /// `Unverified` emits: refusing a construct on a target that may well have it
    /// would be indistinguishable from a real refusal, and the documentation says
    /// which targets are unverified instead.
    #[test]
    fn unverified_emits_and_unsupported_does_not() {
        assert!(Support::Native.emits());
        assert!(Support::Unverified.emits());
        assert!(!Support::Emulated.emits());
        assert!(!Support::Unsupported.emits());
    }

    /// DuckDB 2's lambda spelling is rewritten from the marker the backend
    /// leaves; the scan is quote-aware and balanced, so nested lambdas and a
    /// comma inside the body survive.
    #[test]
    fn duckdb_lambdas_are_rewritten_quote_aware() {
        assert_eq!(
            duckdb_lambdas("SELECT list_transform(xs, CAGARA_LAMBDA(x, (x + 1)))"),
            "SELECT list_transform(xs, lambda x: (x + 1))"
        );
        assert_eq!(
            duckdb_lambdas("CAGARA_LAMBDA(x, coalesce(x, 0))"),
            "lambda x: coalesce(x, 0)"
        );
        assert_eq!(
            duckdb_lambdas("CAGARA_LAMBDA(x, list_transform(ys, CAGARA_LAMBDA(y, (y + x))))"),
            "lambda x: list_transform(ys, lambda y: (y + x))"
        );
        // A user string or identifier is not a marker.
        assert_eq!(
            duckdb_lambdas("SELECT 'CAGARA_LAMBDA(x, 1)', \"CAGARA_LAMBDA\" FROM t"),
            "SELECT 'CAGARA_LAMBDA(x, 1)', \"CAGARA_LAMBDA\" FROM t"
        );
        // Pretty printing may put whitespace between the name and its arguments.
        assert_eq!(
            duckdb_lambdas("CAGARA_LAMBDA\n  (x, (x + 1))"),
            "lambda x: (x + 1)"
        );
    }

    /// The two unnest markers become each target's own clause, quote-aware and
    /// balanced so a comma or a string in the array expression survives.
    #[test]
    fn unnest_markers_become_the_targets_clause() {
        assert_eq!(
            trino_unnest("FROM t CROSS JOIN CAGARA_UNNEST(xs) AS t1"),
            "FROM t CROSS JOIN UNNEST(xs) AS t1(value)"
        );
        assert_eq!(
            trino_unnest("CAGARA_UNNEST(coalesce(xs, ys)) AS t1"),
            "UNNEST(coalesce(xs, ys)) AS t1(value)"
        );
        assert_eq!(
            trino_unnest("SELECT 'CAGARA_UNNEST(xs) AS t1'"),
            "SELECT 'CAGARA_UNNEST(xs) AS t1'"
        );
        assert_eq!(
            clickhouse_unnest("FROM t CROSS JOIN CAGARA_ARRAY_JOIN(xs)"),
            "FROM t ARRAY JOIN xs AS value"
        );
        assert_eq!(
            clickhouse_unnest("CROSS JOIN CAGARA_ARRAY_JOIN(arrayConcat(xs, ys))"),
            "ARRAY JOIN arrayConcat(xs, ys) AS value"
        );
    }

    /// BigQuery's list markers: `[…]`, `IN UNNEST(…)`, the `ARRAY(SELECT …)`
    /// array subquery, and the `IGNORE NULLS` array aggregate that spells a
    /// filtered list.
    #[test]
    fn bigquery_list_markers_become_its_syntax() {
        assert_eq!(bigquery_arrays("CAGARA_BQ_ARRAY(1, 2)"), "[1, 2]");
        assert_eq!(
            bigquery_arrays("CAGARA_BQ_IN_UNNEST(2, xs)"),
            "2 IN UNNEST(xs)"
        );
        assert_eq!(
            bigquery_arrays("CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS(CASE WHEN k > 1 THEN k END)"),
            "ARRAY_AGG(CASE WHEN k > 1 THEN k END IGNORE NULLS)"
        );
        assert_eq!(
            bigquery_arrays("CAGARA_BQ_ARRAY_SUBQUERY((SELECT x + 1 FROM UNNEST(xs) AS x))"),
            "ARRAY(SELECT x + 1 FROM UNNEST(xs) AS x)"
        );
        assert_eq!(
            bigquery_arrays(
                "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS_DISTINCT(CASE WHEN k > 1 THEN k END)"
            ),
            "ARRAY_AGG(DISTINCT CASE WHEN k > 1 THEN k END IGNORE NULLS)"
        );
    }

    /// `QUALIFY` is the one capability whose fallback is a derived table, so the
    /// answer for a target without it is `Emulated` and the lowerer still wraps.
    #[test]
    fn qualify_is_native_on_four_targets_and_emulated_elsewhere() {
        for d in [
            Dialect::DuckDb,
            Dialect::Snowflake,
            Dialect::BigQuery,
            Dialect::Teradata,
        ] {
            assert_eq!(support(Cap::Qualify, d), Support::Native, "{d:?}");
            assert!(supports_qualify(d), "{d:?}");
        }
        for d in [Dialect::Mysql, Dialect::Tsql, Dialect::Sqlite] {
            assert_eq!(support(Cap::Qualify, d), Support::Emulated, "{d:?}");
            // `lower.rs` asks this to decide between `QUALIFY` and a derived table,
            // so `Emulated` has to answer false here.
            assert!(!supports_qualify(d), "{d:?}");
        }
    }

    /// The `RANGE` answer is derived from the `NULLS LAST` answer, not from a
    /// second list that could disagree with it.
    #[test]
    fn range_frames_follow_the_null_ordering() {
        for d in Dialect::all() {
            let expects_second_key = matches!(null_order(*d), Some((_, _, false)));
            let s = support(Cap::RangeFrame, *d);
            if expects_second_key {
                assert_eq!(s, Support::Unsupported, "{d:?} writes a second key");
            } else if null_order(*d).is_some() {
                assert_eq!(s, Support::Native, "{d:?}");
            } else {
                assert_eq!(s, Support::Unverified, "{d:?}");
            }
        }
    }
}
