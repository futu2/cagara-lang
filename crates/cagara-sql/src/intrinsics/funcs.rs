//! Scalar function spellings and emulations: padding, LIKE/GLOB, logarithms, repeat, reverse,
//! random, and integer division.

use super::*;

/// `LPAD(s, n, fill)` from the language's subject-last `lpad n fill s`.
///
/// SQLite has neither `LPAD` nor `RPAD` nor `REPEAT`, but `HEX(ZEROBLOB(n))` is the
/// character `0` repeated `2n` times, so replacing each `0` with the fill gives at
/// least `n` copies — enough for any `n`, since `SUBSTR` takes only the missing part:
///
/// ```text
/// CASE WHEN n <= 0         THEN ''                 -- LPAD truncates to nothing
///      WHEN LENGTH(s) >= n THEN SUBSTR(s, 1, n)    -- LPAD truncates past n
///      ELSE SUBSTR(padding, 1, n - LENGTH(s)) || s END
/// ```
///
/// Checked against DuckDB's `LPAD` on the growing, truncating, zero-width and
/// empty-fill cases.
pub(super) fn pad(name: &str, a: &[Expr], f: Fam) -> Expr {
    let (subject, width, fill) = (a[2].clone(), a[0].clone(), a[1].clone());
    // SQL Server 2022 has neither `LPAD` nor `RPAD` — measured: "not a
    // recognized built-in function name". `REPLICATE` plus `LEFT`/`RIGHT` is the
    // pair it has, and the length is measured the way `CAGARA_LENGTH` measures it
    // on that target, because T-SQL's `LEN` ignores trailing spaces.
    if f == Fam::Tsql {
        let len = || {
            bin(
                atomic(func(
                    "LEN",
                    vec![bin(atomic(subject.clone()), BinaryOperator::Concat, s("x"))],
                )),
                BinaryOperator::Minus,
                n("1"),
            )
        };
        let repeated = func("REPLICATE", vec![fill, width.clone()]);
        let padded = if name == "LPAD" {
            func(
                "RIGHT",
                vec![
                    bin(
                        atomic(repeated),
                        BinaryOperator::Concat,
                        atomic(subject.clone()),
                    ),
                    width.clone(),
                ],
            )
        } else {
            func(
                "LEFT",
                vec![
                    bin(
                        atomic(subject.clone()),
                        BinaryOperator::Concat,
                        atomic(repeated),
                    ),
                    width.clone(),
                ],
            )
        };
        let truncated = func("LEFT", vec![subject.clone(), width.clone()]);
        return case(
            bin(atomic(width.clone()), BinaryOperator::LtEq, n("0")),
            s(""),
            case(
                bin(atomic(len()), BinaryOperator::GtEq, atomic(width)),
                truncated,
                padded,
            ),
        );
    }
    if f != Fam::Sqlite {
        let pad = func(name, vec![subject.clone(), width.clone(), fill.clone()]);
        // DuckDB *raises* on an empty fill where PostgreSQL and SQLite return the
        // string unpadded — measured. An empty fill can pad nothing, so returning the
        // subject is the answer the other two give; the guard makes DuckDB agree
        // instead of failing a query that type-checks.
        if f == Fam::Duck {
            return case(
                bin(
                    atomic(func("LENGTH", vec![fill])),
                    BinaryOperator::Eq,
                    n("0"),
                ),
                subject,
                pad,
            );
        }
        return pad;
    }
    let missing = bin(
        atomic(width.clone()),
        BinaryOperator::Minus,
        func("LENGTH", vec![subject.clone()]),
    );
    let zeros = func("HEX", vec![func("ZEROBLOB", vec![atomic(width.clone())])]);
    let padding = func("REPLACE", vec![zeros, s("0"), fill]);
    let grown = func("SUBSTR", vec![atomic(padding), n("1"), atomic(missing)]);
    let glued = if name == "LPAD" {
        bin(
            atomic(grown),
            BinaryOperator::Concat,
            atomic(subject.clone()),
        )
    } else {
        bin(
            atomic(subject.clone()),
            BinaryOperator::Concat,
            atomic(grown),
        )
    };
    let truncated = func(
        "SUBSTR",
        vec![subject.clone(), n("1"), atomic(width.clone())],
    );
    case(
        bin(atomic(width.clone()), BinaryOperator::LtEq, n("0")),
        s(""),
        case(
            bin(
                func("LENGTH", vec![subject]),
                BinaryOperator::GtEq,
                atomic(width),
            ),
            truncated,
            glued,
        ),
    )
}

/// `s LIKE p`, or `s ILIKE p` when `ci`.
pub(super) fn like(s: Expr, p: Expr, ci: bool) -> Expr {
    let (s, p) = (Box::new(s), Box::new(p));
    if ci {
        Expr::ILike {
            expr: s,
            pattern: p,
            negated: false,
            escape: None,
        }
    } else {
        Expr::Like {
            expr: s,
            pattern: p,
            negated: false,
            escape: None,
        }
    }
}

