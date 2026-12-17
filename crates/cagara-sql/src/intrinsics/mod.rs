//! Cagara date and string intrinsics, lowered per dialect.
//!
//! sqlglot-rust 0.13.1 now chooses most target spellings itself: `STRPOS`,
//! `CURRENT_TIMESTAMP`, `EXTRACT` (including ClickHouse's `to*` forms and each
//! target's day/week numbering), date arithmetic, date formatting/truncation,
//! and the type names inside a `CAST` (`SIGNED`, `INTEGER`, `INT64`, `FLOAT64`,
//! `FLOAT`, `DOUBLE PRECISION`), so those no longer live here. What remains is
//! the residue it cannot choose — keeping a date a `date` after arithmetic or
//! truncation (PostgreSQL answers a timestamp, SQLite's `CAST(… AS DATE)` is
//! numeric affinity, and ClickHouse has no `TIMESTAMP` type), T-SQL's civil
//! timestamp (`DATETIME2`, not the `TIMESTAMP` token), the language's format
//! vocabulary, `TRY_CAST` on targets that lack it, a BigQuery `NUMERIC` cast
//! that cannot carry `(p, s)`, and the scalar function names upstream has no
//! row for. `daysBetween` builds the typed `DateDiff`; the intrinsic only casts
//! a string-literal operand to a date.
//! A date function's target type and field are part of its **name**:
//! `CAGARA_ADD_DATE_MONTH(x, n)`. Neither can be an argument — `date` versus
//! `timestamp` is the operand's own type, and a field is not an expression — so
//! they live in the name table, which is checked, rather than in a template
//! string, where a misspelt kind would silently mean `date`. The prelude's date
//! templates are one call each as a result, with no literal in sight.
//!
//! | intrinsic                           | meaning                                   |
//! |-------------------------------------|-------------------------------------------|
//! | `CAGARA_ADD_<KIND>_<UNIT>(x, n)`    | `x` plus `n` units, same type as `x`      |
//! | `CAGARA_TRUNC_<KIND>_<UNIT>(x)`     | start of the unit containing `x` (ISO weeks start Monday) |
//! | `CAGARA_PART_<KIND>_<UNIT>(x)`      | integer field of `x` (`DOW`: 0 = Sunday)  |
//! | `CAGARA_DAYS_BETWEEN(a, b)`         | whole days from date `a` to date `b` (typed `DateDiff`) |
//! | `CAGARA_TO_DATE(x)` / `CAGARA_TO_TIMESTAMP(x)` / `CAGARA_TO_STRING(x)` | casts |
//! | `CAGARA_TO_INT(x)` / `CAGARA_TO_FLOAT(x)` | width-correct casts (64-bit) |
//! | `CAGARA_TO_DECIMAL(p, s, x)`        | exact `DECIMAL(p, s)` cast             |
//! | `CAGARA_TRUNC_INT(x)`              | truncate toward zero, then 64-bit int  |
//! | `CAGARA_TRY_INT(x)` / `CAGARA_TRY_FLOAT(x)` | casts that yield NULL on failure |
//! | `CAGARA_TRY_DATE(x)` / `CAGARA_TRY_TIMESTAMP(x)` / `CAGARA_TRY_DECIMAL(p, s, x)` | try-casts |
//! | `CAGARA_LEFT(s, n)` / `CAGARA_RIGHT(s, n)` | first / last `n` characters        |
//! | `CAGARA_LENGTH(s)`                  | length in characters (trailing spaces count) |
//! | `CAGARA_LIKE(p, s)` / `CAGARA_ILIKE(p, s)` | SQL `LIKE` / case-insensitive `LIKE` |
//! | `CAGARA_IDIV(a, b)` / `CAGARA_MOD(a, b)` | integer division truncated toward zero, and its remainder |
//!
//! `kind` is `DATE` or `TIMESTAMP`. Dialects not named below get the ANSI /
//! Postgres spelling.
//!
//! The lowerings are split by family: `list` (arrays and JSON), `date`
//! (formats and calendar arithmetic), `casts` (decimals and try-casts), `funcs`
//! (scalar function spellings) and `sql` (expression builders).
//! This module keeps the entry points and the name dispatch.

use crate::dialect::{fam, support, Cap, Fam};
use crate::stage::atomic;
use sqlglot_rust::ast::{
    BinaryOperator, Cte, DataType, DateTimeField, Expr, FromClause, JoinClause, JoinType,
    OrderByItem, QuoteStyle, SelectItem, SelectStatement, SetOperationStatement, SetOperationType,
    Statement, TableRef, TableSource, TypedFunction, UnaryOperator,
};
use sqlglot_rust::Dialect;

mod casts;
mod date;
mod funcs;
mod list;
mod sql;

use casts::*;
use date::*;
use funcs::*;
use list::*;
use sql::*;

/// Lower every intrinsic in `e` (bottom-up, so arguments are lowered first).
/// A `CAGARA_*` call that is not a known intrinsic is an error rather than
/// SQL that the target engine would reject.
pub fn lower(e: Expr, to: Dialect) -> Result<Expr, String> {
    crate::stage::try_transform_deep(e, &|e| node(e, to))
}

/// The refusal a template's name earns on `d`, if any.
///
/// The same four checks [`node`] runs before lowering, exposed for the one
/// caller that has only the relation and has to say *where* a refusal came
/// from: the dialect pass reports a message without a span, and a diagnostic at
/// `0:0` sends the reader to the top of the file instead of the stage that
/// asked for the construct.
pub(crate) fn refusal_for(name: &str, d: Dialect) -> Option<String> {
    // A relation's template carries its whole text — `CAGARA_LIST_LENGTH($1)` —
    // while the checks below are keyed by the call's name alone.
    let head = name.split_once('(').map_or(name, |(head, _)| head).trim();
    let upper = head.to_ascii_uppercase();
    list_refusal(&upper, d)
        .or_else(|| json_refusal(&upper, d))
        .or_else(|| decimal_refusal(&upper, d))
        .or_else(|| decimal_cast_refusal(&upper, d))
}

