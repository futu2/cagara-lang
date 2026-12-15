//! Date and timestamp intrinsics: format translation, parsing/formatting, arithmetic, truncation,
//! field extraction, and SQLite's spelled-out emulations.

use super::*;

/// The format vocabulary the language writes, and how a target spells it.
///
/// `%Y %m %d %H %M %S` is strftime's, which is what DuckDB and BigQuery read
/// directly. The others differ in small, silent ways: PostgreSQL and Snowflake
/// want `YYYY MM DD HH24 MI SS`, Spark uses Java's `yyyy MM dd HH mm ss`, T-SQL
/// uses .NET's (which agrees on the numbers but spells a weekday `dddd` where Java
/// spells it `EEEE`, and has no day-of-year token at all), and MySQL's dialect
/// (which Trino's `date_parse` follows) reads `%i` for minutes while `%M` means
/// the month's *name* — so passing a C-style format through unchanged would
/// silently parse minutes as a month name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FmtStyle {
    /// `%Y %m %d %H %M %S` — DuckDB, BigQuery.
    Strftime,
    /// SQLite's `strftime`: the same numeric specifiers as C, and **no** name
    /// specifiers. It is a separate style rather than folded into `Strftime`
    /// because sharing that one made `%B`/`%A` reach SQLite as-is, where `strftime`
    /// answers NULL instead of failing — so `monthName` returned a column of NULLs
    /// while its type said `string`.
    Sqlite,
    /// PostgreSQL, Snowflake: `YYYY MM DD HH24 MI SS`.
    Pg,
    /// MySQL and Trino's `date_parse`: `%Y %m %d %H %i %s`.
    Mysql,
    /// Spark `to_date`/`date_format`: Java's `yyyy MM dd HH mm ss`, `MMM`/`MMMM`
    /// and `EEE`/`EEEE`, with `%%` for a literal percent.
    Java,
    /// T-SQL's `FORMAT`: .NET custom patterns, `yyyy MM dd HH mm ss`. The names
    /// are `ddd`/`dddd` — **not** Java's `EEE`/`EEEE`, which .NET copies literally,
    /// so `dayName` emitted `EEEE` on a real SQL Server. A literal percent is
    /// `'%'` quoted, because `%%` makes `FORMAT` answer NULL, and there is no
    /// day-of-year token; `tsql_format` decomposes `%j`.
    DotNet,
}

/// The first *formatting-only* specifier in a format, if any.
///
/// These are the month and weekday names (`%b`, `%B`, `%a`, `%A`) and the day of the
/// year (`%j`): printing one is portable, reading one back is not. `%%` is consumed
/// as the literal it is, so a format that merely prints a percent followed by a
/// letter is not mistaken for a specifier.
pub(super) fn formatting_only_specifier(fmt: &str) -> Option<char> {
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        match chars.next() {
            Some('%') => {}
            Some(spec @ ('b' | 'B' | 'a' | 'A' | 'j')) => return Some(spec),
            _ => {}
        }
    }
    None
}

