//! Decimal arithmetic, casts and try-casts: exact averages, target refusals, and the numeric type
//! spellings that differ per target.

use super::*;

/// Test divisibility *before* producing a fixed-scale quotient. SUM and COUNT
/// have identical DISTINCT/FILTER/OVER clauses. NULLIF also protects an empty
/// window frame. Neither implementation divides using a floating-point type.
pub(super) fn exact_decimal_avg(
    to: Dialect,
    scale: u32,
    sum: Expr,
    count: Expr,
) -> Result<Expr, String> {
    use BinaryOperator::{Eq, Multiply};
    if support(Cap::ExactDecimalAvg, to) == crate::dialect::Support::Unsupported {
        return Err("exact decimal avg is implemented for PostgreSQL and DuckDB only; convert the input to float first if approximation is intended".into());
    }
    // SUM and COUNT must see the same sample, including FILTER and OVER keys.
    let sum = crate::stage::try_transform_deep(sum, &|e| match &e {
        Expr::Function { name, .. }
            if name.eq_ignore_ascii_case("random") || name.eq_ignore_ascii_case("rand") =>
        {
            Err("project random into a column before using it in an exact decimal avg".into())
        }
        _ => Ok(e),
    })?;
    let decimal = |s| DataType::Decimal {
        precision: Some(38),
        scale: Some(s),
    };
    let unit = if scale == 0 {
        "1".into()
    } else {
        format!("0.{}1", "0".repeat(scale as usize - 1))
    };
    let unit = cast(s(&unit), decimal(scale));
    let divisor = func("NULLIF", vec![count.clone(), n("0")]);
    let step = bin(divisor.clone(), Multiply, unit.clone());
    let remainder = func("MOD", vec![sum.clone(), step]);
    let quotient = if to == Dialect::DuckDb {
        // Decimal `/` returns DOUBLE. Read the fixed-scale sum as integer
        // minor units without multiplying a 38-digit value by 10^scale.
        let text = cast(cast(sum.clone(), decimal(scale)), DataType::Varchar(None));
        let digits = func("REPLACE", vec![text, s("."), s("")]);
        let units = cast(
            digits,
            DataType::Dialect {
                kind: sqlglot_rust::ast::DataTypeKind::Int128,
                sql: "HUGEINT".into(),
            },
        );
        cast(func("DIVIDE", vec![units, divisor]), decimal(0))
    } else {
        // PostgreSQL NUMERIC can hold the scaled numerator without a 38-digit cap.
        let factor = n(&format!("1{}", "0".repeat(scale as usize)));
        func("DIV", vec![bin(sum.clone(), Multiply, factor), divisor])
    };
    // The invalid cast depends on the group; a constant error could fail at
    // planning time even for exact or empty groups.
    let inexact = cast(
        func("CONCAT", vec![s("inexact decimal avg: "), sum]),
        decimal(scale),
    );
    Ok(cast(
        Expr::Case {
            operand: None,
            when_clauses: vec![
                (bin(count, Eq, n("0")), Expr::Null),
                (bin(remainder, Eq, n("0")), bin(quotient, Multiply, unit)),
            ],
            else_clause: Some(Box::new(inexact)),
        },
        decimal(scale),
    ))
}

/// The dialects that can hold an exact decimal.
///
/// SQLite's `NUMERIC` affinity stores what it is given as INTEGER or REAL, so a
/// value cast to `DECIMAL(10, 2)` there is a binary float wearing the type's
/// name — the one thing this type exists to prevent. Refusing is the honest
/// answer, the same way `list` and `try*` are refused.
pub(super) fn has_decimal(d: Dialect) -> bool {
    support(Cap::ExactDecimal, d).emits()
}

/// The refusal for a decimal cast on a dialect that cannot hold one.
pub(super) fn decimal_refusal(name: &str, d: Dialect) -> Option<String> {
    let what = match name {
        "CAGARA_TO_DECIMAL" => "`toDecimal`",
        "CAGARA_TRY_DECIMAL" => "`tryDecimal`",
        _ => return None,
    };
    (!has_decimal(d)).then(|| {
        format!(
            "{what} needs an exact decimal type, and this dialect has none: SQLite's \
             NUMERIC affinity stores the value as REAL or INTEGER, so the precision \
             would be lost silently. Use `toFloat` if a binary float is what the value \
             is, and PostgreSQL, DuckDB, MySQL, Trino, Spark, BigQuery, Snowflake or \
             T-SQL for money"
        )
    })
}