/// Markers created by the lowerer/intrinsics and consumed only by the final
/// text pass. They must pass through intrinsic lowering untouched.
fn is_finalize_marker(upper: &str) -> bool {
    matches!(
        upper,
        "CAGARA_BQ_ARRAY"
            | "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS"
            | "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS_DISTINCT"
            | "CAGARA_BQ_ARRAY_SUBQUERY"
            | "CAGARA_BQ_IN_UNNEST"
            | "CAGARA_ARRAY_SUBQUERY"
            | "CAGARA_LAMBDA"
            | "CAGARA_ANSI_UNNEST"
            | "CAGARA_ANSI_UNNEST_FLAT"
            | "CAGARA_PG_UNNEST_ORD"
            | "CAGARA_ARRAY_JOIN"
            | "CAGARA_LATERAL_VIEW"
            | "CAGARA_VALUES"
    )
}

fn node(e: Expr, to: Dialect) -> Result<Expr, String> {
    let f = fam(to);
    // The lowerer marks each bind parameter with `CAGARA_PARAM_<n>` so the
    // number survives the trip through sqlglot. Resolve it here, at the AST
    // node, rather than by scanning generated SQL text: the same spelling in a
    // user's column name or `sql` template is then ordinary text and cannot be
    // mistaken for a placeholder.
    if let Expr::Parameter(name) = &e {
        if let Some(index) = name
            .strip_prefix("CAGARA_PARAM_")
            .and_then(|digits| digits.parse::<u32>().ok())
        {
            if let Some(placeholder) = crate::dialect::placeholder(to, index) {
                return Ok(Expr::Parameter(placeholder));
            }
        }
        return Ok(e);
    }
    let Expr::Function {
        name,
        args,
        distinct,
        filter,
        over,
        order_by,
        within_group,
    } = e
    else {
        return Ok(e);
    };
    let upper = name.to_ascii_uppercase();
    if !upper.starts_with("CAGARA_") {
        return Ok(Expr::Function {
            name,
            args,
            distinct,
            filter,
            over,
            order_by,
            within_group,
        });
    }
    // A marker that is deliberately left for `dialect::finalize` (a BigQuery
    // array/IGNORE NULLS spelling, a DuckDB lambda, a Trino/ANSI unnest, …) is
    // still a `CAGARA_*` function. Intrinsic lowering can see one a second time
    // after it has already rewritten a subquery that contains it; leaving it
    // untouched keeps that second visit harmless instead of turning the marker
    // into "unknown SQL intrinsic".
    if is_finalize_marker(&upper) {
        return Ok(Expr::Function {
            name,
            args,
            distinct,
            filter,
            over,
            order_by,
            within_group,
        });
    }
    if upper == "CAGARA_EXACT_AVG" {
        let [value, Expr::Number(s)] = args.as_slice() else {
            return Err("decimal avg requires a value and its scale".into());
        };
        let scale = s
            .parse::<u32>()
            .ok()
            .filter(|s| *s <= 38)
            .ok_or("decimal avg requires a scale from 0 to 38")?;
        let aggregate = |name: &str| Expr::Function {
            name: name.into(),
            args: vec![value.clone()],
            distinct,
            filter: filter.clone(),
            over: over.clone(),
            order_by: vec![],
            within_group: false,
        };
        return exact_decimal_avg(to, scale, aggregate("SUM"), aggregate("COUNT")).map(atomic);
    }
    // The four capability refusals live in one place because a second caller
    // needs to ask the same question about a name it has not lowered: the
    // located-error path in `compile_located`, which finds the stage a refusal
    // points at by asking [`refusal_for`]. One implementation means the two can
    // never disagree about which names this target refuses.
    if let Some(msg) = refusal_for(&upper, to) {
        return Err(msg);
    }
    // BigQuery has no `FILTER (WHERE …)`, and a portable `CASE` argument would
    // leave NULLs that `ARRAY_AGG` keeps. `IGNORE NULLS` is exactly the
    // filtered list here: the aggregate's input type is non-null, so the only
    // NULLs the CASE makes are the rows the predicate rejected. sqlglot has no
    // IGNORE NULLS flag, so a marker carries the whole call to `finalize`.
    if upper == "CAGARA_ARRAY_AGG" && to == Dialect::BigQuery {
        if let Some(predicate) = filter.as_ref() {
            if over.is_some() {
                return Err(
                    "`filtered` over `arrayAgg` as a window function is not lowered \
                     for BigQuery; aggregate the rows in an earlier stage"
                        .into(),
                );
            }
            if !order_by.is_empty() {
                return Err(
                    "`arrayAggBy` cannot take `filtered`; the ordered aggregate \
                     rewrites its argument"
                        .into(),
                );
            }
            let [value] = args.as_slice() else {
                return Err(format!(
                    "unknown SQL intrinsic `{upper}` with {} argument(s)",
                    args.len()
                ));
            };
            let case = Expr::Case {
                operand: None,
                when_clauses: vec![((**predicate).clone(), value.clone())],
                else_clause: None,
            };
            let marker = if distinct {
                "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS_DISTINCT"
            } else {
                "CAGARA_BQ_ARRAY_AGG_IGNORE_NULLS"
            };
            return Ok(atomic(func(marker, vec![case])));
        }
    }
    // BigQuery's aggregate `ORDER BY` takes `ASC`/`DESC` but not `NULLS LAST`,
    // and its default is NULLS FIRST ascending — the opposite of the language's
    // promise. An ascending key therefore gains a leading `key IS NULL` key; a
    // descending one already defaults to NULLS LAST, so it only drops the
    // clause. This runs before the target-specific ordered lowering below, so
    // the keys that reach `with_aggregate_modifiers` are BigQuery's spelling.
    let order_by = if upper == "CAGARA_ARRAY_AGG" && to == Dialect::BigQuery && !order_by.is_empty()
    {
        bigquery_ordered_keys(order_by)
    } else {
        order_by
    };
    // `arrayAggBy` carries its keys inside the aggregate call. DuckDB,
    // PostgreSQL, Trino and BigQuery read `ARRAY_AGG(x ORDER BY k)`. Spark's
    // `collect_list` does not, so the rows are collected as structs and
    // `array_sort` with a comparator does the ordering; ClickHouse's
    // `groupArray` has no comparator form and takes a separate key sort.
    if upper == "CAGARA_ARRAY_AGG" && !order_by.is_empty() {
        match to {
            Dialect::Spark | Dialect::Databricks => {
                if distinct || filter.is_some() {
                    return Err("`arrayAggBy` cannot take `filtered` or `distinctAgg`; \
                                the ordered aggregate rewrites its argument"
                        .into());
                }
                let [value] = args.as_slice() else {
                    return Err(format!(
                        "unknown SQL intrinsic `{upper}` with {} argument(s)",
                        args.len()
                    ));
                };
                return Ok(atomic(spark_ordered_array(value, &order_by)));
            }
            Dialect::ClickHouse => {
                if distinct || filter.is_some() {
                    return Err("`arrayAggBy` cannot take `filtered` or `distinctAgg`; \
                                the ordered aggregate rewrites its argument"
                        .into());
                }
                let [value] = args.as_slice() else {
                    return Err(format!(
                        "unknown SQL intrinsic `{upper}` with {} argument(s)",
                        args.len()
                    ));
                };
                return Ok(atomic(clickhouse_ordered_array(value, &order_by)));
            }
            _ => {}
        }
    }
    // A format conversion takes a *format string*, which the language writes in
    // one vocabulary and each target spells in its own; that translation is
    // fallible (an unsupported specifier, a format that is not a literal, a
    // target with no parser), so it runs before the infallible table below.
    if matches!(
        upper.as_str(),
        "CAGARA_PARSE_DATE"
            | "CAGARA_PARSE_TIMESTAMP"
            | "CAGARA_FORMAT_DATE"
            | "CAGARA_FORMAT_TIMESTAMP"
    ) {
        return parse_or_format(&upper, &args, f).map(atomic);
    }
    let lowered = if over.is_none() {
        intrinsic(&upper, &args, f, to)
    } else if upper == "CAGARA_ARRAY_AGG" {
        // `arrayAgg` is the one intrinsic that is an aggregate, so `over spec
        // (arrayAgg .x)` is a windowed aggregate like `sum`. The target's
        // function name is chosen by `intrinsic`; put the window back on the
        // call it builds instead of refusing a construct the checker accepted.
        match intrinsic(&upper, &args, f, to) {
            Some(Expr::Function {
                name,
                args,
                distinct,
                filter,
                order_by,
                within_group,
                over: _,
            }) => Some(Expr::Function {
                name,
                args,
                distinct,
                filter,
                over,
                order_by,
                within_group,
            }),
            Some(_) => {
                return Err(format!(
                    "the SQL intrinsic `{upper}` cannot be used as a window function"
                ))
            }
            None => None,
        }
    } else {
        // An intrinsic is a scalar date/string function; a windowed call is a
        // different mistake from an unknown name or a wrong arity, so it gets
        // its own message rather than "unknown ... with N argument(s)".
        return Err(format!(
            "the SQL intrinsic `{upper}` cannot be used as a window function"
        ));
    };
    match lowered {
        // Non-atomic results are parenthesized so they keep precedence
        // inside whatever template they were substituted into.
        //
        // `distinct` and `filter` are re-attached because `intrinsic` builds a
        // fresh call from the argument vector and has no room to carry them —
        // which is how `filtered p (arrayAgg .x)` used to emit a plain
        // `ARRAY_AGG(x)`: the predicate reached this function attached to the
        // call, and the rebuilt call dropped it. Only an aggregate can carry
        // either, so an intrinsic without one cannot reach here with them set.
        Some(out) => {
            // Spark's `collect_list` has no DISTINCT form; `collect_set` is the
            // same unique list, and `distinctAgg` promises no order anyway.
            let mut distinct = distinct;
            let out = if distinct && matches!(to, Dialect::Spark | Dialect::Databricks) {
                match out {
                    Expr::Function {
                        name,
                        args,
                        distinct: existing,
                        filter,
                        over,
                        order_by,
                        within_group,
                    } if name.eq_ignore_ascii_case("collect_list") => {
                        distinct = false;
                        Expr::Function {
                            name: "collect_set".into(),
                            args,
                            distinct: existing,
                            filter,
                            over,
                            order_by,
                            within_group,
                        }
                    }
                    other => other,
                }
            } else {
                out
            };
            Ok(atomic(with_aggregate_modifiers(
                out, distinct, filter, order_by,
            )))
        }
        None => Err(match refusal(&upper) {
            // A known intrinsic this target cannot express. The message names the
            // function the *reader* wrote and says what the target lacks — the
            // difference between "the compiler has a gap" and "this engine has no
            // such function" is the whole point of refusing rather than guessing.
            Some(why) => why,
            None => format!(
                "unknown SQL intrinsic `{upper}` with {} argument(s)",
                args.len()
            ),
        }),
    }
}