/// Translate the language's format string into the target's spelling.
pub(super) fn translate_format(fmt: &str, style: FmtStyle) -> Result<String, String> {
    let mut out = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(spec) = chars.next() else {
            return Err(format!(
                "`{fmt}` ends with `%`, which is not a format specifier; write `%%` for a                  literal percent"
            ));
        };
        let token = match (spec, style) {
            // A literal percent. C-style formats (and therefore DuckDB, BigQuery and
            // SQLite) spell it `%%` in the format string; the `TO_CHAR` family
            // (PostgreSQL, Snowflake, ANSI) spells it `%`, as do MySQL and Spark. So
            // this is the one specifier whose translation is not a straight copy, and
            // passing `%` to `strftime` makes DuckDB reject the whole format with
            // "Trailing format character %".
            ('%', FmtStyle::Strftime | FmtStyle::Mysql | FmtStyle::Java) => "%%",
            // .NET (T-SQL `FORMAT`) reads `%%` as an *invalid* pattern and answers
            // NULL — measured on a real SQL Server — so a literal percent is quoted.
            ('%', FmtStyle::DotNet) => "'%'",
            ('%', FmtStyle::Pg | FmtStyle::Sqlite) => "%",
            ('Y', FmtStyle::Strftime | FmtStyle::Sqlite) => "%Y",
            ('Y', FmtStyle::Mysql) => "%Y",
            ('Y', FmtStyle::Pg) => "YYYY",
            ('Y', FmtStyle::Java | FmtStyle::DotNet) => "yyyy",
            ('m', FmtStyle::Strftime | FmtStyle::Mysql | FmtStyle::Sqlite) => "%m",
            ('m', FmtStyle::Pg) => "MM",
            ('m', FmtStyle::Java | FmtStyle::DotNet) => "MM",
            ('d', FmtStyle::Strftime | FmtStyle::Mysql | FmtStyle::Sqlite) => "%d",
            ('d', FmtStyle::Pg) => "DD",
            ('d', FmtStyle::Java | FmtStyle::DotNet) => "dd",
            ('H', FmtStyle::Strftime | FmtStyle::Mysql | FmtStyle::Sqlite) => "%H",
            ('H', FmtStyle::Pg) => "HH24",
            ('H', FmtStyle::Java | FmtStyle::DotNet) => "HH",
            ('M', FmtStyle::Strftime | FmtStyle::Sqlite) => "%M",
            ('M', FmtStyle::Mysql) => "%i",
            ('M', FmtStyle::Pg) => "MI",
            ('M', FmtStyle::Java | FmtStyle::DotNet) => "mm",
            ('S', FmtStyle::Strftime | FmtStyle::Sqlite) => "%S",
            ('S', FmtStyle::Mysql) => "%s",
            ('S', FmtStyle::Pg) => "SS",
            ('S', FmtStyle::Java | FmtStyle::DotNet) => "ss",
            // Names rather than numbers. `formatDate` only: a month *name* is
            // what a report axis is labelled with, and no engine parses one back
            // the same way, so `parse_or_format` refuses them before this table is
            // reached (that refusal is what keeps `parseDate` to its numeric set).
            ('b', FmtStyle::Strftime) => "%b",
            ('b', FmtStyle::Mysql) => "%b",
            // PostgreSQL blank-pads a month or weekday name to nine characters, so
            // `%B %d` came out `February  29` and `monthName` carried a trailing
            // space there and nowhere else. `FM` is the unpadded form.
            ('b', FmtStyle::Pg) => "FMMon",
            ('b', FmtStyle::Java | FmtStyle::DotNet) => "MMM",
            ('B', FmtStyle::Strftime) => "%B",
            ('B', FmtStyle::Mysql) => "%M",
            ('B', FmtStyle::Pg) => "FMMonth",
            ('B', FmtStyle::Java | FmtStyle::DotNet) => "MMMM",
            ('a', FmtStyle::Strftime) => "%a",
            ('a', FmtStyle::Mysql) => "%a",
            ('a', FmtStyle::Pg) => "FMDy",
            ('a', FmtStyle::Java) => "EEE",
            // .NET spells a weekday with `d`, not `E`; `EEE` on a real SQL Server
            // came back as the literal text `EEE`.
            ('a', FmtStyle::DotNet) => "ddd",
            ('A', FmtStyle::Strftime) => "%A",
            ('A', FmtStyle::Mysql) => "%W",
            ('A', FmtStyle::Pg) => "FMDay",
            ('A', FmtStyle::Java) => "EEEE",
            ('A', FmtStyle::DotNet) => "dddd",
            ('j', FmtStyle::Strftime | FmtStyle::Sqlite) => "%j",
            ('j', FmtStyle::Mysql) => "%j",
            ('j', FmtStyle::Pg) => "DDD",
            ('j', FmtStyle::Java) => "DDD",
            // A day of the year has no .NET token, and `DDD` came back literal from
            // a real SQL Server; `tsql_format` splits the format instead.
            ('j', FmtStyle::DotNet) => {
                return Err(
                    "a day of the year has no .NET format token; T-SQL's `%j` is built \
                     from `DATEPART(DAYOFYEAR, …)` instead"
                        .to_string(),
                )
            }
            _ => {
                return Err(format!(
                    "`%{spec}` is not a format specifier this language translates; the \
                     supported ones are `%Y` (year), `%m` (month), `%d` (day), `%H` (hour), \
                     `%M` (minute), `%S` (second), `%b`/`%B` (month name), \
                     `%a`/`%A` (weekday name), `%j` (day of year) and `%%` for a percent"
                ))
            }
        };
        out.push_str(token);
    }
    Ok(out)
}

/// Does a translated format name a time of day? Only BigQuery's `PARSE_DATE`
/// cares, and it is the one that would fail on the server.
pub(super) fn has_time_element(fmt: &str) -> bool {
    let (mut h, mut m, mut sec) = (0usize, 0usize, 0usize);
    for (i, b) in fmt.bytes().enumerate() {
        if b == b'%' {
            match fmt.as_bytes().get(i + 1) {
                Some(b'H') => h += 1,
                Some(b'M') => m += 1,
                Some(b'S') => sec += 1,
                _ => {}
            }
        }
    }
    h + m + sec > 0
}

/// The style a family's parser and formatter read.
pub(super) fn fmt_style(f: Fam) -> FmtStyle {
    match f {
        Fam::Duck | Fam::BigQuery => FmtStyle::Strftime,
        // SQLite formats with `strftime`, which reads the C-style *numeric*
        // specifiers but has no name specifiers at all.
        Fam::Sqlite => FmtStyle::Sqlite,
        Fam::Trino | Fam::Mysql => FmtStyle::Mysql,
        Fam::Spark => FmtStyle::Java,
        Fam::Tsql => FmtStyle::DotNet,
        Fam::Ansi | Fam::Snowflake => FmtStyle::Pg,
    }
}

/// `formatDate`/`formatTimestamp` on T-SQL when the format names a day of the year.
///
/// SQL Server's `FORMAT` reads .NET custom patterns, and .NET has no day-of-year
/// token: an unrecognised token is copied literally, so `FORMAT(d, 'DDD')` answered
/// `DDD` on a real SQL Server. The format is a compile-time literal, so it is split
/// at `%j`: every other run is one `FORMAT`, and `%j` becomes
/// `RIGHT('00' + CAST(DATEPART(DAYOFYEAR, x) AS VARCHAR(3)), 3)`. The runs are joined
/// with `+` rather than `CONCAT`, because `CONCAT` reads NULL as an empty string and a
/// NULL date would come back as text instead of NULL.
pub(super) fn tsql_format(fmt: &str, value: &Expr) -> Result<Expr, String> {
    let mut parts: Vec<Expr> = Vec::new();
    let mut run = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            run.push(c);
            continue;
        }
        let Some(spec) = chars.next() else {
            return Err(format!(
                "`{fmt}` ends with `%`, which is not a format specifier; write `%%` for a \
                 literal percent"
            ));
        };
        match spec {
            // Kept escaped here; `translate_format` turns it into the quoted literal
            // .NET wants.
            '%' => run.push_str("%%"),
            'j' => {
                if !run.is_empty() {
                    parts.push(tsql_format_run(&run, value)?);
                    run.clear();
                }
                let day = func("DATEPART", vec![kw("DAYOFYEAR"), value.clone()]);
                parts.push(func(
                    "RIGHT",
                    vec![
                        bin(
                            s("00"),
                            BinaryOperator::Plus,
                            cast(day, DataType::Varchar(Some(3))),
                        ),
                        n("3"),
                    ],
                ));
            }
            other => {
                run.push('%');
                run.push(other);
            }
        }
    }
    if !run.is_empty() {
        parts.push(tsql_format_run(&run, value)?);
    }
    let mut parts = parts.into_iter();
    let Some(mut out) = parts.next() else {
        // An empty format has no part to hold the value's nullness; one empty
        // `FORMAT` keeps the NULL answer.
        return tsql_format_run(fmt, value);
    };
    for part in parts {
        out = bin(atomic(out), BinaryOperator::Plus, atomic(part));
    }
    Ok(out)
}