/// `s GLOB p'`, where `p'` is the `LIKE` pattern `p` with its metacharacters
/// translated. SQLite's case-sensitive equivalent of `LIKE`.
pub(super) fn glob(subject: Expr, pattern: Expr) -> Expr {
    // Escape `[` before introducing bracket expressions, and literal `*`/`?`
    // before translating LIKE's `%`/`_` into those GLOB wildcards.
    let mut pat = pattern;
    for (from, to) in [
        ("[", "[[]"),
        ("*", "[*]"),
        ("?", "[?]"),
        ("%", "*"),
        ("_", "?"),
    ] {
        pat = func("REPLACE", vec![pat, s(from), s(to)]);
    }
    // `GLOB` exists both as an infix operator (`subject GLOB pattern`) and as a
    // function, and the function takes the **pattern first** — `glob(pattern,
    // subject)`, the opposite of the operator. Emitting the function with the
    // operator's order silently answered "no match" for every pattern that was not
    // also a valid GLOB, which is the whole reason the translation exists.
    func("GLOB", vec![pat, subject])
}

/// Integer `/` and `%` return NULL on zero regardless of the server's error mode.
/// SQLite already implements this for both operators.
pub(super) fn guarded_divisor(b: Expr, f: Fam) -> Expr {
    if f == Fam::Sqlite {
        return b;
    }
    func("NULLIF", vec![b, n("0")])
}

pub(super) fn idiv(a: Expr, b: Expr, f: Fam, to: Dialect) -> Expr {
    let b = guarded_divisor(b, f);
    let slash = |a: Expr, b: Expr| bin(atomic(a), BinaryOperator::Divide, atomic(b));
    // ClickHouse's `/` is float division for every type; `intDiv` is the integer
    // operator, and `NULLIF(b, 0)` gives it the language's NULL-on-zero.
    if to == Dialect::ClickHouse {
        return func("intDiv", vec![a, b]);
    }
    // Oracle's `/` is decimal division even for integers, so it does not give
    // the language's truncation-toward-zero quotient. `TRUNC(a / b)` does;
    // the guarded divisor already turns division by zero into NULL.
    if to == Dialect::Oracle {
        return func("TRUNC", vec![slash(a, b)]);
    }
    match f {
        Fam::Ansi | Fam::Sqlite | Fam::Tsql | Fam::Trino => atomic(slash(a, b)),
        Fam::Duck => func("DIVIDE", vec![a, b]),
        Fam::BigQuery => func("DIV", vec![a, b]),
        Fam::Spark => func("DIV", vec![a, b]),
        // `/` rounds to a few decimals here, which can round a quotient up
        // to the next integer; `a - a % b` is an exact multiple of `b`.
        Fam::Mysql | Fam::Snowflake => {
            let rem = bin(atomic(a.clone()), BinaryOperator::Modulo, atomic(b.clone()));
            let exact = slash(bin(atomic(a), BinaryOperator::Minus, atomic(rem)), b);
            // MySQL casts a 64-bit integer to `SIGNED`, which sqlglot now spells.
            if f == Fam::Mysql {
                cast(exact, DataType::BigInt)
            } else {
                func("TRUNC", vec![exact])
            }
        }
    }
}

/// The base-10 logarithm, on targets that do not spell it `LOG10`.
///
/// `None` where the target has no base-10 logarithm, which is a *refusal* rather than
/// an emitted call: SQL Server has only `LOG(x)` (base `e`) and `LOG(x, base)`, and a
/// template that guessed would produce SQL the engine rejects with a message that does
/// not say what the author wrote.
pub(super) fn log10(x: Expr, f: Fam) -> Option<Expr> {
    Some(match f {
        // `LOG(x, 10)` is the two-argument form; T-SQL reads it as base-second, so
        // this is exact rather than `LOG(x) / LOG(10)`.
        Fam::Tsql => func("LOG", vec![atomic(x), n("10")]),
        // Every other family has the name: ANSI/Postgres, DuckDB, SQLite, MariaDB,
        // Trino, Spark, BigQuery and Snowflake all read `LOG10`. Listed rather than
        // reached by a catch-all so a new family has to decide.
        Fam::Ansi
        | Fam::Duck
        | Fam::Sqlite
        | Fam::Mysql
        | Fam::Trino
        | Fam::Spark
        | Fam::BigQuery
        | Fam::Snowflake => func("LOG10", vec![x]),
    })
}

/// The base-2 logarithm, on the targets that do not spell it `LOG2`.
///
/// PostgreSQL has only `LOG` (base 10) and `LN`, so the base-2 log is `LN(x) / LN(2)`
/// there — exact for the powers of two these are used on, and the same expression the
/// language uses for `logBase` elsewhere.
///
/// T-SQL has no `LOG2` either: its two-argument `LOG(x, base)` is value-first, so the
/// base is the second argument. Measured on SQL Server 2022: `LOG2(8.0)` is
/// "not a recognized built-in function name".
pub(super) fn log2(x: Expr, f: Fam) -> Option<Expr> {
    Some(match f {
        Fam::Ansi => {
            let two = Expr::Number("2.0".into());
            bin(
                func("LN", vec![atomic(x)]),
                BinaryOperator::Divide,
                func("LN", vec![two]),
            )
        }
        Fam::Tsql => func("LOG", vec![atomic(x), n("2")]),
        Fam::Duck
        | Fam::Sqlite
        | Fam::Mysql
        | Fam::Trino
        | Fam::Spark
        | Fam::BigQuery
        | Fam::Snowflake => func("LOG2", vec![x]),
    })
}