/// Put `DISTINCT` and a `FILTER` back on a call that `intrinsic` rebuilt.
///
/// The intrinsic table answers "what does this function spell on this target",
/// and its answer is a whole `Function` node — so the two aggregate modifiers the
/// language carries on the *call* have to be moved onto the rebuilt one. A
/// non-function result (an array literal, a cast, a `CASE`) has nowhere to put
/// them; that is a bug in the table rather than in the program, so it is left
/// alone rather than silently losing the modifier again.
fn with_aggregate_modifiers(
    e: Expr,
    distinct: bool,
    filter: Option<Box<Expr>>,
    order_by: Vec<OrderByItem>,
) -> Expr {
    if !distinct && filter.is_none() && order_by.is_empty() {
        return e;
    }
    match e {
        Expr::Function {
            name,
            args,
            distinct: existing_distinct,
            filter: existing_filter,
            over,
            order_by: existing_order,
            within_group,
        } => Expr::Function {
            name,
            args,
            distinct: distinct || existing_distinct,
            filter: filter.or(existing_filter),
            over,
            // An ordered aggregate's keys (`arrayAggBy`) travel the same way the
            // modifiers do, and were dropped the same way: the rebuilt call is
            // made from the argument vector, which has no room for them.
            order_by: if order_by.is_empty() {
                existing_order
            } else {
                order_by
            },
            within_group,
        },
        other => other,
    }
}