/// One `%j`-free run of a T-SQL format, as a `FORMAT` call.
pub(super) fn tsql_format_run(text: &str, value: &Expr) -> Result<Expr, String> {
    let translated = translate_format(text, FmtStyle::DotNet)?;
    Ok(func("FORMAT", vec![value.clone(), s(&translated)]))
}

/// `parseDate` / `formatDate`: one interface, the target's own function
/// underneath.
///
/// `args[0]` is the format and `args[1]` the value (`parseDate` takes the string
/// to parse there, `formatDate` the date to print). The format must be a
/// literal: it is translated at compile time, and a runtime string could not
/// be.
pub(super) fn parse_or_format(name: &str, args: &[Expr], f: Fam) -> Result<Expr, String> {
    let (parse, timestamp) = match name {
        "CAGARA_PARSE_DATE" => (true, false),
        "CAGARA_PARSE_TIMESTAMP" => (true, true),
        "CAGARA_FORMAT_DATE" => (false, false),
        _ => (false, true),
    };
    let [fmt, value] = args else {
        return Err(format!(
            "unknown SQL intrinsic `{name}` with {} argument(s)",
            args.len()
        ));
    };
    let Expr::StringLiteral(fmt) = fmt else {
        return Err(format!(
            "`{}` takes a literal format string — `\"%Y%m%d\"`, not a column or an \
             expression — because it is translated for the target at compile time",
            if parse {
                if timestamp {
                    "parseTimestamp"
                } else {
                    "parseDate"
                }
            } else if timestamp {
                "formatTimestamp"
            } else {
                "formatDate"
            }
        ));
    };
    // A month or weekday *name* and the day of the year are formatting specifiers
    // only. A name has no fixed width, so SQLite and T-SQL — which have no format
    // parser and rebuild the value from fixed-width slices — cannot read one back at
    // all, while the targets that can disagree about spelling, case and locale. `%j`
    // has a width but no year of its own, and the targets disagree about what year a
    // bare day of the year lands in; the slicing path dropped the field outright.
    // Accepting either on some targets would make "does this program compile" depend
    // on `--dialect`, so the refusal is checked once, before either target's own path,
    // and is the same message everywhere.
    if parse {
        if let Some(spec) = formatting_only_specifier(fmt) {
            return Err(format!(
                "`%{spec}` in `{fmt}` can only be used for formatting: a month or \
                 weekday name has no fixed width, and a day of the year carries no \
                 year, so `parseDate` cannot read one back the same way on every \
                 target. The parse specifiers are `%Y` (year), `%m` (month), `%d` \
                 (day), `%H` (hour), `%M` (minute), `%S` (second) and `%%` for a \
                 literal percent"
            ));
        }
    }
    // SQLite is handled before translation, not through it: its `strftime` reads the
    // numeric C specifiers but has no name specifiers, and refusing them would make
    // the language depend on `--dialect`. The format is a compile-time literal, so it
    // is decomposed instead — see `sqlite_format`/`sqlite_parse`.
    if f == Fam::Sqlite {
        return if parse {
            slice_parse(fmt, value, timestamp, f)
        } else {
            sqlite_format(fmt, value, timestamp)
        };
    }
    // T-SQL's `PARSE` is culture-driven and it has no format-driven cast, so the same
    // slice technique applies: the format is a literal, so `%Y-%m-%d` is three
    // `SUBSTRING`s joined with `-` and cast. It can also *format* by pattern
    // (`FORMAT`), so only the parse half needs this.
    if f == Fam::Tsql && parse {
        return slice_parse(fmt, value, timestamp, f);
    }
    // T-SQL's `FORMAT` has no day-of-year token, and `%j` is the one specifier that
    // needs more than a spelling: split the format and concatenate.
    if !parse && f == Fam::Tsql && fmt.contains("%j") {
        return tsql_format(fmt, value);
    }
    let style = fmt_style(f);
    let fmt = translate_format(fmt, style)?;
    let f_lit = || Expr::StringLiteral(fmt.clone());
    // BigQuery's `PARSE_DATE` reads date elements only: a time element belongs
    // to `PARSE_TIMESTAMP`, and BigQuery rejects the call rather than dropping
    // the time.
    if parse && !timestamp && f == Fam::BigQuery && has_time_element(&fmt) {
        return Err(
            "BigQuery's `PARSE_DATE` reads only date elements, and this format has a \
                    time of day; use `parseTimestamp` for `%H`, `%M` or `%S`"
                .to_string(),
        );
    }
    if parse {
        let parsed = match f {
            Fam::Duck => func("STRPTIME", vec![value.clone(), f_lit()]),
            Fam::Trino => func("DATE_PARSE", vec![value.clone(), f_lit()]),
            Fam::Mysql => func("STR_TO_DATE", vec![value.clone(), f_lit()]),
            Fam::BigQuery if timestamp => func("PARSE_TIMESTAMP", vec![f_lit(), value.clone()]),
            Fam::BigQuery => func("PARSE_DATE", vec![f_lit(), value.clone()]),
            Fam::Snowflake | Fam::Ansi if timestamp => {
                func("TO_TIMESTAMP", vec![value.clone(), f_lit()])
            }
            Fam::Snowflake | Fam::Ansi => func("TO_DATE", vec![value.clone(), f_lit()]),
            Fam::Spark if timestamp => func("TO_TIMESTAMP", vec![value.clone(), f_lit()]),
            Fam::Spark => func("TO_DATE", vec![value.clone(), f_lit()]),
            // SQLite and T-SQL have no format parser: SQLite reads only ISO
            // strings, and T-SQL's `PARSE` is culture-driven.
            // Unreachable: `Sqlite` and `Tsql` both return from `slice_parse` at the
            // top of this function, because neither has a format-driven cast and the
            // format is a literal that can be sliced. Kept as an explicit panic rather
            // than a catch-all so that a future arm added above cannot silently fall
            // through into the wrong spelling.
            Fam::Sqlite | Fam::Tsql => {
                unreachable!("slice_parse handles this target before translation")
            }
        };
        // Only the date form narrows the time of day away; a timestamp is the
        // parser's own answer.
        Ok(if timestamp {
            parsed
        } else {
            cast(parsed, DataType::Date)
        })
    } else if timestamp {
        Ok(match f {
            Fam::Duck => func("STRFTIME", vec![value.clone(), f_lit()]),
            // SQLite's `strftime(FORMAT, TIME, …)` takes the format **first**, unlike
            // DuckDB's `strftime(TIME, FORMAT)`. Sharing DuckDB's arm passed the time
            // as the format and the format as a bogus time, and SQLite answers NULL
            // for an unparseable time rather than rejecting the statement — so
            // `formatTimestamp` returned a column of NULLs while its type said
            // `string`. It is spelled out here rather than folded into the `Duck` arm
            // because that arm is the one that is wrong for this engine.
            Fam::Sqlite => func("STRFTIME", vec![f_lit(), value.clone()]),
            Fam::Trino | Fam::Mysql | Fam::Spark => {
                func("DATE_FORMAT", vec![value.clone(), f_lit()])
            }
            Fam::BigQuery => func("FORMAT_TIMESTAMP", vec![f_lit(), value.clone()]),
            Fam::Snowflake | Fam::Ansi => func("TO_CHAR", vec![value.clone(), f_lit()]),
            Fam::Tsql => func("FORMAT", vec![value.clone(), f_lit()]),
        })
    } else {
        Ok(match f {
            Fam::Duck => func("STRFTIME", vec![value.clone(), f_lit()]),
            Fam::Trino | Fam::Mysql => func("DATE_FORMAT", vec![value.clone(), f_lit()]),
            Fam::BigQuery => func("FORMAT_DATE", vec![f_lit(), value.clone()]),
            Fam::Snowflake | Fam::Ansi => func("TO_CHAR", vec![value.clone(), f_lit()]),
            Fam::Spark => func("DATE_FORMAT", vec![value.clone(), f_lit()]),
            Fam::Sqlite => func("STRFTIME", vec![f_lit(), value.clone()]),
            Fam::Tsql => func("FORMAT", vec![value.clone(), f_lit()]),
        })
    }
}