/// The refusal for a decimal cast on a target whose `CAST` cannot carry a
/// precision.
///
/// BigQuery's decimal type is `NUMERIC`, fixed at 38 significant digits with 9
/// after the point. A `CAST` target there is the bare name — `CAST(x AS
/// NUMERIC(10, 2))` is rejected — so the declared precision and scale cannot be
/// written at all. sqlglot-rust 0.13.1 refuses the parameterised cast rather
/// than silently dropping it; this refusal is the same answer, stated before the
/// statement is generated instead of after. A `decimal p s` column is still
/// readable on BigQuery: the limitation is the cast, not the type.
pub(super) fn decimal_cast_refusal(name: &str, d: Dialect) -> Option<String> {
    let what = match name {
        "CAGARA_TO_DECIMAL" => "`toDecimal`",
        "CAGARA_TRY_DECIMAL" => "`tryDecimal`",
        _ => return None,
    };
    (d == Dialect::BigQuery).then(|| {
        format!(
            "{what} cannot state a precision on BigQuery: a `CAST` target there is \
             plain `NUMERIC`, fixed at 38 digits with 9 after the point, and \
             `NUMERIC(p, s)` is not accepted in a cast. Dropping the parameters would \
             keep more fractional digits than `decimal p s` promises, so the cast is \
             refused; a `decimal` column can still be read directly, and `toFloat` is \
             the cast for a value that is a binary float"
        )
    })
}

/// The SQL type that holds a civil timestamp, in the target's spelling.
///
/// `TIMESTAMP` is not that type on SQL Server: there it is `ROWVERSION`, a
/// binary concurrency token, and `CAST(x AS TIMESTAMP)` / `CAST('2024-01-01
/// 10:00:00' AS TIMESTAMP)` are errors or wrong conversions. The civil type is
/// `DATETIME2`. Measured on SQL Server 2022: `weekOfYear (toTimestamp ...)`
/// failed with "Explicit conversion from data type timestamp to date is not
/// allowed".
pub(super) fn timestamp(f: Fam) -> DataType {
    match f {
        Fam::Tsql => DataType::UserDefined("DATETIME2".into()),
        _ => DataType::Timestamp {
            precision: None,
            with_tz: false,
        },
    }
}

/// The SQL type that holds an IEEE-754 double, in the target's spelling.
///
/// sqlglot-rust 0.13.1 spells this per target inside a `CAST` — `FLOAT` on
/// T-SQL, `REAL` on SQLite, `FLOAT64` on BigQuery, `BINARY_DOUBLE` on Oracle and
/// `DOUBLE PRECISION` for the PostgreSQL family — so the only spelling left is
/// Cagara's own ANSI, whose portable word for a double is the standard
/// `DOUBLE PRECISION` rather than the bare `DOUBLE` upstream emits for an
/// unspecified target.
pub(super) fn float_type(to: Dialect) -> DataType {
    match to {
        Dialect::Ansi => DataType::UserDefined("DOUBLE PRECISION".into()),
        _ => DataType::Double,
    }
}