/// Why a *known* intrinsic cannot be lowered on this target, when that is the reason.
///
/// `None` from [`intrinsic`] means either "no such intrinsic" or "this target cannot
/// express it", and those are different messages. This is where the second one is
/// answered.
///
/// **It currently refuses nothing.** `random`, `reverse`, `listAt`, `lpad`/`rpad` and
/// the whole `format*`/`parse*` family used to be listed here, each because SQLite (or
/// PostgreSQL's codegen) could not spell it directly — and each turned out to have a
/// spelling after all: a mask and a scale, a recursive CTE, a parenthesised subscript, a
/// `ZEROBLOB`, a per-field `strftime`. Refusing made the language's surface depend on
/// `--dialect`, which is the one thing the prelude exists to prevent, so the emulations
/// are the answer and this function is the hook for the next intrinsic that genuinely
/// has none.
fn refusal(name: &str) -> Option<String> {
    let _ = name;
    None
}

/// The refusal for `unnest`, which is a relational node rather than a template:
/// the lowerer emits its SQL directly, so it asks here for the wording.
pub(crate) fn unnest_refusal(d: Dialect) -> Option<String> {
    // Every target that has a list now has an unnest lowering: the ANSI LATERAL
    // subquery, Trino's `CROSS JOIN UNNEST`, ClickHouse's `ARRAY JOIN`, or
    // Spark's `LATERAL VIEW`. A target without the type is refused here with the
    // same message as the rest of the list vocabulary.
    list_refusal("CAGARA_UNNEST", d)
}