/// Split a date intrinsic's name into its kind, its unit, and its arity.
///
/// `CAGARA_ADD_DATE_DAY` is `("DATE", "DAY", 2)`; an unrecognised prefix is not a
/// date intrinsic at all.
pub(super) fn date_intrinsic(name: &str) -> Option<(&'static str, &'static str, usize)> {
    let (op, rest) = name.strip_prefix("CAGARA_")?.split_once('_')?;
    let arity = match op {
        "ADD" => 2,
        "TRUNC" | "PART" => 1,
        _ => return None,
    };
    let (kind, unit) = rest.split_once('_')?;
    let kind = match kind {
        "DATE" => "DATE",
        "TIMESTAMP" => "TIMESTAMP",
        _ => return None,
    };
    let unit = match unit {
        "YEAR" => "YEAR",
        "QUARTER" => "QUARTER",
        "MONTH" => "MONTH",
        "WEEK" => "WEEK",
        "DAY" => "DAY",
        "HOUR" => "HOUR",
        "MINUTE" => "MINUTE",
        "SECOND" => "SECOND",
        "DOW" => "DOW",
        "DOY" => "DOY",
        _ => return None,
    };
    Some((kind, unit, arity))
}

/// `ADD`, `TRUNC` or `PART`, from a name `date_intrinsic` accepted.
pub(super) fn unit_prefix(name: &str) -> &'static str {
    let rest = name.strip_prefix("CAGARA_").unwrap_or(name);
    if rest.starts_with("ADD_") {
        "ADD"
    } else if rest.starts_with("TRUNC_") {
        "TRUNC"
    } else {
        "PART"
    }
}