/// `TRY_CAST` for the targets that have it, and the validation emulation for the two
/// that do not.
///
/// The two failures are opposite, which is why this is per target rather than one
/// guard: SQLite's `CAST('abc' AS INT)` is `0` — a silent wrong answer — while
/// PostgreSQL's raises. SQLite is handled by [`sqlite_try_number`] (a
/// `TRIM(x,'0123456789')` test); PostgreSQL by [`pg_try_cast`] (a regex test, which
/// works on every PostgreSQL version, unlike `pg_input_is_valid` from 16).
pub(super) fn try_cast_for(e: Expr, data_type: DataType, f: Fam) -> Expr {
    match (f, &data_type) {
        (Fam::Sqlite, DataType::BigInt) => sqlite_try_number(e, false),
        (Fam::Sqlite, DataType::Double) => sqlite_try_number(e, true),
        // SQLite's `DATE()`/`DATETIME()` already answer NULL for an unparseable
        // string, which is exactly the contract.
        (Fam::Sqlite, DataType::Date) => func("DATE", vec![e]),
        // PostgreSQL raises on a bad cast, so the guard has to run first.
        (Fam::Ansi, DataType::BigInt) => guarded(e, data_type, INT_SHAPE, f),
        (Fam::Ansi, DataType::Double) => guarded(e, data_type, FLOAT_SHAPE, f),
        // Dates and timestamps keep the older regex guard, whose patterns are the ISO
        // shapes rather than the numeric ones.
        (Fam::Ansi, _) => pg_try_cast(e, data_type),
        // **DuckDB has `TRY_CAST` and still disagrees**, so it is guarded too:
        // `TRY_CAST('1.5' AS BIGINT)` is `2` there — it rounds — and `' 42 '` parses,
        // where the language means "the string is an integer" and neither is one. The
        // guard makes `tryInt` mean one thing on every target; the cast itself stays
        // `TRY_CAST`, so a value the guard somehow lets through still yields NULL.
        (Fam::Duck, DataType::BigInt) => guarded(e, data_type, INT_SHAPE, f),
        (Fam::Duck, DataType::Double) => guarded(e, data_type, FLOAT_SHAPE, f),
        // Every other target has `TRY_CAST` and agrees with the language about what it
        // accepts.
        _ => try_cast(e, data_type),
    }
}

/// The shape an integer string has.
pub(super) const INT_SHAPE: &str = "^[+-]?[0-9]+$";

/// The shape a float string has. A leading `.` is accepted (`".5"`), which every
/// target's own `tryFloat` also accepts.
pub(super) const FLOAT_SHAPE: &str = "^[+-]?([0-9]+[.])?[0-9]+$";

/// `TRY_CAST` behind a shape guard, where the engine's own `TRY_CAST` is more
/// permissive than the language.
pub(super) fn guarded(e: Expr, data_type: DataType, shape: &str, f: Fam) -> Expr {
    let trimmed = func("TRIM", vec![e]);
    let matches = match f {
        // `regexp_matches(s, p)` is DuckDB's boolean regex test.
        Fam::Duck => func("regexp_matches", vec![trimmed.clone(), s(shape)]),
        _ => Expr::TypedFunction {
            func: TypedFunction::RegexpLike {
                expr: Box::new(trimmed.clone()),
                pattern: Box::new(s(shape)),
                flags: None,
            },
            filter: None,
            over: None,
        },
    };
    // The cast sees a value the guard accepted, so it cannot fail; the outer `CASE`
    // discards it when the guard said no.
    let safe = case(matches.clone(), trimmed, s("0"));
    case(matches, cast(safe, data_type), Expr::Null)
}

/// `TRY_CAST(x AS t)` on PostgreSQL, as a regex test beside the cast.
///
/// PostgreSQL has no `TRY_CAST` and its `CAST` raises, so a failed parse has to be
/// prevented rather than caught. `pg_input_is_valid` would be the direct answer but
/// needs version 16, and this project does not require that; a `~` regex works on every
/// version. The three patterns are the shapes a value of that type has, and a NULL
/// input yields NULL through the `CASE` rather than matching:
///
/// ```text
/// CASE WHEN x ~ '^[+-]?[0-9]+$'                 THEN CAST(x AS BIGINT) END  -- int
/// CASE WHEN x ~ '^[+-]?([0-9]+[.])?[0-9]+$'      THEN CAST(x AS DOUBLE) END  -- float
/// CASE WHEN x ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$'   THEN CAST(x AS DATE) END   -- date
/// ```
///
/// A date the regex accepts can still be impossible (`2024-13-45`); PostgreSQL raises on
/// that, which is `parseDate`'s behaviour too and is the caller's business to avoid.
pub(super) fn pg_try_cast(e: Expr, data_type: DataType) -> Expr {
    let pattern = match &data_type {
        DataType::BigInt => "^[+-]?[0-9]+$",
        DataType::Date => "^[0-9]{4}-[0-9]{2}-[0-9]{2}$",
        DataType::Timestamp { .. } => "^[0-9]{4}-[0-9]{2}-[0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}$",
        // Everything else reaching here is a float: ANSI's `DOUBLE PRECISION`
        // is a `UserDefined` name in this crate, so it cannot be matched by
        // variant.
        _ => "^[+-]?([0-9]+[.])?[0-9]+$",
    };
    // `x ~ 'p'` — PostgreSQL's POSIX match, which `RegexpLike` is documented to emit
    // as the operator there.
    let matches = |subject: Expr| Expr::TypedFunction {
        func: TypedFunction::RegexpLike {
            expr: Box::new(subject),
            pattern: Box::new(s(pattern)),
            flags: None,
        },
        filter: None,
        over: None,
    };
    // The cast is applied to *a valid string*, not to `e`: `then CAST(if(match, e,
    // '0'))`. That looks redundant and is not — PostgreSQL constant-folds
    // `CASE WHEN 'abc' ~ … THEN 'abc'::BIGINT END`, raising on the cast during planning
    // before the condition is ever evaluated, so the guarded form still failed for a
    // literal. Substituting a parseable placeholder for the rejected value makes the
    // cast total, and the outer `CASE` then discards it.
    let safe = case(matches(e.clone()), e.clone(), s("0"));
    case(matches(e), cast(safe, data_type), Expr::Null)
}

