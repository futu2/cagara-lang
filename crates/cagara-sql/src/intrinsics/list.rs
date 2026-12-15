//! List, array and JSON-facing intrinsics: ordered aggregation, lambda lowering, and the target refusals.

use super::*;

/// `listMap` / `listFilter` on a target that can run a lambda over a list.
///
/// DuckDB has `list_transform`/`list_filter` with a real lambda. PostgreSQL has
/// no lambda, so the same operation is a scalar subquery over the list's
/// subscripts, ordered by index: `COALESCE((SELECT array_agg(body ORDER BY i)
/// FROM generate_subscripts(xs, 1) AS i), '{}')`, where `i` is a name chosen
/// not to collide with a column of the body or the list. `generate_subscripts` is what
/// keeps the result in the input's order, which a bare `unnest` does not
/// promise. The empty list is `array_agg`'s NULL coalesced with PostgreSQL's
/// untyped empty-array literal; the outer type comes from the other branch.
///
/// Anything else refuses. A lambda is not a spelling that can be emulated with
/// text, so a target without one gets a message naming the targets that have it
/// rather than SQL its parser would reject.
pub(super) fn list_lambda(
    f: Fam,
    to: Dialect,
    list: Expr,
    body: Expr,
    param: String,
    index: String,
    filter: bool,
) -> Option<Expr> {
    match f {
        Fam::Duck => Some(func(
            if filter {
                "list_filter"
            } else {
                "list_transform"
            },
            vec![list, duckdb_lambda(param, body)],
        )),
        // Trino/Presto/Athena and Spark/Databricks use the arrow lambda with
        // `transform`/`filter`, which sqlglot's `Expr::Lambda` already renders.
        // ClickHouse has the same lambda but the function names and argument
        // order are its own: `arrayMap(x -> body, xs)`.
        Fam::Trino | Fam::Spark => Some(func(
            if filter { "filter" } else { "transform" },
            vec![
                list,
                Expr::Lambda {
                    params: vec![param],
                    body: Box::new(body),
                },
            ],
        )),
        Fam::Ansi if matches!(to, Dialect::ClickHouse) => Some(func(
            if filter { "arrayFilter" } else { "arrayMap" },
            vec![
                Expr::Lambda {
                    params: vec![param],
                    body: Box::new(body),
                },
                list,
            ],
        )),
        // BigQuery has no lambda, but an array subquery binds the element just
        // as one would: `ARRAY(SELECT body FROM UNNEST(xs) AS x)`. The body may
        // read the enclosing row, which is a correlated reference inside the
        // subquery, and the empty list becomes an empty array. sqlglot has no
        // node for `ARRAY(subquery)`, so a marker carries it to `finalize`.
        Fam::BigQuery => Some(bigquery_list_subquery(
            list, body, param, index, filter, false,
        )),
        // ANSI has no lambda, but it does have `UNNEST ... WITH ORDINALITY` and
        // `ARRAY_AGG`: the element is a column of the nested table, and the
        // ordinality column keeps the input order. The empty list is the
        // standard empty-array constructor. sqlglot cannot express the column
        // list of the UNNEST, so a marker carries it to `finalize`.
        Fam::Ansi
            if matches!(
                to,
                Dialect::Ansi | Dialect::Materialize | Dialect::RisingWave
            ) =>
        {
            // Materialize and RisingWave are PostgreSQL-flavoured, so their
            // empty array is the untyped `'{}'` literal rather than ANSI's
            // `ARRAY[]`.
            let empty = if to == Dialect::Ansi {
                Expr::ArrayLiteral(Vec::new())
            } else {
                Expr::StringLiteral("{}".into())
            };
            Some(ansi_list_lambda(list, body, param, index, filter, empty))
        }
        Fam::Ansi if matches!(to, Dialect::Postgres) => {
            let index_column = Expr::Column {
                table: None,
                name: index.clone(),
                quote_style: QuoteStyle::None,
                table_quote_style: QuoteStyle::None,
            };
            // `xs[i]` binds tighter than a binary operator: the list may be
            // `a || b`, and an unwrapped index would subscript only `b`. The
            // same parenthesisation `listAt` needs, for the same reason.
            let element = Expr::ArrayIndex {
                expr: Box::new(atomic(list.clone())),
                index: Box::new(index_column.clone()),
            };
            let body = replace_column(body, &param, &element);
            let value = if filter { element } else { body.clone() };
            let aggregate = Expr::Function {
                name: "ARRAY_AGG".into(),
                args: vec![value],
                distinct: false,
                filter: None,
                over: None,
                order_by: vec![OrderByItem {
                    expr: index_column,
                    ascending: true,
                    nulls_first: None,
                }],
                within_group: false,
            };
            let select = SelectStatement {
                comments: Vec::new(),
                ctes: Vec::new(),
                distinct: false,
                top: None,
                columns: vec![SelectItem::Expr {
                    expr: aggregate,
                    alias: None,
                    alias_quote_style: QuoteStyle::None,
                }],
                from: Some(FromClause {
                    source: TableSource::TableFunction {
                        name: "GENERATE_SUBSCRIPTS".into(),
                        args: vec![list, Expr::Number("1".into())],
                        alias: Some(index),
                        alias_quote_style: QuoteStyle::None,
                    },
                }),
                joins: Vec::new(),
                where_clause: filter.then_some(body),
                group_by: Vec::new(),
                having: None,
                order_by: Vec::new(),
                limit: None,
                offset: None,
                fetch_first: None,
                qualify: None,
                window_definitions: Vec::new(),
                query_options: None,
            };
            Some(Expr::Coalesce(vec![
                Expr::Subquery(Box::new(Statement::Select(select))),
                Expr::StringLiteral("{}".into()),
            ]))
        }
        _ => None,
    }
}