pub(super) fn add(ts: bool, unit: &str, x: Expr, count: Expr, f: Fam, to: Dialect) -> Option<Expr> {
    // Only a unit that contributes a whole number of days or months: the
    // prelude spells weeks and quarters in terms of these.
    let field = field(unit)?;
    if !ts && !matches!(unit, "DAY" | "MONTH" | "YEAR") {
        return None;
    }
    let count = atomic(count);
    let same = |e: Expr| cast(atomic(e), if ts { timestamp(f) } else { DataType::Date });
    if to == Dialect::ClickHouse {
        return Some(func("dateAdd", vec![kw(unit), count, x]));
    }
    Some(match f {
        // `date + interval` is a timestamp in Postgres: cast back.
        Fam::Ansi => same(bin(
            atomic(x),
            BinaryOperator::Plus,
            bin(
                count,
                BinaryOperator::Multiply,
                Expr::Interval {
                    value: Box::new(s("1")),
                    unit: Some(field),
                },
            ),
        )),
        Fam::Mysql => func(
            "DATE_ADD",
            vec![
                x,
                Expr::Interval {
                    value: Box::new(count),
                    unit: Some(field),
                },
            ],
        ),
        Fam::Sqlite => {
            let plural = format!(" {}s", unit.to_ascii_lowercase());
            let modifier = bin(count, BinaryOperator::Concat, s(&plural));
            let mut args = vec![x, modifier];
            // Past the end of a shorter month: the last day, as elsewhere
            // (Jan 31 + 1 month = Feb 29), not an overflow into the next
            // month. `floor` needs SQLite 3.46.
            if matches!(unit, "MONTH" | "YEAR") {
                args.push(s("floor"));
            }
            func(if ts { "DATETIME" } else { "DATE" }, args)
        }
        Fam::Duck => {
            let to = format!("TO_{unit}S");
            same(bin(atomic(x), BinaryOperator::Plus, func(&to, vec![count])))
        }
        Fam::Tsql | Fam::Snowflake => func("DATEADD", vec![kw(unit), count, x]),
        // Same type as `x` for dates and timestamps.
        Fam::Trino => func("DATE_ADD", vec![s(&unit.to_ascii_lowercase()), count, x]),
        Fam::Spark => match (ts, unit) {
            (false, "DAY") => func("DATE_ADD", vec![x, count]),
            (false, "MONTH") => func("ADD_MONTHS", vec![x, count]),
            (false, _) => func(
                "ADD_MONTHS",
                vec![x, bin(count, BinaryOperator::Multiply, n("12"))],
            ),
            // make_interval(years, months, weeks, days, hours, mins, secs)
            (true, u) => {
                // A unit without its own slot would silently land in the
                // seconds slot (a `WEEK` becomes a second), so reject it
                // instead; the prelude spells weeks and quarters in terms of
                // days and months.
                let slot = match u {
                    "YEAR" => 0,
                    "MONTH" => 1,
                    "DAY" => 3,
                    "HOUR" => 4,
                    "MINUTE" => 5,
                    "SECOND" => 6,
                    _ => return None,
                };
                let mut args = vec![n("0"); 7];
                args[slot] = count;
                bin(atomic(x), BinaryOperator::Plus, func("MAKE_INTERVAL", args))
            }
        },
        Fam::BigQuery => {
            let iv = Expr::Interval {
                value: Box::new(count),
                unit: Some(field),
            };
            match (ts, unit) {
                (false, _) => func("DATE_ADD", vec![x, iv]),
                // TIMESTAMP_ADD stops at DAY; months and years go via DATETIME.
                (true, "MONTH" | "YEAR") => {
                    let civil = func("DATETIME_ADD", vec![cast(x, DataType::DateTime), iv]);
                    cast(civil, timestamp(f))
                }
                (true, _) => func("TIMESTAMP_ADD", vec![x, iv]),
            }
        }
    })
}

pub(super) fn trunc(ts: bool, unit: &str, x: Expr, f: Fam, to: Dialect) -> Option<Expr> {
    let ok = match unit {
        "YEAR" | "QUARTER" | "MONTH" | "WEEK" => true,
        "DAY" | "HOUR" | "MINUTE" => ts,
        _ => false,
    };
    if !ok {
        return None;
    }
    let ty = || if ts { timestamp(f) } else { DataType::Date };
    if to == Dialect::ClickHouse {
        // `toStartOfWeek` defaults to Sunday; Cagara's weeks start on Monday
        // (ISO), which is the mode argument `1` — measured on 24.8.
        let start = match unit {
            "WEEK" => func("toStartOfWeek", vec![x, n("1")]),
            _ => func(
                &format!(
                    "toStartOf{}",
                    match unit {
                        "YEAR" => "Year",
                        "QUARTER" => "Quarter",
                        "MONTH" => "Month",
                        "DAY" => "Day",
                        "HOUR" => "Hour",
                        "MINUTE" => "Minute",
                        _ => return None,
                    }
                ),
                vec![x],
            ),
        };
        return Some(start);
    }
    Some(match f {
        // Postgres truncates a date as a timestamp: cast back.
        Fam::Ansi | Fam::Duck => cast(func("DATE_TRUNC", vec![s(unit), x]), ty()),
        Fam::Snowflake | Fam::Trino => func("DATE_TRUNC", vec![s(unit), x]),
        // TRUNC keeps a date a date; DATE_TRUNC is for timestamps.
        Fam::Spark if ts => func("DATE_TRUNC", vec![s(unit), x]),
        Fam::Spark => func("TRUNC", vec![x, s(unit)]),
        Fam::Tsql => func(
            "DATETRUNC",
            vec![kw(if unit == "WEEK" { "ISO_WEEK" } else { unit }), x],
        ),
        Fam::BigQuery => {
            let u = kw(if unit == "WEEK" { "ISOWEEK" } else { unit });
            func(
                if ts { "TIMESTAMP_TRUNC" } else { "DATE_TRUNC" },
                vec![x, u],
            )
        }
        Fam::Mysql => {
            let back = |e: Expr| {
                cast(
                    e,
                    if ts {
                        DataType::DateTime
                    } else {
                        DataType::Date
                    },
                )
            };
            match unit {
                // Monday of the ISO week: WEEKDAY is 0 for Monday.
                "WEEK" => back(func(
                    "DATE_SUB",
                    vec![
                        func("DATE", vec![x.clone()]),
                        Expr::Interval {
                            value: Box::new(func("WEEKDAY", vec![x])),
                            unit: Some(DateTimeField::Day),
                        },
                    ],
                )),
                "QUARTER" => {
                    let jan1 = func("MAKEDATE", vec![func("YEAR", vec![x.clone()]), n("1")]);
                    let months = bin(
                        atomic(bin(func("QUARTER", vec![x]), BinaryOperator::Minus, n("1"))),
                        BinaryOperator::Multiply,
                        n("3"),
                    );
                    back(func(
                        "DATE_ADD",
                        vec![
                            jan1,
                            Expr::Interval {
                                value: Box::new(atomic(months)),
                                unit: Some(DateTimeField::Month),
                            },
                        ],
                    ))
                }
                u => {
                    let fmt = match u {
                        "YEAR" => "%Y-01-01",
                        "MONTH" => "%Y-%m-01",
                        "DAY" => "%Y-%m-%d",
                        "HOUR" => "%Y-%m-%d %H:00:00",
                        _ => "%Y-%m-%d %H:%i:00",
                    };
                    back(func("DATE_FORMAT", vec![x, s(fmt)]))
                }
            }
        }
        Fam::Sqlite => {
            let wrap = |mods: Vec<Expr>| {
                let mut args = vec![x.clone()];
                args.extend(mods);
                func(if ts { "DATETIME" } else { "DATE" }, args)
            };
            match unit {
                "YEAR" => wrap(vec![s("start of year")]),
                "MONTH" => wrap(vec![s("start of month")]),
                "DAY" => wrap(vec![s("start of day")]),
                "HOUR" | "MINUTE" => {
                    let fmt = if unit == "HOUR" {
                        "%Y-%m-%d %H:00:00"
                    } else {
                        "%Y-%m-%d %H:%M:00"
                    };
                    func("STRFTIME", vec![s(fmt), x])
                }
                // Back (weekday + 6) % 7 days to Monday (%w is 0 for Sunday).
                "WEEK" => {
                    let dow = cast(func("STRFTIME", vec![s("%w"), x.clone()]), DataType::Int);
                    let back = bin(
                        atomic(bin(dow, BinaryOperator::Plus, n("6"))),
                        BinaryOperator::Modulo,
                        n("7"),
                    );
                    let m = bin(
                        bin(s("-"), BinaryOperator::Concat, atomic(back)),
                        BinaryOperator::Concat,
                        s(" days"),
                    );
                    wrap(vec![s("start of day"), m])
                }
                // Back (month - 1) % 3 months from the start of the month.
                _ => {
                    let month = cast(func("STRFTIME", vec![s("%m"), x.clone()]), DataType::Int);
                    let back = bin(
                        atomic(bin(month, BinaryOperator::Minus, n("1"))),
                        BinaryOperator::Modulo,
                        n("3"),
                    );
                    let m = bin(
                        bin(s("-"), BinaryOperator::Concat, atomic(back)),
                        BinaryOperator::Concat,
                        s(" months"),
                    );
                    wrap(vec![s("start of month"), m])
                }
            }
        }
    })
}