/// `TRY_CAST`, which yields NULL instead of failing.
///
/// Built here rather than written as a `sql` template, because the targets that lack
/// `TRY_CAST` need two different emulations and a template can only spell one piece of
/// text. SQLite's `CAST` answers `0` for `'abc'` and PostgreSQL's raises; both are
/// handled per target in [`try_cast_for`].
///
/// A template that spells `TRY_CAST` itself is a program error on those targets, and
/// `dialect::expr` refuses it there rather than letting the server discover it.
pub(super) fn try_cast(e: Expr, data_type: DataType) -> Expr {
    Expr::TryCast {
        expr: Box::new(atomic(e)),
        data_type,
    }
}

/// `TRY_CAST`, which SQLite does not have — and its `CAST` never fails, so a failed
/// parse there is a silent `0` rather than NULL.
///
/// The emulation *validates* instead of casting: the string is checked against the
/// spelling a number has, and `CAST` runs only when the check passes, so it is free to
/// be as permissive as it likes because nothing that would go wrong reaches it.
///
/// `TRIM(x, '0123456789')` is the whole trick — it strips a *character set* from both
/// ends, so the result is empty exactly when `x` is all digits. A non-digit anywhere
/// blocks the strip from that side and survives.
///
/// One narrowing, stated rather than hidden: an exponent (`"1e3"`) is not accepted on
/// any dialect, because the check is defined once here and applied to all of them
/// rather than left to each engine's `TRY_CAST`.
pub(super) fn sqlite_try_number(e: Expr, float: bool) -> Expr {
    let t = func("TRIM", vec![e.clone()]);
    // `b` is `t` without a leading sign: `SUBSTR(t,1,1)` is `-` or `+` for length 1.
    let is_signed = bin(
        atomic(func(
            "INSTR",
            vec![
                s("-+"),
                atomic(func("SUBSTR", vec![atomic(t.clone()), n("1"), n("1")])),
            ],
        )),
        BinaryOperator::Gt,
        n("0"),
    );
    let body = case(
        is_signed,
        func("SUBSTR", vec![atomic(t.clone()), n("2")]),
        t,
    );
    let no_dot = func("REPLACE", vec![body.clone(), s("."), s("")]);
    let dots = bin(
        atomic(func("LENGTH", vec![body.clone()])),
        BinaryOperator::Minus,
        atomic(func("LENGTH", vec![no_dot.clone()])),
    );
    let digits_ok = bin(
        bin(
            atomic(func("TRIM", vec![no_dot.clone(), s("0123456789")])),
            BinaryOperator::Eq,
            s(""),
        ),
        BinaryOperator::And,
        bin(
            atomic(func("LENGTH", vec![no_dot])),
            BinaryOperator::Gt,
            n("0"),
        ),
    );
    let valid = if float {
        bin(
            atomic(digits_ok),
            BinaryOperator::And,
            bin(dots, BinaryOperator::LtEq, n("1")),
        )
    } else {
        bin(
            atomic(digits_ok),
            BinaryOperator::And,
            bin(dots, BinaryOperator::Eq, n("0")),
        )
    };
    case(
        valid,
        cast(
            e,
            if float {
                DataType::Double
            } else {
                DataType::BigInt
            },
        ),
        Expr::Null,
    )
}