/// BigQuery's spelling of the language's NULLS LAST for an aggregate's
/// `ORDER BY`: the clause is not accepted inside `ARRAY_AGG`, an ascending key
/// defaults to NULLS FIRST, and a descending one already defaults to NULLS
/// LAST. An ascending key therefore gets `key IS NULL ASC` ahead of it; a
/// descending key only loses the unsupported clause.
pub(super) fn bigquery_ordered_keys(keys: Vec<OrderByItem>) -> Vec<OrderByItem> {
    let mut out = Vec::with_capacity(keys.len() * 2);
    for mut key in keys {
        key.nulls_first = None;
        if key.ascending {
            out.push(OrderByItem {
                expr: Expr::IsNull {
                    expr: Box::new(key.expr.clone()),
                    negated: false,
                },
                ascending: true,
                nulls_first: None,
            });
        }
        out.push(key);
    }
    out
}

/// `listMap` / `listFilter` / `listFlatMap` on BigQuery, which has no lambda
/// but does have array subqueries. `UNNEST`'s range variable is the bind: the
/// body's symbolic element becomes a column of the subquery, and the enclosing
/// row is still visible as a correlated reference.
///
/// ```text
/// listMap      -> ARRAY(SELECT body FROM UNNEST(xs) AS x)
/// listFilter   -> ARRAY(SELECT x FROM UNNEST(xs) AS x WHERE body)
/// listFlatMap  -> ARRAY(SELECT y FROM UNNEST(xs) AS x, UNNEST(body) AS y)
/// ```
///
/// An empty list gives an empty array, not NULL, which is what the language's
/// list functions promise. The second `UNNEST` of a flat map is a correlated
/// comma join in GoogleSQL: the array it expands may read the outer element.
/// sqlglot renders an expression subquery as `(SELECT …)` and has no
/// `ARRAY(subquery)` node, so the call is a marker that `finalize` rewrites.
pub(super) fn bigquery_list_subquery(
    list: Expr,
    body: Expr,
    param: String,
    index: String,
    filter: bool,
    flat_map: bool,
) -> Expr {
    let column = |name: &str| Expr::Column {
        table: None,
        name: name.to_string(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let unnest = |expr: Expr, alias: String| TableSource::Unnest {
        expr: Box::new(expr),
        alias: Some(alias),
        alias_quote_style: QuoteStyle::None,
        with_offset: false,
    };
    let (item, where_clause, joins) = if flat_map {
        (
            column(&index),
            None,
            vec![JoinClause {
                join_type: JoinType::Cross,
                table: unnest(body, index),
                on: None,
                using: Vec::new(),
            }],
        )
    } else if filter {
        (column(&param), Some(body), Vec::new())
    } else {
        (body, None, Vec::new())
    };
    let select = SelectStatement {
        comments: Vec::new(),
        ctes: Vec::new(),
        distinct: false,
        top: None,
        columns: vec![SelectItem::Expr {
            expr: item,
            alias: None,
            alias_quote_style: QuoteStyle::None,
        }],
        from: Some(FromClause {
            source: unnest(list, param),
        }),
        joins,
        where_clause,
        group_by: Vec::new(),
        having: None,
        order_by: Vec::new(),
        limit: None,
        offset: None,
        fetch_first: None,
        qualify: None,
        window_definitions: Vec::new(),
        query_options: None,
    };
    func(
        "CAGARA_BQ_ARRAY_SUBQUERY",
        vec![Expr::Subquery(Box::new(Statement::Select(select)))],
    )
}

/// `arrayAggBy` on ClickHouse.
///
/// `groupArray(tuple(value, key…))` keeps the rows; the keys select the order and
/// a tuple of them is lexicographic. A key list that is all ascending is one
/// `arraySort`; all descending is one `arrayReverseSort` with a leading
/// `isNotNull` flag per key, because the reverse would otherwise put the NULLs
/// (which ClickHouse sorts last ascending) first.
///
/// A mixed `asc`/`desc` list cannot be one sort, and ClickHouse has no comparator
/// form. It is still expressible as **ranks**: each key's distinct non-null
/// values are sorted, and every element gets its 1-based position there — negated
/// for a descending key — with an `isNull` flag ahead of it so NULLs stay last.
/// One `arraySort` over the tuple of ranks then orders all keys at once. The rank
/// arrays are passed as extra arguments to `arraySort`, so the lambda never sees
/// the value tuple and no key expression is evaluated per comparison.
pub(super) fn clickhouse_ordered_array(value: &Expr, keys: &[OrderByItem]) -> Expr {
    let mut tuple_items = vec![value.clone()];
    tuple_items.extend(keys.iter().map(|k| k.expr.clone()));
    let grouped = func("groupArray", vec![func("tuple", tuple_items)]);

    let ascending = keys.iter().filter(|k| k.ascending).count();
    let descending = keys.len() - ascending;
    if ascending > 0 && descending > 0 {
        return clickhouse_ranked_array(&grouped, keys);
    }
    let descending = descending > 0;

    let field = |n: usize| tuple_element(col("x"), n);
    let key_items: Vec<Expr> = (0..keys.len())
        .flat_map(|i| {
            let key = field(i + 2);
            if descending {
                vec![func("isNotNull", vec![key.clone()]), key]
            } else {
                vec![key]
            }
        })
        .collect();
    let sort_key = if key_items.len() == 1 {
        // A one-key ascending list sorts on the value itself; the descending
        // form added its `isNotNull` flag, so it takes the tuple branch.
        key_items.into_iter().next().expect("one key")
    } else {
        func("tuple", key_items)
    };
    let sorted = func(
        if descending {
            "arrayReverseSort"
        } else {
            "arraySort"
        },
        vec![
            Expr::Lambda {
                params: vec!["x".into()],
                body: Box::new(sort_key),
            },
            grouped,
        ],
    );
    func(
        "arrayMap",
        vec![
            Expr::Lambda {
                params: vec!["x".into()],
                body: Box::new(field(1)),
            },
            sorted,
        ],
    )
}

/// The mixed-direction half of [`clickhouse_ordered_array`].
///
/// For key `i`, `values` is the key's column in group order, `distinct` is its
/// sorted distinct non-null values, and `ranks` replaces each value with
/// `(isNull, ±indexOf(distinct, value))`. `+` is ascending and `-` descending, so
/// comparing the rank tuples sorts in the requested directions and keeps NULLs
/// last. Ties are equal key tuples, where SQL leaves the order unspecified.
///
/// `distinct` is handed to the ranking `arrayMap` as a second array — repeated
/// once per element by `arrayResize` — rather than closed over. The lambda then
/// reads only its own parameters, so no column of the group can be shadowed and
/// the distinct array is not rebuilt for every element.
pub(super) fn clickhouse_ranked_array(grouped: &Expr, keys: &[OrderByItem]) -> Expr {
    let mut args = vec![grouped.clone()];
    let mut params = vec!["x".to_string()];
    for (i, key) in keys.iter().enumerate() {
        let values = func(
            "arrayMap",
            vec![
                Expr::Lambda {
                    params: vec!["x".into()],
                    body: Box::new(tuple_element(col("x"), i + 2)),
                },
                grouped.clone(),
            ],
        );
        let non_null = func(
            "arrayFilter",
            vec![
                Expr::Lambda {
                    params: vec!["x".into()],
                    body: Box::new(func("isNotNull", vec![col("x")])),
                },
                values.clone(),
            ],
        );
        let distinct = func("arraySort", vec![func("arrayDistinct", vec![non_null])]);
        let rank = func("toInt64", vec![func("indexOf", vec![col("d"), col("x")])]);
        let rank = if key.ascending { rank } else { neg(rank) };
        // `isNull` ahead of the rank keeps a NULL last in either direction,
        // without asking the rank of a value that has no position.
        let rank = func(
            "if",
            vec![
                Expr::IsNull {
                    expr: Box::new(col("x")),
                    negated: false,
                },
                func("tuple", vec![n("1"), n("0")]),
                func("tuple", vec![n("0"), rank]),
            ],
        );
        let repeated = func(
            "arrayResize",
            vec![
                func("array", vec![distinct.clone()]),
                func("length", vec![grouped.clone()]),
                distinct,
            ],
        );
        args.push(func(
            "arrayMap",
            vec![
                Expr::Lambda {
                    params: vec!["x".into(), "d".into()],
                    body: Box::new(rank),
                },
                values,
                repeated,
            ],
        ));
        params.push(format!("r{i}"));
    }

    // The first lambda argument is the value tuple itself; it is not read, but
    // `arraySort` requires one parameter per array.
    let rank_tuple = func(
        "tuple",
        (0..keys.len()).map(|i| col(&format!("r{i}"))).collect(),
    );
    let sorted = func(
        "arraySort",
        std::iter::once(Expr::Lambda {
            params,
            body: Box::new(rank_tuple),
        })
        .chain(args)
        .collect(),
    );
    func(
        "arrayMap",
        vec![
            Expr::Lambda {
                params: vec!["x".into()],
                body: Box::new(tuple_element(col("x"), 1)),
            },
            sorted,
        ],
    )
}

/// A bare column reference, used for lambda parameters and the value slot.
pub(super) fn col(name: &str) -> Expr {
    Expr::Column {
        table: None,
        name: name.to_string(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    }
}

/// `tupleElement(e, index)`, with the 1-based index SQL uses.
pub(super) fn tuple_element(e: Expr, index: usize) -> Expr {
    func("tupleElement", vec![e, Expr::Number(index.to_string())])
}

/// `arrayAggBy` on Spark, where `collect_list` has no `ORDER BY`.
///
/// The rows are collected as `named_struct('v', value, 'k0', key0, …)`, sorted
/// with `array_sort` and a comparator that walks the keys in order and treats
/// NULL as larger (the language's NULLS LAST in both directions), then projected
/// back to `v`.
pub(super) fn spark_ordered_array(value: &Expr, keys: &[OrderByItem]) -> Expr {
    let mut fields = vec![Expr::StringLiteral("v".into()), value.clone()];
    for (i, key) in keys.iter().enumerate() {
        fields.push(Expr::StringLiteral(format!("k{i}")));
        fields.push(key.expr.clone());
    }
    let collected = func("collect_list", vec![func("named_struct", fields)]);

    let mut arms = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        let cmp = spark_key_comparison(i, key.ascending);
        arms.push((bin(atomic(cmp.clone()), BinaryOperator::Neq, n("0")), cmp));
    }
    let comparator = Expr::Case {
        operand: None,
        when_clauses: arms,
        else_clause: Some(Box::new(n("0"))),
    };
    let sorted = func(
        "array_sort",
        vec![
            collected,
            Expr::Lambda {
                params: vec!["a".into(), "b".into()],
                body: Box::new(comparator),
            },
        ],
    );
    func(
        "transform",
        vec![
            sorted,
            Expr::Lambda {
                params: vec!["x".into()],
                body: Box::new(Expr::Column {
                    table: Some("x".into()),
                    name: "v".into(),
                    quote_style: QuoteStyle::None,
                    table_quote_style: QuoteStyle::None,
                }),
            },
        ],
    )
}

/// One key's comparison for [`spark_ordered_array`]: NULLS LAST in both
/// directions, then the value in the requested direction.
pub(super) fn spark_key_comparison(index: usize, ascending: bool) -> Expr {
    let key = |side: &str| Expr::Column {
        table: Some(side.into()),
        name: format!("k{index}"),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let null = |e: &Expr| Expr::IsNull {
        expr: Box::new(e.clone()),
        negated: false,
    };
    let (left, right) = (key("a"), key("b"));
    let (lt, gt) = if ascending { ("-1", "1") } else { ("1", "-1") };
    Expr::Case {
        operand: None,
        when_clauses: vec![
            (bin(null(&left), BinaryOperator::And, null(&right)), n("0")),
            (null(&left), n("1")),
            (null(&right), n("-1")),
            (bin(left.clone(), BinaryOperator::Lt, right.clone()), n(lt)),
            (bin(left, BinaryOperator::Gt, right), n(gt)),
        ],
        else_clause: Some(Box::new(n("0"))),
    }
}

/// A DuckDB lambda, as a marker the post-generation pass rewrites.
///
/// DuckDB 2's lambda syntax is `lambda x: body`; sqlglot 0.13 writes the
/// deprecated `x -> body` for every target and has no dialect hook for it.
/// Rather than vendor the parser for one rendering, the backend builds a
/// uniquely named call — `CAGARA_LAMBDA(x, body)` — and [`crate::dialect::finalize`]
/// rewrites that call to the syntax DuckDB actually reads. The marker is in the
/// internal `CAGARA_*` namespace, which a user template cannot reach (an unknown
/// intrinsic is refused), so no user SQL can be rewritten by accident.
pub(super) fn duckdb_lambda(param: String, body: Expr) -> Expr {
    func(
        "CAGARA_LAMBDA",
        vec![
            Expr::Column {
                table: None,
                name: param,
                quote_style: QuoteStyle::None,
                table_quote_style: QuoteStyle::None,
            },
            body,
        ],
    )
}

/// Replace every occurrence of the lambda parameter `param` with `value`.
///
/// Used only by the PostgreSQL lowering, which has no lambda: the body is
/// written against the element name and then read through the list's index.
pub(super) fn replace_column(e: Expr, param: &str, value: &Expr) -> Expr {
    crate::stage::try_transform_deep(e, &|e| match &e {
        Expr::Column {
            table: None, name, ..
        } if name == param => Ok(value.clone()),
        // A nested list lambda binds its own element under a name this
        // normalization made unique, so the outer name cannot occur inside it.
        // Keeping it whole also avoids rewriting a shadowed binder by accident.
        Expr::Lambda { .. } => Ok(e),
        _ => Ok(e),
    })
    .expect("replacing a column never fails")
}

/// `listToJson`: the target's constructor for a JSON array value.
pub(super) fn list_to_json(to: Dialect, list: Expr) -> Option<Expr> {
    match to {
        Dialect::Postgres | Dialect::Materialize | Dialect::RisingWave => {
            Some(func("to_jsonb", vec![list]))
        }
        Dialect::DuckDb => Some(func("to_json", vec![list])),
        Dialect::BigQuery => Some(func("TO_JSON", vec![list])),
        Dialect::Trino | Dialect::Presto | Dialect::Athena => Some(cast(list, DataType::Json)),
        Dialect::Spark | Dialect::Databricks => Some(func("to_json", vec![list])),
        Dialect::ClickHouse => Some(func("toJSONString", vec![list])),
        _ => None,
    }
}

/// `jsonToList`: the target's spelling for "an array of JSON values, or NULL if
/// this is not an array".
pub(super) fn json_to_list(to: Dialect, value: Expr) -> Option<Expr> {
    match to {
        Dialect::Postgres | Dialect::Materialize | Dialect::RisingWave => {
            let elements = Expr::Function {
                name: "jsonb_array_elements".into(),
                args: vec![value.clone()],
                distinct: false,
                filter: None,
                over: None,
                order_by: Vec::new(),
                within_group: false,
            };
            let select = SelectStatement {
                comments: Vec::new(),
                ctes: Vec::new(),
                distinct: false,
                top: None,
                columns: vec![SelectItem::Expr {
                    expr: elements,
                    alias: None,
                    alias_quote_style: QuoteStyle::None,
                }],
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
            };
            let array = func(
                "CAGARA_ARRAY_SUBQUERY",
                vec![Expr::Subquery(Box::new(Statement::Select(select)))],
            );
            Some(case(
                bin(
                    func("jsonb_typeof", vec![value]),
                    BinaryOperator::Eq,
                    s("array"),
                ),
                array,
                Expr::Null,
            ))
        }
        Dialect::DuckDb => Some(case(
            bin(
                func("json_type", vec![value.clone()]),
                BinaryOperator::Eq,
                s("ARRAY"),
            ),
            // `json_extract(..., '$[*]')` already answers `JSON[]`; DuckDB
            // does not read sqlglot's generic `ARRAY<JSON>` spelling.
            func("json_extract", vec![value, s("$[*]")]),
            Expr::Null,
        )),
        Dialect::BigQuery => Some(func(
            "IF",
            vec![
                bin(
                    func("JSON_TYPE", vec![value.clone()]),
                    BinaryOperator::Eq,
                    s("ARRAY"),
                ),
                func("JSON_QUERY_ARRAY", vec![value]),
                Expr::Null,
            ],
        )),
        Dialect::Trino | Dialect::Presto | Dialect::Athena => Some(case(
            Expr::IsNull {
                expr: Box::new(func("json_array_length", vec![value.clone()])),
                negated: true,
            },
            cast(value, DataType::Unknown("ARRAY(JSON)".into())),
            Expr::Null,
        )),
        _ => None,
    }
}

/// The refusal for a JSON-facing list function on a target whose JSON support
/// cannot express it. A target with no list type is refused earlier, by
/// [`list_refusal`].
pub(super) fn json_refusal(name: &str, to: Dialect) -> Option<String> {
    if !has_list(to) {
        return None;
    }
    let target = crate::dialect::name(to);
    match name {
        "CAGARA_LIST_TO_JSON" => matches!(to, Dialect::Ansi).then(|| {
            format!(
                "`listToJson` needs a target with a JSON value type; PostgreSQL, DuckDB, \
                 Trino, Spark, ClickHouse, BigQuery, Materialize and RisingWave have one, \
                 and `{target}` does not"
            )
        }),
        "CAGARA_JSON_TO_LIST" => matches!(
            to,
            Dialect::Ansi | Dialect::Spark | Dialect::Databricks | Dialect::ClickHouse
        )
        .then(|| {
            format!(
                "`jsonToList` needs a target with a JSON value type that can be NULL; \
                 PostgreSQL, DuckDB, Trino, BigQuery, Materialize and RisingWave can, \
                 and `{target}` cannot. Spark/Databricks keep JSON as text, ClickHouse \
                 cannot hold a NULL array, and ANSI has no JSON value; `listToJson` \
                 still works where a JSON value exists"
            )
        }),
        _ => None,
    }
}

/// The message a dialect without an array type gives. A `list` has no SQL type
/// there, and pretending it is JSON text would change the type without saying
/// so.
///
/// The target is named: a refusal is advice, and advice that does not say which
/// `--dialect` produced it leaves the reader guessing which of their flags to change.
pub(super) fn no_list(name: &str, d: Dialect) -> String {
    format!(
        "`{name}` needs a dialect with an array type, and `{}` has none; \
         `list` values need ANSI, PostgreSQL, DuckDB, Trino, Presto, Athena, Spark, \
         Databricks, ClickHouse or BigQuery",
        crate::dialect::name(d)
    )
}

/// `listFlatMap` on a target with a native flatten of an array of arrays.
pub(super) fn list_flatmap(
    f: Fam,
    to: Dialect,
    list: Expr,
    body: Expr,
    param: String,
    index: String,
) -> Option<Expr> {
    match f {
        Fam::Duck => Some(func(
            "flatten",
            vec![func(
                "list_transform",
                vec![list, duckdb_lambda(param, body)],
            )],
        )),
        Fam::Trino | Fam::Spark => Some(func(
            "flatten",
            vec![func(
                "transform",
                vec![
                    list,
                    Expr::Lambda {
                        params: vec![param],
                        body: Box::new(body),
                    },
                ],
            )],
        )),
        Fam::Ansi if matches!(to, Dialect::ClickHouse) => Some(func(
            "arrayFlatten",
            vec![func(
                "arrayMap",
                vec![
                    Expr::Lambda {
                        params: vec![param],
                        body: Box::new(body),
                    },
                    list,
                ],
            )],
        )),
        // The same array subquery, with the body's list expanded by a second,
        // correlated `UNNEST`: `ARRAY(SELECT y FROM UNNEST(xs) AS x,
        // UNNEST(body) AS y)`. Comma joins are correlated in GoogleSQL, so the
        // inner array may read the element of the outer one.
        Fam::BigQuery => Some(bigquery_list_subquery(
            list, body, param, index, false, true,
        )),
        // The same two ordered UNNESTs as PostgreSQL, but in the standard
        // spelling: the outer one carries the ordinality of the original list
        // and the inner one the order within each returned list.
        Fam::Ansi
            if matches!(
                to,
                Dialect::Ansi | Dialect::Materialize | Dialect::RisingWave
            ) =>
        {
            let empty = if to == Dialect::Ansi {
                Expr::ArrayLiteral(Vec::new())
            } else {
                Expr::StringLiteral("{}".into())
            };
            Some(ansi_list_flatmap(list, body, param, index, empty))
        }
        // PostgreSQL has no flatten, but it has ordered UNNEST. The mapped
        // array is built as in `listMap`; `WITH ORDINALITY` gives the order the
        // flatten has to keep, and the marker is rewritten in `finalize`
        // because sqlglot's `TableSource::Unnest` has no ordinality column.
        Fam::Ansi if matches!(to, Dialect::Postgres) => {
            let mapped = pg_list_map(list, body, &param, &index);
            let aggregate = Expr::Function {
                name: "ARRAY_AGG".into(),
                args: vec![Expr::Column {
                    table: None,
                    name: "v".into(),
                    quote_style: QuoteStyle::None,
                    table_quote_style: QuoteStyle::None,
                }],
                distinct: false,
                filter: None,
                over: None,
                order_by: vec![OrderByItem {
                    expr: Expr::Column {
                        table: None,
                        name: "ord".into(),
                        quote_style: QuoteStyle::None,
                        table_quote_style: QuoteStyle::None,
                    },
                    ascending: true,
                    nulls_first: None,
                }],
                within_group: false,
            };
            let select = SelectStatement {
                comments: Vec::new(),
                ctes: Vec::new(),
                distinct: false,
                top: None,
                columns: vec![SelectItem::Expr {
                    expr: aggregate,
                    alias: None,
                    alias_quote_style: QuoteStyle::None,
                }],
                from: Some(FromClause {
                    source: TableSource::TableFunction {
                        name: "CAGARA_PG_UNNEST_ORD".into(),
                        args: vec![mapped],
                        alias: None,
                        alias_quote_style: QuoteStyle::None,
                    },
                }),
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
            };
            Some(Expr::Coalesce(vec![
                Expr::Subquery(Box::new(Statement::Select(select))),
                Expr::StringLiteral("{}".into()),
            ]))
        }
        _ => None,
    }
}

/// The mapped array for a PostgreSQL list function: one `ARRAY_AGG` over the
/// list's indexes, ordered by index, with the empty array as the no-row branch.
pub(super) fn pg_list_map(list: Expr, body: Expr, param: &str, index: &str) -> Expr {
    let index_column = Expr::Column {
        table: None,
        name: index.to_string(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let element = Expr::ArrayIndex {
        expr: Box::new(atomic(list.clone())),
        index: Box::new(index_column.clone()),
    };
    let body = replace_column(body, param, &element);
    let aggregate = Expr::Function {
        name: "ARRAY_AGG".into(),
        args: vec![body],
        distinct: false,
        filter: None,
        over: None,
        order_by: vec![OrderByItem {
            expr: index_column,
            ascending: true,
            nulls_first: None,
        }],
        within_group: false,
    };
    let select = SelectStatement {
        comments: Vec::new(),
        ctes: Vec::new(),
        distinct: false,
        top: None,
        columns: vec![SelectItem::Expr {
            expr: aggregate,
            alias: None,
            alias_quote_style: QuoteStyle::None,
        }],
        from: Some(FromClause {
            source: TableSource::TableFunction {
                name: "GENERATE_SUBSCRIPTS".into(),
                args: vec![list, Expr::Number("1".into())],
                alias: Some(index.to_string()),
                alias_quote_style: QuoteStyle::None,
            },
        }),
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
    };
    Expr::Coalesce(vec![
        Expr::Subquery(Box::new(Statement::Select(select))),
        Expr::StringLiteral("{}".into()),
    ])
}

/// `listMap` / `listFilter` on ANSI: a scalar subquery over
/// `UNNEST(list) WITH ORDINALITY`, aggregating in index order.
///
/// ANSI has no lambda, but the element is a column of the nested table and the
/// ordinality column is the order. The empty list is the empty-array
/// constructor, because `ARRAY_AGG` returns NULL on no rows. The UNNEST's column
/// list is the part sqlglot's table function cannot express, so a marker carries
/// it to `finalize`.
pub(super) fn ansi_list_lambda(
    list: Expr,
    body: Expr,
    param: String,
    index: String,
    filter: bool,
    empty: Expr,
) -> Expr {
    let element = Expr::Column {
        table: Some("cagara_unnest".into()),
        name: param.clone(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let order = Expr::Column {
        table: Some("cagara_unnest".into()),
        name: index.clone(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let (value, where_clause) = if filter {
        (element, Some(body))
    } else {
        (body, None)
    };
    let source = TableSource::TableFunction {
        name: "CAGARA_ANSI_UNNEST".into(),
        args: vec![list, Expr::StringLiteral(param), Expr::StringLiteral(index)],
        alias: None,
        alias_quote_style: QuoteStyle::None,
    };
    ansi_list_aggregate(value, vec![order], source, where_clause, empty)
}

/// `listFlatMap` on ANSI: the outer list's ordinality, then each returned list's
/// ordinality, is the flattened order.
pub(super) fn ansi_list_flatmap(
    list: Expr,
    body: Expr,
    param: String,
    index: String,
    empty: Expr,
) -> Expr {
    let inner_elem = format!("{index}_elem");
    let inner_ord = format!("{index}_ord");
    let value = Expr::Column {
        table: Some("cagara_unnest_inner".into()),
        name: inner_elem,
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    };
    let order = vec![
        Expr::Column {
            table: Some("cagara_unnest".into()),
            name: index.clone(),
            quote_style: QuoteStyle::None,
            table_quote_style: QuoteStyle::None,
        },
        Expr::Column {
            table: Some("cagara_unnest_inner".into()),
            name: inner_ord,
            quote_style: QuoteStyle::None,
            table_quote_style: QuoteStyle::None,
        },
    ];
    let source = TableSource::TableFunction {
        name: "CAGARA_ANSI_UNNEST_FLAT".into(),
        args: vec![
            list,
            body,
            Expr::StringLiteral(param),
            Expr::StringLiteral(index),
        ],
        alias: None,
        alias_quote_style: QuoteStyle::None,
    };
    ansi_list_aggregate(value, order, source, None, empty)
}

/// The ordered aggregate both ANSI list functions share.
pub(super) fn ansi_list_aggregate(
    value: Expr,
    order: Vec<Expr>,
    source: TableSource,
    where_clause: Option<Expr>,
    empty: Expr,
) -> Expr {
    let aggregate = Expr::Function {
        name: "ARRAY_AGG".into(),
        args: vec![value],
        distinct: false,
        filter: None,
        over: None,
        order_by: order
            .into_iter()
            .map(|expr| OrderByItem {
                expr,
                ascending: true,
                nulls_first: None,
            })
            .collect(),
        within_group: false,
    };
    let select = SelectStatement {
        comments: Vec::new(),
        ctes: Vec::new(),
        distinct: false,
        top: None,
        columns: vec![SelectItem::Expr {
            expr: aggregate,
            alias: None,
            alias_quote_style: QuoteStyle::None,
        }],
        from: Some(FromClause { source }),
        joins: Vec::new(),
        where_clause,
        group_by: Vec::new(),
        having: None,
        order_by: Vec::new(),
        limit: None,
        offset: None,
        fetch_first: None,
        qualify: None,
        window_definitions: Vec::new(),
        query_options: None,
    };
    Expr::Coalesce(vec![
        Expr::Subquery(Box::new(Statement::Select(select))),
        empty,
    ])
}

/// The dialects that can express a `list` at all.
pub(super) fn has_list(d: Dialect) -> bool {
    support(Cap::Arrays, d).emits()
}

/// The refusal for a `list` intrinsic on a dialect with no array type.
///
/// Checked before the intrinsic is lowered, so the message is about the target
/// rather than about an unknown name: `list` is a type the language has, and
/// this engine is the thing that cannot hold it.
pub(super) fn list_refusal(name: &str, d: Dialect) -> Option<String> {
    let list_intrinsic = match name {
        "CAGARA_LIST" => "a list literal",
        "CAGARA_ARRAY_AGG" => "`arrayAgg`",
        "CAGARA_LIST_CONCAT" => "`<>` on a list",
        "CAGARA_LIST_LENGTH" => "`listLength`",
        "CAGARA_LIST_CONTAINS" => "`listContains`",
        "CAGARA_LIST_AT" => "`listAt`",
        "CAGARA_LIST_MAP" => "`listMap`",
        "CAGARA_LIST_FILTER" => "`listFilter`",
        "CAGARA_LIST_FLATMAP" => "`listFlatMap`",
        "CAGARA_LIST_TO_JSON" => "`listToJson`",
        "CAGARA_JSON_TO_LIST" => "`jsonToList`",
        "CAGARA_UNNEST" => "`unnest`",
        _ => return None,
    };
    (!has_list(d)).then(|| no_list(list_intrinsic, d))
}