pub(super) fn part(ts: bool, unit: &str, x: Expr, f: Fam) -> Option<Expr> {
    let ok = match unit {
        "YEAR" | "QUARTER" | "MONTH" | "DAY" | "DOW" | "DOY" => true,
        // A date has no time of day, so these three need a timestamp. `SECOND` was
        // in `field` but not in this list, so `second` was unspellable — the prelude
        // could not define it and `secondsBetween` had nothing to build on.
        "HOUR" | "MINUTE" | "SECOND" => ts,
        _ => false,
    };
    if !ok {
        return None;
    }
    let field = match unit {
        "DOW" => DateTimeField::DayOfWeek,
        "DOY" => DateTimeField::DayOfYear,
        u => field(u)?,
    };
    // Every target now has its field's spelling in sqlglot-rust: 0.13.1 added
    // ClickHouse's `toISOWeek`/`toDayOfWeek(x, 2)`/`toDayOfYear`, so the
    // per-family table that used to live here is gone, including the DOW/DOY
    // numbering and SQLite's `STRFTIME` rewrite. PostgreSQL's `EXTRACT` is the
    // one that is still numeric rather than an integer.
    let extracted = Expr::Extract {
        field,
        expr: Box::new(x),
    };
    // PostgreSQL's `EXTRACT` is numeric. SQLite's `%f` second keeps the
    // fractional part, while the language's `second` is an `int`; `%S` (the
    // integer field) was what the old table used, so truncate it here.
    Some(
        if f == Fam::Ansi || (f == Fam::Sqlite && unit == "SECOND") {
            cast(extracted, DataType::Int)
        } else {
            extracted
        },
    )
}

/// A `date` argument, spelled so a strict target accepts it.
///
/// A Cagara string literal in a `date` position is typed `date` by the checker
/// and reaches the backend as a string literal, which Postgres, DuckDB, SQLite
/// and MySQL coerce. Trino, BigQuery and Spark do not: `date_diff('day', d,
/// '2024-03-01')` is *rejected* there rather than coerced —
///
/// ```text
/// Unexpected parameters (varchar(3), date, varchar(10)) for function date_diff
/// ```
///
/// — so the literal is cast where the type is known. A column or any other
/// expression is left alone: it already has its type.
pub(super) fn date_arg(e: Expr, f: Fam) -> Expr {
    let strict = matches!(f, Fam::Trino | Fam::BigQuery | Fam::Spark);
    match e {
        Expr::StringLiteral(_) if strict => cast(e, DataType::Date),
        other => other,
    }
}

/// `date_arg` for the typed `DateDiff`: BigQuery's generator casts both
/// operands itself, so casting one here would only nest another `CAST`.
pub(super) fn diff_arg(e: Expr, f: Fam) -> Expr {
    if matches!(f, Fam::Trino | Fam::Spark) && matches!(e, Expr::StringLiteral(_)) {
        cast(e, DataType::Date)
    } else {
        e
    }
}