fn intrinsic(name: &str, a: &[Expr], f: Fam, to: Dialect) -> Option<Expr> {
    // A precision or scale has to be a literal: the type it builds is part of
    // the statement's syntax, so it cannot be an expression the backend is
    // still computing.
    let num = |i: usize| match a.get(i) {
        Some(Expr::Number(v)) => v.parse::<u32>().ok(),
        _ => None,
    };
    // `CAGARA_ADD_<KIND>_<UNIT>`, and the same shape for `TRUNC`/`PART`: the
    // target type and the date field are part of the intrinsic's **name**, not
    // arguments. Neither is expressible as a value — `date` versus `timestamp` is
    // the operand's own type, and a field name is not an expression — so they
    // belong in the checked name table rather than in a template string, where a
    // typo silently meant `date` (`ts` below read any string other than
    // `TIMESTAMP` that way) and where the template carried a literal the language
    // could not see.
    //
    // The prelude's date functions are one call each as a result:
    // `CAGARA_ADD_DATE_DAY($2, $1)`, and so on.
    if let Some((kind, unit, arity)) = date_intrinsic(name) {
        if a.len() != arity {
            return None;
        }
        let ts = match kind {
            "DATE" => false,
            "TIMESTAMP" => true,
            _ => return None,
        };
        return Some(match unit_prefix(name) {
            "ADD" => add(ts, unit, date_arg(a[0].clone(), f), a[1].clone(), f, to)?,
            "TRUNC" => trunc(ts, unit, date_arg(a[0].clone(), f), f, to)?,
            _ => part(ts, unit, a[0].clone(), f)?,
        });
    }
    Some(match (name, a.len()) {
        ("CAGARA_DAYS_BETWEEN", 2) => {
            days_between(diff_arg(a[0].clone(), f), diff_arg(a[1].clone(), f))
        }
        ("CAGARA_TO_DATE", 1) => match f {
            Fam::Sqlite => func("DATE", vec![a[0].clone()]),
            _ => cast(a[0].clone(), DataType::Date),
        },
        ("CAGARA_TO_TIMESTAMP", 1) => match f {
            Fam::Sqlite => func("DATETIME", vec![a[0].clone()]),
            Fam::Mysql => cast(a[0].clone(), DataType::DateTime),
            // ClickHouse's timestamp type is `DateTime`; passing the ANSI
            // `TIMESTAMP` through makes sqlglot write a typed literal
            // (`TIMESTAMP '…'`), which ClickHouse does not parse.
            _ if to == Dialect::ClickHouse => cast(a[0].clone(), DataType::DateTime),
            _ => cast(a[0].clone(), timestamp(f)),
        },
        ("CAGARA_TO_STRING", 1) => match f {
            // MySQL's CAST accepts CHAR, not TEXT / VARCHAR.
            Fam::Mysql => cast(a[0].clone(), DataType::Char(None)),
            Fam::Trino => cast(a[0].clone(), DataType::Varchar(None)),
            Fam::Spark => cast(a[0].clone(), DataType::String),
            _ => cast(a[0].clone(), DataType::Text),
        },
        // `CAGARA_TO_DECIMAL(x, precision, scale)`. The precision and scale
        // are separate arguments rather than being written into the type in
        // the template: `CAST(x AS DECIMAL($1, $2))` cannot be parsed, because
        // the template is re-read after substitution and a type's precision is
        // syntax, not an expression.
        //
        // The language's type for it is `decimal p s` (the parameters come from
        // the two literals the call is written with).
        ("CAGARA_TO_DECIMAL", 3) => cast(
            a[0].clone(),
            DataType::Decimal {
                precision: num(1),
                scale: num(2),
            },
        ),
        // Widths follow the language: `int` is 64-bit, so the cast is to a
        // 64-bit integer rather than the 32-bit `INT` PostgreSQL, MySQL, DuckDB
        // and T-SQL would otherwise produce. `float` is an IEEE double. The
        // *names* are sqlglot's now (`SIGNED`, `INTEGER`, `INT64`, `FLOAT`,
        // `REAL`, `FLOAT64`, `BINARY_DOUBLE`, `DOUBLE PRECISION`); only Cagara's
        // own `ansi` keeps its `DOUBLE PRECISION` word here.
        ("CAGARA_TO_INT", 1) => cast(a[0].clone(), DataType::BigInt),
        ("CAGARA_TRUNC_INT", 1) => trunc_int(a[0].clone(), f),
        // `LOG10` is the spelling on DuckDB, SQLite, MariaDB, Trino and Snowflake;
        // these targets name it otherwise, and one has no base-10 logarithm at all.
        // `LOG(base, x)` is `numeric`-only on PostgreSQL: `log(numeric, double
        // precision)` and `log(double precision, double precision)` both do not exist,
        // so a `float` argument is a runtime error rather than a coercion. Both sides
        // are cast there; the other targets take the float form.
        ("CAGARA_LOGBASE", 2) => {
            let numeric = |e: Expr| {
                cast(
                    e,
                    DataType::Decimal {
                        precision: None,
                        scale: None,
                    },
                )
            };
            // The signature is `logBase base x`, so the template's arguments are
            // `(base, value)`. T-SQL's and BigQuery's two-argument `LOG` is
            // value-first; every other target here is base-first. Emitting the
            // template order everywhere made `logBase 2.0 8.0` answer
            // `LOG(2.0, 8.0)` on SQL Server, which is log base 8 of 2 (0.333).
            // ClickHouse has one-argument `log` only, so the ratio of natural
            // logarithms is the two-argument answer there.
            if to == Dialect::ClickHouse {
                bin(
                    func("LN", vec![atomic(a[1].clone())]),
                    BinaryOperator::Divide,
                    func("LN", vec![atomic(a[0].clone())]),
                )
            } else if matches!(f, Fam::Tsql | Fam::BigQuery) {
                func("LOG", vec![a[1].clone(), a[0].clone()])
            } else if matches!(to, Dialect::Postgres | Dialect::Redshift) {
                func("LOG", vec![numeric(a[0].clone()), numeric(a[1].clone())])
            } else {
                func("LOG", vec![a[0].clone(), a[1].clone()])
            }
        }
        ("CAGARA_LN", 1) => match f {
            // SQL Server's one-argument `LOG` is the natural logarithm.
            Fam::Tsql => func("LOG", vec![a[0].clone()]),
            _ => func("LN", vec![a[0].clone()]),
        },
        ("CAGARA_LOG10", 1) => log10(a[0].clone(), f)?,
        ("CAGARA_LOG2", 1) => log2(a[0].clone(), f)?,
        ("CAGARA_RANDOM", 0) => random(to)?,
        ("CAGARA_ASCII", 1) => match f {
            // The name differs and the *answer* is the same: the code point of the
            // first character. SQLite and Trino call it `UNICODE`/`CODEPOINT`, which
            // is the more honest name — `ASCII` implies a byte, and the function
            // returns a code point.
            Fam::Sqlite => case(
                bin(func("LENGTH", a.to_vec()), BinaryOperator::Eq, n("0")),
                n("0"),
                func("UNICODE", a.to_vec()),
            ),
            // Trino's `codepoint` is declared `codepoint(varchar(1))` and its type
            // check runs before any constant folding — measured: `codepoint(substr(s,
            // 1, 1))` is rejected as `varchar`, not as `varchar(1)`. The cast is what
            // says the length, and without it there is no spelling of this function on
            // Trino at all.
            Fam::Trino => case(
                bin(func("LENGTH", a.to_vec()), BinaryOperator::Eq, n("0")),
                n("0"),
                func(
                    "CODEPOINT",
                    vec![cast(
                        func("SUBSTR", vec![a[0].clone(), n("1"), n("1")]),
                        DataType::UserDefined("VARCHAR(1)".into()),
                    )],
                ),
            ),
            _ => func("ASCII", vec![a[0].clone()]),
        },
        ("CAGARA_CHR", 1) => match f {
            // `CHAR` is the code-point-to-character function on SQLite, T-SQL and
            // ClickHouse; SQL Server has no `CHR` ("not a recognized built-in
            // function name") and ClickHouse says `Maybe you meant: ['char']`.
            Fam::Sqlite | Fam::Tsql => func("CHAR", vec![a[0].clone()]),
            _ if to == Dialect::ClickHouse => func("char", vec![a[0].clone()]),
            _ => func("CHR", vec![a[0].clone()]),
        },
        // The prelude's template already puts the string first (`CAGARA_REPEAT($2, $1)`,
        // because the language's `repeat` takes the count first like every stage), so
        // the intrinsic receives `(s, n)` — the order every target wants.
        ("CAGARA_REPEAT", 2) => repeat(a[0].clone(), a[1].clone(), f)?,
        ("CAGARA_REVERSE", 1) => reverse(a[0].clone(), f)?,
        ("CAGARA_TO_FLOAT", 1) => cast(a[0].clone(), float_type(to)),
        // `ROUND(x, d)` is a `numeric` function on PostgreSQL: there is no
        // `round(double precision, integer)`, so a `float` argument is a runtime error
        // (`function round(double precision, integer) does not exist`) rather than
        // something the server coerces. Every other target takes the float form, and
        // rounding through `numeric` is what the others compute anyway.
        ("CAGARA_ROUND", 2) => {
            if matches!(to, Dialect::Postgres | Dialect::Redshift) {
                func(
                    "ROUND",
                    vec![
                        cast(
                            a[0].clone(),
                            DataType::Decimal {
                                precision: None,
                                scale: None,
                            },
                        ),
                        a[1].clone(),
                    ],
                )
            } else {
                func("ROUND", vec![a[0].clone(), a[1].clone()])
            }
        }
        // A template cannot be used for these: it would spell `TRY_CAST` on every
        // target, and the two that have no such function use `CAST` semantics that
        // differ from each other (SQLite answers `0` for `'abc'`, PostgreSQL raises).
        // Building the node here is what lets `try_cast_for` decide per target.
        ("CAGARA_TRY_INT", 1) => try_cast_for(a[0].clone(), DataType::BigInt, f),
        ("CAGARA_TRY_FLOAT", 1) => try_cast_for(a[0].clone(), float_type(to), f),
        ("CAGARA_TRY_DATE", 1) => try_cast_for(a[0].clone(), DataType::Date, f),
        ("CAGARA_TRY_TIMESTAMP", 1) => try_cast_for(a[0].clone(), timestamp(f), f),
        ("CAGARA_TRY_DECIMAL", 3) => try_cast(
            a[0].clone(),
            DataType::Decimal {
                precision: num(1),
                scale: num(2),
            },
        ),
        // `LEFT(s, n)` is the first `n` characters, and a *negative* `n` drops that
        // many from the end (`LEFT('abcde', -1)` is `'abcd'`). SQLite has no `LEFT`,
        // and `SUBSTR(s, 1, n)` reads a negative length as "up to n before the end",
        // which is `''` — so the emulation answered a different question for every
        // negative `n` while looking correct for the positive ones. The `n < 0` arm
        // below is what `LEFT` means; `LENGTH(s) + n` is the prefix that remains.
        ("CAGARA_LEFT", 2) => match f {
            Fam::Sqlite => {
                let (x, k) = (a[0].clone(), a[1].clone());
                let positive = func("SUBSTR", vec![x.clone(), n("1"), k.clone()]);
                let negative = func(
                    "SUBSTR",
                    vec![
                        x.clone(),
                        n("1"),
                        bin(func("LENGTH", vec![x]), BinaryOperator::Plus, k.clone()),
                    ],
                );
                case(bin(k, BinaryOperator::Lt, n("0")), negative, positive)
            }
            Fam::Trino => func("SUBSTR", vec![a[0].clone(), n("1"), a[1].clone()]),
            _ => func("LEFT", a.to_vec()),
        },
        ("CAGARA_RIGHT", 2) => match f {
            // `RIGHT(s, n)` is the last `n` characters, and a negative `n` drops that
            // many from the *front* (`RIGHT('abcde', -1)` is `'bcde'`). Both arms are
            // needed: `SUBSTR(s, -n, n)` is the positive case, and for `n < 0` the
            // remaining tail starts at `1 - n` (`SUBSTR(s, 2)` for `n = -1`). The old
            // guard turned every `n <= 0` into `''`, which is `RIGHT`'s answer only
            // at zero.
            Fam::Sqlite => {
                let (x, k) = (a[0].clone(), a[1].clone());
                let positive = func("SUBSTR", vec![x.clone(), neg(k.clone()), k.clone()]);
                let negative = func(
                    "SUBSTR",
                    vec![x.clone(), bin(n("1"), BinaryOperator::Minus, k.clone())],
                );
                case(bin(k.clone(), BinaryOperator::Lt, n("0")), negative, {
                    case(bin(k, BinaryOperator::Eq, n("0")), s(""), positive)
                })
            }
            // No RIGHT: start n characters from the end (past it for n <= 0).
            Fam::Trino => {
                let (x, k) = (a[0].clone(), a[1].clone());
                let from = bin(
                    bin(
                        func("LENGTH", vec![x.clone()]),
                        BinaryOperator::Minus,
                        atomic(k),
                    ),
                    BinaryOperator::Plus,
                    n("1"),
                );
                func("SUBSTR", vec![x, func("GREATEST", vec![from, n("1")])])
            }
            _ => func("RIGHT", a.to_vec()),
        },
        // sqlglot spells LENGTH as LEN for BigQuery (which has no LEN); MySQL's
        // LENGTH counts bytes; T-SQL's LEN ignores trailing spaces, so it
        // measures `s + 'x'` instead.
        ("CAGARA_LENGTH", 1) => match f {
            Fam::Mysql => func("CHAR_LENGTH", a.to_vec()),
            Fam::Tsql => {
                let padded = bin(atomic(a[0].clone()), BinaryOperator::Plus, s("x"));
                atomic(bin(
                    func("LEN", vec![padded]),
                    BinaryOperator::Minus,
                    n("1"),
                ))
            }
            _ => func("LENGTH", a.to_vec()),
        },
        // `LPAD`/`RPAD` are the same call everywhere they exist; they are named here
        // only so that `refusal` can identify them and refuse on SQLite. Emitting
        // `LPAD(...)` there produced `no such function: LPAD` from the engine at run
        // time, which is a worse error than the compiler's own.
        // `None` for SQLite hands the question to `refusal`, which names the function
        // and the target. Emitting the call there produced `no such function: LPAD`
        // from the engine at run time instead.
        ("CAGARA_LPAD", 3) => pad("LPAD", a, f),
        ("CAGARA_RPAD", 3) => pad("RPAD", a, f),
        // SQLite's `LIKE` is case-insensitive for ASCII unless the connection was
        // opened with `PRAGMA case_sensitive_like = ON`, so emitting it there makes
        // `like` quietly mean `ilike` — the same program returns different rows on
        // SQLite than on every other target, which is the thing the prelude is
        // supposed to prevent. `GLOB` is the case-sensitive matcher SQLite does have,
        // and a `LIKE` pattern maps onto it exactly once the metacharacters are
        // translated: `%` -> `*`, `_` -> `?`, and a literal `*`, `?` or `[` in the
        // pattern escaped so it stays literal. The escape order matters — `[` first,
        // because the escapes themselves introduce `[`, and `*`/`?` before `%`/`_`
        // are widened into them.
        ("CAGARA_LIKE", 2) => match f {
            Fam::Sqlite => glob(a[1].clone(), a[0].clone()),
            _ => like(a[1].clone(), a[0].clone(), false),
        },
        // `ILIKE` is `LIKE` with both sides folded. No SQLite spelling of `LOWER`
        // is case-insensitive beyond ASCII, so neither is `ilike` there; that limit
        // is shared with `upper`/`lower` and stated in `docs/SQL-DIALECTS.md`.
        ("CAGARA_ILIKE", 2) => match f {
            Fam::Sqlite => like(
                func("LOWER", vec![a[1].clone()]),
                func("LOWER", vec![a[0].clone()]),
                false,
            ),
            _ => like(a[1].clone(), a[0].clone(), true),
        },
        ("CAGARA_IDIV", 2) => idiv(a[0].clone(), a[1].clone(), f, to),
        ("CAGARA_MOD", 2) => {
            let b = guarded_divisor(a[1].clone(), f);
            // Oracle has no `%` operator: the remainder is the MOD function.
            // NULLIF keeps the language's "zero divisor is NULL" rule (Oracle
            // MOD by NULL is NULL; MOD by 0 would return the dividend).
            if to == Dialect::Oracle || f == Fam::BigQuery {
                func("MOD", vec![a[0].clone(), b])
            } else {
                bin(atomic(a[0].clone()), BinaryOperator::Modulo, atomic(b))
            }
        }
        // ── arrays ─────────────────────────────────────────────────────
        //
        // `list` is a value type, and these three are its syntax: a literal,
        // an aggregate that builds one, and concatenation. PostgreSQL and
        // DuckDB have arrays; the dialects that do not refuse the query here
        // rather than emit SQL their engine would reject.
        // PostgreSQL spells a list literal `ARRAY[…]`; DuckDB spells it
        // `list_value(…)`, which is the same value and does not depend on
        // `ARRAY[…]` being accepted there.
        ("CAGARA_LIST", _) => match (f, to) {
            (Fam::Duck, _) => func("list_value", a.to_vec()),
            (Fam::Spark, _) => func("array", a.to_vec()),
            (Fam::Ansi, Dialect::ClickHouse) => func("array", a.to_vec()),
            // BigQuery's literal is `[…]`; sqlglot writes `ARRAY[…]` for every
            // target. The marker keeps the bracket conversion out of the
            // generator and lets `finalize` do it quote-aware.
            (Fam::BigQuery, _) => func("CAGARA_BQ_ARRAY", a.to_vec()),
            _ => Expr::ArrayLiteral(a.to_vec()),
        },
        ("CAGARA_ARRAY_AGG", 1) => match (f, to) {
            (Fam::Duck, _) => func("list", a.to_vec()),
            (_, Dialect::ClickHouse) => func("groupArray", a.to_vec()),
            (Fam::Spark, _) => func("collect_list", a.to_vec()),
            _ => func("ARRAY_AGG", a.to_vec()),
        },
        ("CAGARA_LIST_LENGTH", 1) => match (f, to) {
            (Fam::Duck, _) => func("LENGTH", a.to_vec()),
            (_, Dialect::ClickHouse) => func("length", a.to_vec()),
            (Fam::Spark, _) => func("size", a.to_vec()),
            (Fam::BigQuery, _) => func("ARRAY_LENGTH", a.to_vec()),
            _ => func("cardinality", a.to_vec()),
        },
        ("CAGARA_LIST_AT", 2) => match (f, to) {
            // DuckDB has `list_extract(xs, i)`, which is 1-based and NULL when the
            // list is shorter — measured. That is exactly what `maybe a` promises, so
            // no guard is needed.
            (Fam::Duck, _) => func("list_extract", vec![a[0].clone(), a[1].clone()]),
            // Trino has no subscript spelling; `element_at(array, index)` is the
            // 1-based accessor and answers NULL past the end, which is exactly
            // the `maybe a` the signature promises. Spark spells it the same way.
            (Fam::Trino | Fam::Spark, _) => func("element_at", vec![a[0].clone(), a[1].clone()]),
            // ClickHouse returns the element type's default past the end, not
            // NULL, so the access is guarded. `if` still evaluates the access
            // (it is a function, not a form), but an out-of-range subscript is
            // the default rather than an error, and the guard chooses NULL.
            (Fam::Ansi, Dialect::ClickHouse) => {
                let xs = a[0].clone();
                let i = a[1].clone();
                let inside = bin(
                    bin(i.clone(), BinaryOperator::GtEq, n("1")),
                    BinaryOperator::And,
                    bin(
                        i.clone(),
                        BinaryOperator::LtEq,
                        func("length", vec![xs.clone()]),
                    ),
                );
                func(
                    "if",
                    vec![inside, func("arrayElement", vec![xs, i]), Expr::Null],
                )
            }
            // BigQuery subscripts count from 0 and an out-of-range one is an
            // error unless it is `SAFE_OFFSET`; the language counts from 1 and
            // promises NULL, so the index is shifted and made safe.
            (Fam::BigQuery, _) => Expr::ArrayIndex {
                expr: Box::new(atomic(a[0].clone())),
                index: Box::new(func(
                    "SAFE_OFFSET",
                    vec![bin(atomic(a[1].clone()), BinaryOperator::Minus, n("1"))],
                )),
            },
            // The standard says `array_agg(id)[2]` — a subscript applies to the whole
            // expression — and most targets read it that way. PostgreSQL and Redshift
            // do not: there `ARRAY_AGG(id)[2]` is `syntax error at or near "["`, and
            // the aggregate has to be parenthesised first, `(ARRAY_AGG(id))[2]`.
            // `Expr::Nested` is that parenthesis. Measured on PGlite: the wrapped form
            // answers `20`, and the unwrapped one does not parse.
            //
            // The wrap is per *dialect*, not per family: `fam` folds ANSI, PostgreSQL,
            // Oracle, Redshift and Snowflake into `Fam::Ansi`, and only two of those
            // need a parenthesis the other three do not. Writing one everywhere is
            // harmless but redundant SQL, so the two that need it are named.
            (Fam::Ansi, _) => {
                let needs_parens = matches!(to, Dialect::Postgres | Dialect::Redshift);
                let subject = atomic(a[0].clone());
                Expr::ArrayIndex {
                    expr: Box::new(if needs_parens {
                        Expr::Nested(Box::new(subject))
                    } else {
                        subject
                    }),
                    index: Box::new(atomic(a[1].clone())),
                }
            }
            // A target with no array type never reaches here: `list_refusal` refuses
            // the whole query first, with a message naming what needs an array. The
            // arm is exhaustive rather than a catch-all that could silently emit
            // `list_extract` for MySQL.
            (Fam::Mysql | Fam::Sqlite | Fam::Tsql | Fam::Snowflake, _) => return None,
        },
        ("CAGARA_LIST_CONTAINS", 2) => match (f, to) {
            (Fam::Duck, _) => func("list_contains", a.to_vec()),
            (_, Dialect::ClickHouse) => func("has", a.to_vec()),
            (Fam::Spark, _) => func("array_contains", a.to_vec()),
            (Fam::Trino, _) => func("contains", a.to_vec()),
            // BigQuery has no `contains(array, value)`; membership is
            // `value IN UNNEST(array)`. sqlglot has no node for that form, so
            // the marker is rewritten in `finalize`.
            (Fam::BigQuery, _) => func("CAGARA_BQ_IN_UNNEST", vec![a[1].clone(), a[0].clone()]),
            // `x = ANY(list)` is the standard spelling; it is a comparison
            // rather than a function call, so it is built as one.
            _ => Expr::AnyOp {
                expr: Box::new(a[1].clone()),
                op: BinaryOperator::Eq,
                right: Box::new(a[0].clone()),
            },
        },
        ("CAGARA_LIST_CONCAT", 2) => match (f, to) {
            (Fam::Duck, _) => func("list_concat", a.to_vec()),
            (_, Dialect::ClickHouse) => func("arrayConcat", a.to_vec()),
            (Fam::Spark | Fam::Trino, _) => func("concat", a.to_vec()),
            (Fam::BigQuery, _) => func("ARRAY_CONCAT", a.to_vec()),
            _ => Expr::BinaryOp {
                left: Box::new(a[0].clone()),
                op: BinaryOperator::Concat,
                right: Box::new(a[1].clone()),
            },
        },
        ("CAGARA_LIST_FLATMAP", 4) => {
            let (Expr::StringLiteral(param), Expr::StringLiteral(index)) = (&a[2], &a[3]) else {
                return None;
            };
            list_flatmap(
                f,
                to,
                a[0].clone(),
                a[1].clone(),
                param.clone(),
                index.clone(),
            )?
        }
        ("CAGARA_LIST_TO_JSON", 1) => list_to_json(to, a[0].clone())?,
        ("CAGARA_JSON_TO_LIST", 1) => json_to_list(to, a[0].clone())?,
        ("CAGARA_LIST_MAP" | "CAGARA_LIST_FILTER", 4) => {
            let (Expr::StringLiteral(param), Expr::StringLiteral(index)) = (&a[2], &a[3]) else {
                return None;
            };
            let filter = name == "CAGARA_LIST_FILTER";
            list_lambda(
                f,
                to,
                a[0].clone(),
                a[1].clone(),
                param.clone(),
                index.clone(),
                filter,
            )?
        }
        _ => return None,
    })
}