/// `repeat n s`, on targets that spell it differently.
///
/// SQLite has no `REPEAT`. `replace(hex(zeroblob(n)), '00', s)` is the portable
/// spelling — `zeroblob(n)` is `n` zero bytes, `hex` makes that `2n` characters of
/// `"00"`, and replacing each with `s` gives `n` copies — measured on all four
/// engines. It is exact rather than approximate, which is why it is used rather than
/// refusing the function on SQLite.
pub(super) fn repeat(text: Expr, n: Expr, f: Fam) -> Option<Expr> {
    Some(match f {
        Fam::Sqlite => func(
            "REPLACE",
            vec![
                func("HEX", vec![func("ZEROBLOB", vec![atomic(n)])]),
                s("00"),
                atomic(text),
            ],
        ),
        // Trino's `repeat` returns an *array* of copies, not a string — measured:
        // `repeat('a', 3)` is `['a','a','a']`. `array_join` is what makes it the
        // string the language promised, and returning the array would be a type the
        // signature does not allow.
        Fam::Trino => func(
            "ARRAY_JOIN",
            vec![
                func("REPEAT", vec![atomic(text), n]),
                Expr::StringLiteral(String::new()),
            ],
        ),
        // T-SQL spells it `REPLICATE`; measured on SQL Server 2022, `REPEAT` is
        // "not a recognized built-in function name".
        Fam::Tsql => func("REPLICATE", vec![atomic(text), n]),
        // Every other family has `REPEAT` as a string function, in the
        // `(string, count)` order.
        Fam::Ansi | Fam::Duck | Fam::Mysql | Fam::Spark | Fam::BigQuery | Fam::Snowflake => {
            func("REPEAT", vec![atomic(text), n])
        }
    })
}

/// `reverse s`, on targets that spell it differently.
///
/// SQLite has no `REVERSE` and no portable spelling short of a correlated subquery
/// over the string's characters, so this is a **refusal** there rather than an emitted
/// call: a template that guessed would produce SQL the engine rejects with a message
/// that does not say what the author wrote.
pub(super) fn reverse(text: Expr, f: Fam) -> Option<Expr> {
    match f {
        Fam::Sqlite => Some(sqlite_reverse(text)),
        // T-SQL spells it `REVERSE` too; `REVERSE` exists on every other family here.
        Fam::Ansi
        | Fam::Duck
        | Fam::Mysql
        | Fam::Trino
        | Fam::Spark
        | Fam::BigQuery
        | Fam::Snowflake
        | Fam::Tsql => Some(func("REVERSE", vec![text])),
    }
}

/// A float in `[0, 1)`, on the targets that spell it that way.
pub(super) fn random(to: Dialect) -> Option<Expr> {
    let f = fam(to);
    match f {
        // SQLite's `random()` is a signed 64-bit integer, not a double in `[0, 1)`, so
        // dividing it by 2^63 is negative about half the time — measured. Masking off
        // the sign bit and dividing by the mask's range gives exactly `[0, 1)`.
        Fam::Sqlite => {
            let masked = bin(
                atomic(func("RANDOM", vec![])),
                BinaryOperator::BitwiseAnd,
                n("2147483647"),
            );
            let scaled = cast(masked, DataType::Double);
            Some(bin(
                atomic(scaled),
                BinaryOperator::Divide,
                n("2147483648.0"),
            ))
        }
        // `RAND()` on MySQL, `RANDOM()` everywhere else; `random()` in DuckDB, Trino,
        // PostgreSQL and SQLite all return a double in `[0, 1)` except SQLite's.
        Fam::Mysql => Some(func("RAND", vec![])),
        Fam::Ansi
        | Fam::Duck
        | Fam::Trino
        | Fam::Spark
        | Fam::BigQuery
        | Fam::Snowflake
        | Fam::Tsql => Some(func("RANDOM", vec![])),
    }
}

/// Truncate toward zero, then convert to a 64-bit integer.
///
/// A plain cast is not portable: PostgreSQL and MySQL round when converting a
/// float to an integer, while SQLite and T-SQL truncate. `TRUNC` (or MySQL's
/// `TRUNCATE`) makes the result the same everywhere before the cast.
pub(super) fn trunc_int(e: Expr, f: Fam) -> Expr {
    match f {
        Fam::Mysql => cast(func("TRUNCATE", vec![e, n("0")]), DataType::BigInt),
        // SQLite and T-SQL cast truncates toward zero already.
        Fam::Sqlite | Fam::Tsql => cast(e, DataType::BigInt),
        _ => cast(func("TRUNC", vec![e]), DataType::BigInt),
    }
}