/// `CAGARA_DAYS_BETWEEN`: whole days from `a` to `b` as the typed `DATEDIFF`.
///
/// The spelling for each target is upstream's `DateDiff`, not a table here.
/// What stays Cagara's is the `date_arg` cast on each operand: a `date`
/// parameter accepts a string literal, and Trino, BigQuery and Spark do not
/// coerce a bare string in this position.
pub(super) fn days_between(a: Expr, b: Expr) -> Expr {
    Expr::TypedFunction {
        func: TypedFunction::DateDiff {
            start: Box::new(a),
            end: Box::new(b),
            unit: Some(DateTimeField::Day),
        },
        filter: None,
        over: None,
    }
}

pub(super) fn field(unit: &str) -> Option<DateTimeField> {
    Some(match unit {
        "YEAR" => DateTimeField::Year,
        "QUARTER" => DateTimeField::Quarter,
        "MONTH" => DateTimeField::Month,
        "WEEK" => DateTimeField::Week,
        "DAY" => DateTimeField::Day,
        "HOUR" => DateTimeField::Hour,
        "MINUTE" => DateTimeField::Minute,
        "SECOND" => DateTimeField::Second,
        _ => return None,
    })
}

/// The width of a numeric field in the *input* string, for the parse offsets.
///
/// `%j` has a width but is deliberately absent: it names no year, so it is refused
/// for parsing at the front door (`formatting_only_specifier`) rather than being
/// sliced into a date that silently ignores it.
pub(super) fn sqlite_field_width(spec: char) -> Option<usize> {
    match spec {
        'Y' => Some(4),
        'm' | 'd' | 'H' | 'M' | 'S' => Some(2),
        _ => None,
    }
}

pub(super) fn month_name(n: u32, abbrev: bool) -> &'static str {
    const FULL: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let name = FULL[(n as usize).clamp(1, 12) - 1];
    if abbrev {
        &name[..3]
    } else {
        name
    }
}

pub(super) fn day_name(n: u32, abbrev: bool) -> &'static str {
    // `%w` is 0 = Sunday, the order this table is written in.
    const FULL: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let name = FULL[(n as usize) % 7];
    if abbrev {
        match name {
            "Tuesday" => "Tue",
            "Thursday" => "Thu",
            "Saturday" => "Sat",
            _ => &name[..3],
        }
    } else {
        name
    }
}

/// `CASE <scrutinee> WHEN '1' THEN … END` over a fixed name table.
pub(super) fn name_case(scrutinee: Expr, names: impl Fn(u32) -> &'static str, high: u32) -> Expr {
    Expr::Case {
        operand: Some(Box::new(scrutinee)),
        when_clauses: (0..=high)
            .map(|i| {
                (
                    Expr::StringLiteral(i.to_string()),
                    Expr::StringLiteral(names(i).to_string()),
                )
            })
            .collect(),
        else_clause: Some(Box::new(Expr::StringLiteral(String::new()))),
    }
}

/// Concatenate with `||`, which SQLite has had forever (`CONCAT` only from 3.44).
pub(super) fn concat_all(parts: Vec<Expr>, sep: &str) -> Expr {
    let mut it = parts.into_iter();
    let Some(mut out) = it.next() else {
        return s("");
    };
    for part in it {
        if !sep.is_empty() {
            out = bin(atomic(out), BinaryOperator::Concat, s(sep));
        }
        out = bin(atomic(out), BinaryOperator::Concat, atomic(part));
    }
    out
}

/// `formatDate`/`formatTimestamp` on SQLite.
pub(super) fn sqlite_format(fmt: &str, value: &Expr, _timestamp: bool) -> Result<Expr, String> {
    let mut parts: Vec<Expr> = Vec::new();
    let mut literal = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            literal.push(c);
            continue;
        }
        let Some(spec) = chars.next() else {
            return Err(spec_error('%', fmt));
        };
        if spec == '%' {
            literal.push('%');
            continue;
        }
        if !literal.is_empty() {
            parts.push(Expr::StringLiteral(std::mem::take(&mut literal)));
        }
        match spec {
            'Y' | 'm' | 'd' | 'H' | 'M' | 'S' | 'j' => parts.push(func(
                "STRFTIME",
                vec![s(&format!("%{spec}")), value.clone()],
            )),
            'b' | 'B' => {
                let month = func("STRFTIME", vec![s("%m"), value.clone()]);
                parts.push(name_case(
                    cast(month, DataType::Int),
                    |n| month_name(n, spec == 'b'),
                    12,
                ));
            }
            'a' | 'A' => {
                let day = func("STRFTIME", vec![s("%w"), value.clone()]);
                parts.push(name_case(
                    cast(day, DataType::Int),
                    |n| day_name(n, spec == 'a'),
                    6,
                ));
            }
            other => return Err(spec_error(other, fmt)),
        }
    }
    if !literal.is_empty() {
        parts.push(Expr::StringLiteral(literal));
    }
    Ok(concat_all(parts, ""))
}

/// `parseDate`/`parseTimestamp` on SQLite: rebuild the ISO string `DATE()`/`DATETIME()`
/// reads, from fixed-width slices of the input.
///
/// The format is a literal, so each field's position is known at compile time — `%Y%m%d`
/// becomes `SUBSTR(s,1,4) || '-' || SUBSTR(s,5,2) || '-' || SUBSTR(s,7,2)`. A name has
/// no fixed width and is refused, since a name cannot be read back this way.
pub(super) fn slice_parse(
    fmt: &str,
    value: &Expr,
    with_time: bool,
    f: Fam,
) -> Result<Expr, String> {
    let mut offset = 1usize;
    let mut fields: Vec<(char, Expr)> = Vec::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            offset += 1;
            continue;
        }
        let Some(spec) = chars.next() else {
            return Err(spec_error('%', fmt));
        };
        if spec == '%' {
            offset += 1;
            continue;
        }
        let Some(width) = sqlite_field_width(spec) else {
            return Err(format!(
                "`%{spec}` in `{fmt}` cannot be read back on this target, which has no \
                 format parser: `parseDate` rebuilds an ISO string from fixed-width \
                 slices of the input, and only the numeric fields have a width. Use \
                 `%Y %m %d %H %M %S`, or `toDate` on a string that is already ISO"
            ));
        };
        // Both targets slice 1-based with a length; the name differs.
        fields.push((
            spec,
            func(
                if f == Fam::Tsql {
                    "SUBSTRING"
                } else {
                    "SUBSTR"
                },
                vec![value.clone(), n(&offset.to_string()), n(&width.to_string())],
            ),
        ));
        offset += width;
    }
    let at = |want: char, default: &'static str| {
        fields
            .iter()
            .find(|(c, _)| *c == want)
            .map(|(_, e)| e.clone())
            .unwrap_or_else(|| Expr::StringLiteral(default.to_string()))
    };
    let date = concat_all(vec![at('Y', "1970"), at('m', "01"), at('d', "01")], "-");
    let iso = if with_time {
        let time = concat_all(vec![at('H', "00"), at('M', "00"), at('S', "00")], ":");
        bin(
            atomic(date),
            BinaryOperator::Concat,
            atomic(bin(s(" "), BinaryOperator::Concat, atomic(time))),
        )
    } else {
        date
    };
    // `CAST(iso AS DATE)`: SQLite's `DATE()`/`DATETIME()` and T-SQL's `CAST` both read
    // an ISO string, and both answer NULL/raise on a bad one the way the target's own
    // parser would.
    Ok(match f {
        Fam::Tsql => cast(
            iso,
            if with_time {
                timestamp(f)
            } else {
                DataType::Date
            },
        ),
        _ => func(if with_time { "DATETIME" } else { "DATE" }, vec![iso]),
    })
}

/// The shared "not a specifier this language translates" message.
pub(super) fn spec_error(spec: char, fmt: &str) -> String {
    format!(
        "`%{spec}` in `{fmt}` is not a format specifier this language translates; the \
         supported ones are `%Y` (year), `%m` (month), `%d` (day), `%H` (hour), \
         `%M` (minute), `%S` (second), `%b`/`%B` (month name), `%a`/`%A` (weekday \
         name), `%j` (day of year) and `%%` for a percent"
    )
}

/// A `SelectStatement` with every optional clause empty.
///
/// The crate's AST has no `Default` impl, and the reversal below needs three of these,
/// so the field list is written once here rather than three times inline.
pub(super) fn empty_select() -> SelectStatement {
    SelectStatement {
        comments: Vec::new(),
        ctes: Vec::new(),
        distinct: false,
        top: None,
        columns: Vec::new(),
        from: None,
        joins: Vec::new(),
        where_clause: None,
        group_by: Vec::new(),
        having: None,
        order_by: Vec::new(),
        limit: None,
        offset: None,
        fetch_first: None,
        qualify: None,
        window_definitions: Vec::new(),
        query_options: None,
    }
}

pub(super) fn sqlite_reverse(text: Expr) -> Expr {
    let i = Expr::Column {
        table: None,
        name: "i".into(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let acc = Expr::Column {
        table: None,
        name: "acc".into(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let from_reversed = FromClause {
        source: TableSource::Table(TableRef {
            catalog: None,
            schema: None,
            name: "reversed".into(),
            alias: None,
            temporal: None,
            name_quote_style: QuoteStyle::None,
            alias_quote_style: QuoteStyle::None,
        }),
    };
    let seed = SelectStatement {
        columns: vec![
            SelectItem::Expr {
                expr: func("CAGARA_LENGTH", vec![text.clone()]),
                alias: Some("i".into()),
                alias_quote_style: QuoteStyle::None,
            },
            SelectItem::Expr {
                expr: s(""),
                alias: Some("acc".into()),
                alias_quote_style: QuoteStyle::None,
            },
        ],
        ..empty_select()
    };
    let step = SelectStatement {
        columns: vec![
            SelectItem::Expr {
                expr: bin(atomic(i.clone()), BinaryOperator::Minus, n("1")),
                alias: None,
                alias_quote_style: QuoteStyle::None,
            },
            SelectItem::Expr {
                expr: bin(
                    atomic(acc.clone()),
                    BinaryOperator::Concat,
                    atomic(func("SUBSTR", vec![text, atomic(i.clone()), n("1")])),
                ),
                alias: None,
                alias_quote_style: QuoteStyle::None,
            },
        ],
        from: Some(from_reversed.clone()),
        where_clause: Some(bin(atomic(i.clone()), BinaryOperator::GtEq, n("1"))),
        ..empty_select()
    };
    let recursion = Statement::SetOperation(SetOperationStatement {
        comments: Vec::new(),
        op: SetOperationType::Union,
        all: true,
        left: Box::new(Statement::Select(seed)),
        right: Box::new(Statement::Select(step)),
        order_by: Vec::new(),
        limit: None,
        offset: None,
        query_options: None,
    });
    let body = SelectStatement {
        ctes: vec![Cte {
            name: "reversed".into(),
            name_quote_style: QuoteStyle::None,
            columns: vec!["i".into(), "acc".into()],
            query: Box::new(recursion),
            materialized: None,
            recursive: true,
        }],
        columns: vec![SelectItem::Expr {
            expr: acc,
            alias: None,
            alias_quote_style: QuoteStyle::None,
        }],
        from: Some(from_reversed),
        where_clause: Some(bin(atomic(i), BinaryOperator::Eq, n("0"))),
        ..empty_select()
    };
    // An empty string has no characters to walk, and `LENGTH('') = 0` would seed
    // `i = 0` and return the empty accumulator anyway — but the subquery is skipped
    // for it rather than executed, which keeps a `'' -> ''` case cheap and obvious.
    Expr::Subquery(Box::new(Statement::Select(body)))
}
