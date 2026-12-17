use super::{check, RowStage};
use crate::core::ScalarType;
use crate::workspace::Workspace;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const TABLES: &str = "users : query { id = int, name = string, age = int, active = bool } = table \"public\" \"users\"\n\
orders : query { id = int, user_id = int, amount = float, status = string } = table \"public\" \"orders\"\n";

/// Type of each root definition, or its error message.
fn types(src: &str) -> Vec<(String, Result<String, String>)> {
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let tc = check(&ws);
    for e in tc.errors() {
        assert_eq!(
            e.module, ws.root,
            "error outside the root module: {}",
            e.diag
        );
    }
    let m = ws.root;
    ws.modules[m]
        .module
        .defs
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let r = match tc.error_for(m, i) {
                Some(e) => Err(e.message.clone()),
                None => Ok(tc.type_of(m, i).unwrap_or("?").to_string()),
            };
            (d.name.clone(), r)
        })
        .collect()
}

/// Every warning the checker produced for `src`, as message text.
///
/// Warnings do not fail a definition, so `types` above never sees them: they
/// are read here, where a test is about the advice itself.
fn warnings(src: &str) -> Vec<String> {
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    check(&ws)
        .warnings()
        .iter()
        .map(|w| w.diag.message.clone())
        .collect()
}

fn ty(src: &str, name: &str) -> String {
    let r = types(src)
        .into_iter()
        .find(|(n, _)| n == name)
        .expect("no such definition")
        .1;
    r.unwrap_or_else(|e| panic!("`{name}` failed: {e}"))
}

/// The row ?a query definition produces, as a set of `name = type` pairs.
///
/// A key stage's stored type may still carry its `keyMap (prefix "u_") …` term
/// wrapper: the *row inside* is already the renamed one, and the wrapper is the
/// honest general form when the mapper is polymorphic. Tests about renaming
/// care about the columns, so they compare this.
fn row_of(src: &str, name: &str) -> Vec<String> {
    let t = ty(src, name);
    let inner = match t.find('{') {
        Some(i) => &t[i..],
        None => panic!("`{name}` has no row: {t}"),
    };
    inner
        .trim_start_matches('{')
        .trim_end_matches(['}', ')', ' '])
        .split(',')
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect()
}

/// One recorded row-rewrite stage: what it applied, the columns it read, and
/// the columns it produced. A column is its name; `None` means the row is
/// still open.
type RecordedRowStage = (RowStage, Option<Vec<String>>, Option<Vec<String>>);

/// The row-rewrite stages a definition recorded.
fn row_stage_nodes(src: &str, name: &str) -> Vec<RecordedRowStage> {
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let tc = check(&ws);
    let m = ws.root;
    let i = ws.modules[m]
        .module
        .defs
        .iter()
        .position(|d| d.name == name)
        .expect("no such definition");
    let names = |fs: &Option<Vec<(String, ScalarType)>>| {
        fs.as_ref()
            .map(|fs| fs.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>())
    };
    tc.row_stages(m, i)
        .map(|s| (s.kind, names(&s.input), names(&s.output)))
        .collect()
}

fn err(src: &str, name: &str) -> String {
    match types(src)
        .into_iter()
        .find(|(n, _)| n == name)
        .expect("no such definition")
        .1
    {
        Ok(t) => panic!("`{name}` should fail but has type {t}"),
        Err(e) => e,
    }
}

/// The checker's rejection of `name`, or `None` if the checker accepted it.
///
/// The counterpart to [`ty`] for a program that may be stopped later in the
/// pipeline instead: a definition the checker takes can still fail to compile,
/// and the message there is the honest one to assert on.
fn ty_err(src: &str, name: &str) -> Option<String> {
    types(src)
        .into_iter()
        .find(|(n, _)| n == name)
        .expect("no such definition")
        .1
        .err()
}

/// A nullable mismatch carries the fix on the diagnostic itself, with the span of
/// the *value* to rewrite.
///
/// The refusal comes out of the projection's constraint, long after the record
/// literal is gone, so the field's span is kept in a side table keyed by the
/// record literal — the same pattern `join_args` uses for a join. This is
/// what lets a client that is not this language server offer the fix.
#[test]
fn a_nullable_mismatch_carries_its_fix() {
    use crate::workspace::SuggestionEdit;

    let src = "t : query { s = maybe string } = table \"s\" \"t\"\n\
               q = t & select { x = upper .s }\n";
    let ws = Workspace::from_source(src);
    let tc = check(&ws);
    let err = tc
        .errors()
        .iter()
        .find(|d| d.diag.message.contains("only one side is nullable"))
        .unwrap_or_else(|| panic!("no nullable diagnostic: {:?}", tc.errors()));
    let fix = err
        .diag
        .suggestions
        .first()
        .unwrap_or_else(|| panic!("no suggestion: {:?}", err.diag));
    assert_eq!(fix.title, "Use `?? \"\"`");
    let SuggestionEdit::Surround { span, before, .. } = &fix.edits[0] else {
        panic!("not a surround: {:?}", fix.edits);
    };
    // The column, not the field it sits in.
    assert_eq!(
        &ws.modules[ws.root].text[span.start as usize..span.end as usize],
        ".s"
    );
    assert_eq!(before, "(");

    // The other direction: a present value where a `maybe` is wanted.
    let src = "t : query { r = string } = table \"s\" \"t\"\n\
               q = t & select { y = coalesce \"d\" .r }\n";
    let ws = Workspace::from_source(src);
    let tc = check(&ws);
    let err = tc
        .errors()
        .iter()
        .find(|d| d.diag.message.contains("only one side is nullable"))
        .unwrap_or_else(|| panic!("no nullable diagnostic: {:?}", tc.errors()));
    assert_eq!(err.diag.suggestions[0].title, "Wrap in `just`");
}

/// `unnest` of a non-list names the operation, not a type mismatch whose halves
/// read swapped.
///
/// The column's value variable is bound to the parameter's element type before
/// the table's row arrives, so the conflict surfaces in the row unification
/// ("expected `int`, found `list a`") rather than at the argument. The
/// application's argument span is recorded while it is checked, and the message
/// is written where the definition's error is reported.
#[test]
fn unnest_says_it_needs_a_list() {
    let e = err(
        "t : query { id = int } = table \"s\" \"t\"\n\
         u = t & unnest .id\n",
        "u",
    );
    assert!(e.contains("`unnest` needs a list"), "{e}");
    assert!(!e.contains("type mismatch"), "{e}");
    // A list column still works, and names the element as `value`.
    let src = "t : query { k = int, xs = list int } = table \"s\" \"t\"\n\
               ok = t & unnest .xs\n";
    let row = row_of(src, "ok");
    assert_eq!(row.len(), 3, "{row:?}");
    assert!(row.iter().any(|f| f.starts_with("value")), "{row:?}");
}

/// `toDecimal 10 2` is a `decimal 10 2`, the conversions keep the type, and the
/// parameters come from the literals the cast is written with.
#[test]
fn a_decimal_cast_names_its_parameters() {
    let src = "o : query { id = int, total = string } = table \"s\" \"o\"\n\
               q = o & select { id = .id, x = toDecimal 10 2 .total }\n";
    assert_eq!(ty(src, "q"), "query { id = int, x = decimal 10 2 }");
    // `tryDecimal` is the nullable one, with the parameters as well.
    let src = "o : query { total = string } = table \"s\" \"o\"\n\
               q = o & select { x = tryDecimal 10 2 .total }\n";
    assert_eq!(ty(src, "q"), "query { x = maybe (decimal 10 2) }");
    // The conversions take the declared type, and `roundTo` keeps it.
    let src = "m : query { id = int, total = decimal 10 2 } = table \"s\" \"m\"\n\
               q = m & select { s = toString .total, r = round .total, t = roundTo 2 .total }\n";
    assert_eq!(
        ty(src, "q"),
        "query { s = string, r = decimal 10 2, t = decimal 10 2 }"
    );
    // Aggregates: the sum and the average are stated as 38 digits with the
    // operand's scale, which is the portable family's width.
    let src = "m : query { total = decimal 10 2 } = table \"s\" \"m\"\n\
               q = m & agg { s = sum .total, a = avg .total, lo = min .total }\n";
    assert_eq!(
        ty(src, "q"),
        "query { s = maybe (decimal 38 2), a = maybe (decimal 38 2), lo = maybe (decimal 10 2) }"
    );
    // Re-scaling an existing decimal is an explicit cast, and the target's
    // parameters are its own.
    let src = "m : query { total = decimal 10 2 } = table \"s\" \"m\"\n\
               q = m & select { x = toDecimal 12 2 .total }\n";
    assert_eq!(ty(src, "q"), "query { x = decimal 12 2 }");
    // Two different precisions are two different types.
    let e = err(
        "m : query { total = decimal 10 2 } = table \"s\" \"m\"\n\
         f : expr ?g ?r (decimal 12 2) -> expr ?g ?r string = sql \"CAGARA_TO_STRING($1)\"\n\
         q = m & select { x = f .total }\n",
        "q",
    );
    // The parameters are what differ, and the message says which.
    assert!(e.contains("expected 12, found 10"), "{e}");
}

/// Every aggregate that skips NULLs takes a nullable column.
///
/// `sum`/`avg`/`min`/`max` had a `maybe` overload and `countOf`/`countDistinct` did
/// not, which is backwards: `COUNT(x)` is the aggregate whose *whole point* is that
/// it skips NULLs, and a nullable column is exactly where you count non-null values.
/// The signature said `expr ?g ?r a`, and a bare type variable in a signature is non-null.
#[test]
fn every_null_skipping_aggregate_takes_a_maybe() {
    let prelude = "m : query { v = maybe int } = table \"s\" \"m\"\n";
    let src = format!(
        "{prelude}q = m & agg {{ s = sum .v, a = avg .v, lo = min .v, hi = max .v, \
         n = countOf .v, nd = countDistinct .v }}\n"
    );
    assert_eq!(
        ty(&src, "q"),
        "query { s = maybe int, a = maybe float, lo = maybe int, hi = maybe int, \
         n = int, nd = int }"
    );
    // A non-null column still works, and the count is the same `int`.
    let src = "m : query { v = int } = table \"s\" \"m\"\n\
               q = m & agg { n = countOf .v, nd = countDistinct .v }\n";
    assert_eq!(ty(src, "q"), "query { n = int, nd = int }");
}

/// The parameters of a cast are read wherever the literals are: a partly applied
/// cast under `lift`, and a named constant.
///
/// Both would otherwise leave `decimal a b` open, and an open type is a type the
/// program does not actually have — the SQL cast would say `DECIMAL(10, 2)` while
/// the Cagara type said nothing.
#[test]
fn a_decimal_cast_finds_its_parameters() {
    // `toDecimal 10 2` on its own is a function, and `lift` applies it.
    let src = "m : query { d = maybe string } = table \"s\" \"m\"\n\
               q = m & select { p = lift (toDecimal 10 2) .d }\n";
    assert_eq!(ty(src, "q"), "query { p = maybe (decimal 10 2) }");
    // A constant is the same program: the normalizer inlines it for the SQL, so
    // the type has to see it too.
    let src = "p = 10\n\
               o : query { v = string } = table \"s\" \"o\"\n\
               q = o & select { x = toDecimal p 2 .v }\n";
    assert_eq!(ty(src, "q"), "query { x = decimal 10 2 }");
    // A scale of zero is a whole number of units, and it is allowed.
    let src = "t : query { z = decimal 38 0 } = table \"s\" \"t\"\n\
               q = t & select { z = .z }\n";
    assert_eq!(ty(src, "q"), "query { z = decimal 38 0 }");
}

/// Decimal arithmetic keeps the type and refuses two different `(p,s)`.
///
/// `+`/`-` are declared as signatures — same type in, same type out — because a
/// *widening* result (SQL's `max(p-s) + s + 1`) is a function of the operands,
/// which a signature cannot state; see `docs/PLAN.md`. `*` and `/` are absent for
/// the same reason: a product's scale is the sum of the operands'.
#[test]
fn decimal_arithmetic_keeps_the_type_and_refuses_mixes() {
    let prelude = "m : query { a = decimal 10 2, b = decimal 10 2, c = decimal 12 2, \
                   n = int } = table \"s\" \"m\"\n";
    let src = format!("{prelude}q = m & select {{ p = .a + .b, mi = .a - .b, i = .n + .n }}\n");
    assert_eq!(
        ty(&src, "q"),
        "query { p = decimal 10 2, mi = decimal 10 2, i = int }"
    );
    // Adding and subtracting money keeps the declared width, which is the
    // declaration's promise about how large a value can be.
    let src = format!("{prelude}q = m & select {{ chain = .a + .b + .a }}\n");
    assert_eq!(ty(&src, "q"), "query { chain = decimal 10 2 }");
    // Two different parameters do not mix.
    let e = err(&format!("{prelude}q = m & select {{ x = .a + .c }}\n"), "q");
    assert!(e.contains("expected 10, found 12"), "{e}");
    // Multiplication follows the same rule: same type in, same type out. The
    // product is exact, and `toDecimal` is how its (wider) scale is brought back.
    let src =
        format!("{prelude}q = m & select {{ t = .a * .b, back = toDecimal 10 2 (.a * .b) }}\n");
    assert_eq!(
        ty(&src, "q"),
        "query { t = decimal 10 2, back = decimal 10 2 }"
    );
    let e = err(&format!("{prelude}q = m & select {{ x = .a * .c }}\n"), "q");
    assert!(e.contains("`decimal` parameters differ"), "{e}");
    // Division is refused, and the message says why rather than only listing the
    // candidates: DuckDB promotes a decimal quotient to `DOUBLE`, so a same-type
    // rule would not hold on every target.
    let e = err(&format!("{prelude}q = m & select {{ x = .a / .b }}\n"), "q");
    assert!(e.contains("no overload of `/` matches"), "{e}");
    assert!(e.contains("DuckDB promotes it to `DOUBLE`"), "{e}");
    assert!(e.contains("`toFloat`"), "{e}");
}

/// `decimal p s` is a type, its parameters are numbers, and both are checked.
#[test]
fn decimal_is_a_type_with_two_numbers() {
    let prelude = "t : query { id = int, total = decimal 10 2 } = table \"s\" \"t\"\n";
    let src = format!("{prelude}q = t & select {{ .id, .total }}\n");
    assert_eq!(ty(&src, "q"), "query { id = int, total = decimal 10 2 }");
    // The parameters travel with the type, so a mismatch can name them.
    for (decl, want) in [
        ("decimal 10", "takes 2 type argument(s)"),
        ("decimal 2 10", "more digits after the point"),
        ("decimal 39 2", "between 1 and 38"),
        ("decimal (list int) 2", "takes two numbers"),
    ] {
        let e = err(
            &format!("t : query {{ x = {decl} }} = table \"s\" \"t\"\n"),
            "t",
        );
        assert!(e.contains(want), "`{decl}`: {e}");
    }
}

/// `lift` turns a `maybe` argument into a `maybe` result, and the function it
/// takes never sees the missing value.
///
/// This is why no function needs a nullable overload: one combinator says how a
/// missing input is handled, and every unary expression function composes with
/// it.
#[test]
fn lift_takes_a_missing_value_to_a_missing_result() {
    let prelude = "d : query { id = int, s = maybe string, xs = maybe (list int) } = \
                   table \"s\" \"d\"\n";
    let src = format!(
        "{prelude}\
         q = d & select {{ p = lift (parseDate \"%Y%m%d\") .s, n = lift listLength .xs }}\n"
    );
    assert_eq!(ty(&src, "q"), "query { p = maybe date, n = maybe int }");
    // The value is not a `maybe`, so there is nothing to lift.
    let src = format!(
        "{prelude}\
         q = d & select {{ p = lift (parseDate \"%Y%m%d\") .id }}\n"
    );
    let e = ty_err(&src, "q").expect("a plain value has nothing to lift");
    assert!(e.contains("maybe"), "{e}");
}

/// A name that is one edit from one in scope says which one; a name that is not
/// close says nothing extra.
#[test]
fn an_unknown_name_says_which_name_it_meant() {
    let e = err(
        "t : query { s = string } = table \"s\" \"t\"\n\
         q = t & select { x = uppper .s }\n",
        "q",
    );
    assert!(
        e.contains("unknown name `uppper`; did you mean `upper`?"),
        "{e}"
    );
    let e = err(
        "t : query { s = string } = table \"s\" \"t\"\n\
         q = t & select { x = zzqq .s }\n",
        "q",
    );
    assert!(!e.contains("did you mean"), "{e}");
}

/// A misspelled column names the column it probably meant — the message the
/// language server turns into a rename.
#[test]
fn a_misspelled_column_names_the_column_it_meant() {
    let e = err(
        "t : query { amount = float, user_id = int } = table \"s\" \"t\"\n\
         q = t & select { x = .amout }\n",
        "q",
    );
    assert!(e.contains("did you mean `amount`"), "{e}");
    let e = err(
        "t : query { id = int } = table \"s\" \"t\"\n\
         q = t & omit \"idd\"\n",
        "q",
    );
    assert!(e.contains("did you mean `id`"), "{e}");
}

#[test]
fn prelude_and_tables_check() {
    assert_eq!(
        ty("", "users"),
        "query { id = int, name = string, age = int, active = bool }"
    );
}

#[test]
fn row_polymorphic_predicate() {
    // The literal stays polymorphic until the column type is known.
    assert_eq!(
        ty("adult = .age >= 18\n", "adult"),
        "expr ?a { age = ?b | ?c } bool"
    );
    assert_eq!(
        ty("named = .name == \"x\"\n", "named"),
        "expr ?a { name = ?b | ?c } bool"
    );
}

/// A stage that *reads* a column does not reorder the row it reads from.
///
/// The predicate was checked before its subject, and a column reference used to
/// bind its row to `{ that column | ?tail }` immediately — so closing the tail
/// appended the subject's remaining fields after the column, and `where (.age >
/// 1)` printed `{ age, id, name, active }` while the SQL selected `id, name,
/// age, active`. The reference is now a *requirement* (`Cons::Field`), so the
/// subject's closed row decides the order and the requirement only says the
/// column exists.
#[test]
fn a_column_read_keeps_the_subjects_order() {
    for body in [
        "where (.age > 1)",
        "where (.active)",
        "order [asc .age]",
        "order [desc .name, asc .age]",
    ] {
        assert_eq!(
            ty(&format!("q = users & {body}\n"), "q"),
            "query { id = int, name = string, age = int, active = bool }",
            "{body}"
        );
    }
    // The same rule with a stage that adds a column: the added one is last,
    // where `update` put it, not first where the read found it.
    assert_eq!(
        ty("q = users & update { up1 = .id } & where (.up1 > 0)\n", "q"),
        "query { id = int, name = string, age = int, active = bool, up1 = int }"
    );
}

#[test]
fn aggregate_types_print_wrapped() {
    // The result is printed wrapped in `maybe`; the input's variable letter is
    // an implementation detail, so the check is on the shape.
    let total = ty("total = sum .amount\n", "total");
    assert!(
        total.starts_with("expr agg { amount = ") && total.contains("(maybe "),
        "{total}"
    );
    assert_eq!(
        ty(
            "q = orders & agg { t = sum .amount, a = avg .user_id }\n",
            "q"
        ),
        "query { t = maybe float, a = maybe float }"
    );
}

#[test]
fn filtered_aggregates_keep_their_aggregate_types() {
    let row = r#"q = orders & agg {
  s = filtered (.status == "paid") (sum .amount),
  a = filtered (.status == "paid") (avg .amount),
  n = filtered (.status == "paid") count,
  c = filtered (.status == "paid") (countOf .id),
  d = filtered (.status == "paid") (distinctAgg (countOf .id)),
  lo = filtered (.status == "paid") (min .amount),
  hi = filtered (.status == "paid") (max .amount)
}
"#;
    assert_eq!(
        ty(row, "q"),
        "query { s = maybe float, a = maybe float, n = int, c = int, d = int, lo = maybe float, hi = maybe float }"
    );
    // The predicate is a non-null row-phase bool...
    assert!(err(
        "q = orders & agg { s = filtered .status (sum .amount) }\n",
        "q"
    )
    .contains("bool"));
    // ...and an aggregate argument, so it cannot contain another aggregate.
    assert!(err(
        "q = orders & agg { s = filtered (count > 0) (sum .amount) }\n",
        "q"
    )
    .contains("cannot nest"));
    // A filtered aggregate is still an aggregate, so it belongs in `agg`.
    assert!(err(
        "q = orders & select { s = filtered (.status == \"paid\") (sum .amount) }\n",
        "q"
    )
    .contains("belong in `agg`"));
}

#[test]
fn query_output_rows() {
    assert_eq!(
        ty("q = users & where .active & select { id = .id, label = upper .name, next = .age + 1 }\n", "q"),
        "query { id = int, label = string, next = int }"
    );
    assert_eq!(
        ty(
            "q = orders & agg { user_id = group .user_id, revenue = sum .amount, n = count }\n",
            "q"
        ),
        "query { user_id = int, revenue = maybe float, n = int }"
    );
    assert_eq!(
        ty(
            "q = (orders & select { user_id = .user_id, amount = .amount, status = .status }) \
             & innerJoin (users & select { id = .id, name = .name, age = .age, active = .active }) \
             (.<user_id == .>id)\n",
            "q"
        ),
        // The pipe's row keeps its columns; a side-qualified column reference
        // may put the one it names first, which is a display detail of the
        // recorded row rather than a different row.
        "query { user_id = int, amount = float, status = string, id = int, name = string, age = int, active = bool }"
    );
    // Later stages keep the query's column order.
    assert_eq!(
        ty("q = users & select { id = .id, label = upper .name } & order [asc .label] & where (.id > 1)\n", "q"),
        "query { id = int, label = string }"
    );
}

/// A window function wrapped in `over` says so, instead of reporting the overload.
///
/// `over : winspec ?r -> expr agg expr ?g ?r a -> expr win expr ?g ?r a` turns an *aggregate* into a
/// window. `rowNumber` and its relatives are already `winspec ?r -> win (…)`, so
/// `over spec (rowNumber)` cannot type-check — and the mismatch that surfaced said
/// `expected agg (…), found winspec ?a -> expr win expr ?a int`, which is true but never
/// says the function takes the spec itself.
#[test]
fn over_applied_to_a_window_function_explains_itself() {
    let e = err(
        "q = users & select { r = over { order = [asc .age] } (rowNumber) }\n",
        "q",
    );
    assert!(e.contains("already a window function"), "{e}");
    assert!(e.contains("rowNumber { order = [asc .x] }"), "{e}");
    assert!(!e.contains("expected agg"), "no overload detail: {e}");

    // Every window function of this shape gets it, not just `rowNumber`.
    for f in ["rank", "denseRank", "percentRank", "cumeDist"] {
        let e = err(
            &format!("q = users & select {{ r = over {{ order = [asc .age] }} ({f}) }}\n"),
            "q",
        );
        assert!(e.contains("already a window function"), "{f}: {e}");
    }

    // The two correct spellings are untouched, and so is the nullable overload of
    // `over` — its argument is still an `agg`, which is what `over` wants.
    for src in [
        "q = users & select { r = rowNumber { order = [asc .age] } }\n",
        "q = users & select { r = over { order = [asc .age] } (sum .age) }\n",
        "q = users & select { r = over { order = [asc .active] } (sum .age) }\n",
    ] {
        let t = ty(src, "q");
        assert!(t.starts_with("query "), "{src:?}: {t}");
    }
}

/// `agg { x = sum -1 }` is the same precedence slip one level down.
///
/// `sum -1` is `_-_ sum 1`, so the operator is applied to a *function*. Reported at the
/// application, where the callee is still `-` and the operand is the reader's node; inside
/// the argument loop the failure is already against a parameter type.
#[test]
fn a_negative_aggregate_argument_explains_the_precedence() {
    let e = err("q = users & agg { x = sum -1 }\n", "q");
    assert!(e.contains("`sum -1` reads as `sum - 1`"), "{e}");
    assert!(e.contains("Write `sum (-1)`"), "{e}");
    assert!(!e.contains("agg (expr ?a"), "no leaked type: {e}");
    // The parenthesised form compiles, and an ordinary subtraction is untouched.
    assert_eq!(
        ty("q = users & agg { x = sum (-1) }\n", "q"),
        "query { x = maybe int }"
    );
    assert_eq!(
        ty("q = users & select { x = .age - 1 }\n", "q"),
        "query { x = int }"
    );
    assert_eq!(
        ty("q = users & select { x = 5 - 1 }\n", "q"),
        "query { x = int }"
    );
}

/// A stage given no argument says so, instead of reporting a type it was never given.
///
/// `q = users & where` is `_&_ users where`, so the stage is the *second* argument of
/// `&` and its slot there is the pipeline's query. The mismatch surfaced as
/// `expected query {…}, found expr ?a b` — a shape the reader never wrote, which never
/// says the stage is short of an argument.
///
/// Each of the six stages that take one argument gets the sentence that belongs to it:
/// the parameter's *shape* is what says which it is, because `where`'s is `expr ?a b` with
/// `b` still open and `select`'s is `fields` rather than an `expr`.
#[test]
fn a_stage_with_no_argument_says_what_it_needs() {
    for (src, want) in [
        ("q = users & where\n", "needs a predicate"),
        ("q = users & select\n", "needs a record of fields"),
        ("q = users & agg\n", "needs an aggregate"),
        ("q = users & order\n", "needs a list of sort keys"),
        ("q = users & limit\n", "needs a count"),
        ("q = users & offset\n", "needs a count"),
    ] {
        let e = err(src, "q");
        assert!(e.contains(want), "{src:?}: expected {want:?}, got {e}");
        // The internal type is gone, and the fix is named.
        assert!(!e.contains("expr ?g ?a b"), "no leaked type: {e}");
        assert!(e.contains("`&` supplies the query"), "{e}");
    }
    // A stage that *has* its argument is untouched, and so is a prelude definition that
    // is itself stage-shaped — `union : query ?b -> query ?a -> query ?a` is reconciled
    // with its own signature on every check, and the arity test is what keeps it out.
    for src in [
        "q = users & where (.age > 1) & select { x = .id } & order [asc .x] & limit 5 & offset 1\n",
        "q = users & union users\n",
        "q = users & intersect users\n",
    ] {
        let t = ty(src, "q");
        assert!(t.starts_with("query "), "{src:?}: {t}");
    }
}

/// `& limit -1` says what went wrong, not what the type system saw.
///
/// `-` is infix at precedence 17 and `&` at 1, so `limit -1` parses as `limit - 1` —
/// subtracting one from the `limit` *function*. The diagnostic that follows was
/// `type mismatch: expected expr ?a b, found expr ?a int -> query ?a -> query ?a`, which
/// names neither the operator nor the fix, and the fix is one pair of parentheses.
#[test]
fn a_negative_stage_argument_explains_the_precedence() {
    for (src, stage) in [
        ("q = users & limit -1\n", "limit"),
        ("q = users & offset -1\n", "offset"),
    ] {
        let e = err(src, "q");
        assert!(
            e.contains(&format!("`{stage} -1` reads as `{stage} - 1`")),
            "{stage}: {e}"
        );
        assert!(
            e.contains(&format!("Write `{stage} (-1)`")),
            "{stage} names the fix: {e}"
        );
        // The internal type is gone.
        assert!(!e.contains("expr ?g ?a b"), "no leaked type: {e}");
    }
    // The parenthesised spelling reaches the stage's own check instead. That check
    // is a *lowering* refusal (`limit` rejects a negative count), not a checker one,
    // so it is asserted where it happens — `crates/cagara-cli/tests/cli.rs` — rather
    // than here, where `err` only sees the checker's verdict.
    // And a subtraction on an ordinary value is not reported this way: `.age - 1` is
    // a real expression, so the message would be a guess. It type-checks, which is the
    // negative control this needs — the predicate must be about the *type* of the left
    // operand, not about the spelling of an operator.
    assert!(
        types("q = users & select { x = .age - 1 }\n")
            .into_iter()
            .find(|(n, _)| n == "q")
            .expect("q")
            .1
            .is_ok(),
        "a subtraction on a column is a real expression"
    );
}

/// A set operation answers with its **left** operand's row.
///
/// The left operand is the one written first in the source, which `&` makes the
/// *second* parameter: `a & union b` is `union b a`. Getting that backwards is how
/// the type came to say `b`'s column order while the emitted SQL had `a`'s — both
/// plausible, and only one of them what the author wrote.
///
/// The order matters because a set operation is positional in SQL: the statement has
/// to pick an order for both sides, and the answer is the left's. Pinned here so the
/// type and the SQL cannot drift apart again without a test failing.
#[test]
fn a_set_operation_answers_with_its_left_operands_row() {
    let src = "t : query { id = int, name = string } = table \"s\" \"t\"\n\
               a = t & select { id = .id, name = .name }\n\
               b = t & select { name = .name, id = .id }\n\
               ab = a & union b\n\
               ba = b & union a\n";
    assert_eq!(
        ty(src, "ab"),
        "query { id = int, name = string }",
        "`a`'s order"
    );
    assert_eq!(
        ty(src, "ba"),
        "query { name = string, id = int }",
        "`b`'s order"
    );
    // Same for the other three operations: the rule is about set operations, not
    // about `union`.
    for op in ["unionAll", "intersect", "except"] {
        let src = format!(
            "t : query {{ id = int, name = string }} = table \"s\" \"t\"\n\
             a = t & select {{ id = .id, name = .name }}\n\
             b = t & select {{ name = .name, id = .id }}\n\
             q = a & {op} b\n"
        );
        assert_eq!(
            ty(&src, "q"),
            "query { id = int, name = string }",
            "{op}: `a`'s order"
        );
    }
    // Different *names* are still refused, and the message names both sides.
    let e = err(
        "q = (users & select { id = .id }) & union (users & select { name = .name })\n",
        "q",
    );
    assert!(e.contains("must have the same columns"), "{e}");
    assert!(e.contains("[id]") && e.contains("[name]"), "{e}");
    // And a different *type* for the same name is refused by name, so a reader
    // knows which column to look at.
    let e = err(
        "q = (users & select { id = .id }) & union (users & select { id = .name })\n",
        "q",
    );
    assert!(e.contains("set-operation column `id`"), "{e}");
}

/// An empty list is the *program's* problem, not a compiler gap.
///
/// The refusal came out of the normalizer, which classified it as
/// `Fault::Compiler` — so `cagara` printed `internal error in `q`: an empty list has
/// no element type`, which tells the reader the compiler is broken. It is not, and
/// there is nothing to fix in it: `[]` says nothing about what it holds and no
/// annotation position takes one. The distinction is not cosmetic — the project has
/// a gate (`shipped_examples_have_no_compiler_gaps`) that treats a compiler fault as
/// a bug to fix and a program fault as the user's to fix, and this was on the wrong
/// side of it.
#[test]
fn an_empty_list_is_a_program_error() {
    let ws = Workspace::from_source(
        "t : query { a = int } = table \"s\" \"t\"\nq = t & select { xs = [] }\n",
    );
    let tc = check(&ws);
    let verdicts = crate::root_verdicts(&ws, &tc);
    let (_, result, fault) = verdicts.iter().find(|(n, _, _)| n == "q").expect("q");
    assert!(result.is_err(), "an empty list has no type");
    assert_eq!(*fault, crate::Fault::Program, "not a compiler gap");
    let e = result.as_ref().expect_err("an error");
    assert!(!e.message.contains("internal error"), "{}", e.message);
    assert!(
        e.message.contains("arrayAgg"),
        "says what to do instead: {}",
        e.message
    );
}

/// A field's error says which field, whether or not it names a column too.
///
/// Two paths reach a field's expression: `unify` on the field's row type, and the
/// overload constraint, which is solved later and only knows the use's span. The
/// first named the field (and the column inside it); the second named only the
/// operator, so `select { x = .name + 1 }` and `select { x = upper .id }` — the same
/// mistake in the same place — read differently. Both label the field now.
#[test]
fn a_field_error_says_which_field() {
    // The unification path: the field, then the column the value is read from. The
    // second name is what the language server wraps in `??`/`just`, so it stays.
    let e = err("q = users & select { y = upper .id }\n", "q");
    assert!(e.starts_with("field `y`: field `id`:"), "{e}");
    // The overload path: the field, and no column — the failure is the operator.
    for src in [
        "q = users & select { x = .name + 1 }\n",
        "q = users & select { x = .name * 2 }\n",
    ] {
        let e = err(src, "q");
        assert_eq!(
            e.matches("field `").count(),
            1,
            "one label on the overload path: {e}"
        );
        assert!(
            e.starts_with("field `x`:"),
            "the field the reader wrote: {e}"
        );
    }
    // An `agg` field is labelled too, and a `where` has no field, so it is not.
    let e = err("q = users & agg { n = sum .name }\n", "q");
    assert!(e.starts_with("field `n`:"), "{e}");
    let e = err("q = users & where (.name + 1 > 0)\n", "q");
    assert!(!e.contains("field `"), "no field to name in a `where`: {e}");
    // A field that is not a column expression keeps its own wording.
    let e = err("q = users & select { x = users }\n", "q");
    assert!(e.contains("must be a column expression"), "{e}");
}

/// A name from another language says what this one calls the idea.
///
/// The edit-distance hint answers "you mistyped something in scope", and for a
/// word borrowed from SQL or TypeScript it actively misleads: `null` is six edits
/// from `nothing` and three from `fullJoin`, so the near-miss named something
/// unrelated — or nothing at all. These are not typos; they are the names for the
/// idea in the language the reader came from.
#[test]
fn a_name_from_another_language_says_what_this_one_calls_it() {
    for (src, want) in [
        ("q = null\n", "nothing"),
        ("q = if\n", "ifThenElse"),
        ("q = COUNT\n", "lowercase"),
        ("q = UNION\n", "union"),
        // In argument position, where the callee's own error used to win and the
        // unknown name was never mentioned at all.
        ("q = true and false\n", "&&"),
        ("q = true or false\n", "||"),
    ] {
        let e = err(src, "q");
        assert!(
            e.contains("not this language's name"),
            "{src:?} should name the rule: {e}"
        );
        assert!(e.contains(want), "{src:?} should mention {want:?}: {e}");
    }
    // A name that is merely unknown keeps the near-miss hint, and a plain
    // non-function callee keeps its own error: the table must not swallow either.
    let e = err("q = uppper\n", "q");
    assert!(e.contains("did you mean `upper`"), "{e}");
    let e = err("q = 1 2\n", "q");
    assert!(e.contains("cannot apply a value of type int"), "{e}");
}

/// Mixing a join-side column with a plain one says so, in both directions.
///
/// A join predicate reads two rows, so every column in it has to name a side. The
/// message for that was written long before it could be reached: the kind check in
/// `unify_inner` short-circuits first, and reported `kind mismatch: cannot unify
/// Type with Row`, which names two kinds and no column. Both directions are pinned
/// here because both were broken and they are different code paths — a plain column
/// where a join row is expected (`.x` for `.<x`) and the reverse (`.>y` beside a
/// plain `.x`).
#[test]
fn mixing_join_side_and_plain_columns_is_explained() {
    // The reverse direction: a join-side column next to a plain one.
    let e = err("q = users & innerJoin orders (.x == .>user_id)\n", "q");
    assert!(
        e.contains("which input") && e.contains("`.<x`") && e.contains("`.>x`"),
        "{e}"
    );
    // And in a `where`, where there is no join row at all — so the message says
    // what `.<x` is for rather than talking about mixing, because there is
    // nothing here to mix it with.
    let e = err("q = users & where (.>id)\n", "q");
    assert!(e.contains("can only be used in a join predicate"), "{e}");
    // The forward direction still names the column, because the row knows it.
    let e = err("q = users & innerJoin orders (.id == .user_id)\n", "q");
    assert!(e.contains("`.<id`") && e.contains("`.>id`"), "{e}");
}

/// `markExists` appends one `bool` column, and its predicate is a join predicate.
#[test]
fn mark_exists_appends_one_boolean_column() {
    let src = "q = users & markExists orders (.<id == .>user_id)\n";
    assert_eq!(
        ty(src, "q"),
        "query { id = int, name = string, age = int, active = bool, exists = bool }"
    );
    // `.x` without a side is refused, with the same message a join gives: inside
    // the subquery ?a bare name would resolve to the subquery's own table, which is
    // the wrong one.
    let bad = types("q = users & markExists orders (.id == .user_id)\n");
    let e = bad
        .into_iter()
        .find(|(n, _)| n == "q")
        .expect("q")
        .1
        .expect_err("a side-less column must be refused");
    assert!(e.contains("`.<id`") && e.contains("`.>id`"), "{e}");
    // A column already called `exists` is replaced, not duplicated: the row type
    // says so (`RowType::with`), and a duplicate would make every later reader
    // take the wrong one.
    let shadow = "e : query { id = int, exists = int } = table \"s\" \"e\"\n\
                  q = e & markExists orders (.<id == .>user_id)\n";
    assert_eq!(ty(shadow, "q"), "query { id = int, exists = bool }");
    // A non-bool predicate is refused too.
    let not_bool = types("q = users & markExists orders (.<id)\n");
    let e = not_bool
        .into_iter()
        .find(|(n, _)| n == "q")
        .expect("q")
        .1
        .expect_err("a non-bool predicate must be refused");
    assert!(e.contains("bool"), "{e}");
}

/// A rolled-up key is `maybe`, because the subtotal rows leave it out.
///
/// This is the reason `rollup` is a primitive rather than sugar over `group`: the
/// type is where a caller sees that the column may be absent, and there is no cast
/// back, because on those rows there is no value to give.
#[test]
fn a_rolled_up_key_is_nullable() {
    let src = "g : query { a = int, n = int } = table \"s\" \"g\"\n\
               q = g & agg { a = rollup .a, s = sum .n }\n";
    assert_eq!(ty(src, "q"), "query { a = maybe int, s = maybe int }");
    // `maybe (maybe t)` is `maybe t`: rolling up a nullable key does not add a
    // second layer of absence.
    let nullable = "g : query { a = maybe int, n = int } = table \"s\" \"g\"\n\
                    q = g & agg { a = rollup .a, s = sum .n }\n";
    assert_eq!(ty(nullable, "q"), "query { a = maybe int, s = maybe int }");
    // `cube` is the same shape of promise.
    let cube = "g : query { a = int, n = int } = table \"s\" \"g\"\n\
                q = g & agg { a = cube .a, s = sum .n }\n";
    assert_eq!(ty(cube, "q"), "query { a = maybe int, s = maybe int }");
}

#[test]
fn constants_lift_and_widen() {
    assert_eq!(
        ty("q = orders & select { x = .amount * 2, one = 1 }\n", "q"),
        "query { x = float, one = int }"
    );
    assert_eq!(ty("q = users & where true\n", "q"), ty("", "users"));
}

/// An integer literal is accepted wherever a wider numeric type is expected,
/// `decimal` included.
///
/// `decimal` carries parameters, so the `args.is_empty()` arm that widens `int`
/// to `float` could not reach it, and the two numeric types disagreed in a way no
/// reader could predict from the source: `.a > 2` typed against a `float` column
/// and was rejected one line later against a `decimal` one. An int is exactly
/// representable as a decimal, so this is the same concession, not a new one — and
/// it is one-directional, as widening must be.
#[test]
fn an_int_literal_widens_to_decimal() {
    let src = "m : query { total = decimal 18 2 } = table \"s\" \"m\"\n\
               q = m & select { a = .total > 2, b = .total == 2, c = .total <= 2 }\n";
    assert_eq!(ty(src, "q"), "query { a = bool, b = bool, c = bool }");
    // Every comparison agrees, which is what the parameters were hiding.
    let src = "m : query { total = decimal 18 2 } = table \"s\" \"m\"\n\
               q = m & select { x = .total != 2, y = .total < 2, z = .total >= 2 }\n";
    assert_eq!(ty(src, "q"), "query { x = bool, y = bool, z = bool }");
    // Widening is one-directional: a float literal is still not a decimal, and
    // an int literal is still not a float where the float is the *subject*.
    let src = "m : query { total = decimal 18 2 } = table \"s\" \"m\"\n\
               q = m & select { x = .total + 2.5 }\n";
    assert!(
        ty_err(src, "q").is_some(),
        "a float literal must not become a decimal: {}",
        ty(src, "q")
    );
}

/// The widening rule reaches a literal in *argument* position, not only in a
/// comparison.
///
/// `an_int_literal_widens_to_decimal` covers `.total > 2`, which goes through the
/// `expr`-wrapped arm of `coerce`. The bare-scalar arm required its target to have
/// no arguments, so `decimal p s` — the one scalar that carries arguments — was
/// excluded there, and `f : decimal 10 2 -> …` rejected `f 1` while
/// `f : float -> …` accepted it. Same concession, two answers, decided by
/// whether the constructor happened to take arguments.
#[test]
fn an_int_literal_widens_where_a_decimal_argument_is_expected() {
    let src = "f : decimal 10 2 -> decimal 10 2 = x => x
q = f 1
";
    assert_eq!(ty(src, "q"), "decimal 10 2");
    // The comparison route still works, so the two agree.
    let src = "m : query { total = decimal 18 2 } = table \"s\" \"m\"\n\
               q = m & select { a = .total > 2 }
";
    assert_eq!(ty(src, "q"), "query { a = bool }");
    // A literal does not lift *into* a composite constructor: `maybe int` and
    // `list int` are not scalars, and turning `1` into `just 1` silently is not
    // what a type error should become.
    let src = "f : maybe int -> maybe int = x => x
q = f 1
";
    assert!(ty_err(src, "q").is_some(), "{}", ty(src, "q"));
    let src = "f : list int -> list int = x => x
q = f 1
";
    assert!(ty_err(src, "q").is_some(), "{}", ty(src, "q"));
    // Widening stays one-directional here too.
    let src = "f : decimal 10 2 -> decimal 10 2 = x => x
q = f 1.5
";
    assert!(ty_err(src, "q").is_some(), "{}", ty(src, "q"));
}

/// `case { cond -> value; ... }`: like `ifThenElse`, one row and one result
/// type for every arm, and one phase for the whole expression.
#[test]
fn case_types_like_a_multi_way_if() {
    assert_eq!(
        ty(
            "q = orders & select { b = case { .amount > 100.0 -> \"big\"; .amount > 10.0 -> \"mid\"; true -> \"small\" } }\n",
            "q"
        ),
        "query { b = string }"
    );
    // The result type comes from the arms, not from a `true` arm, and the
    // conditions are lifted like any other literal (`0` becomes a float
    // when it shares an arm's type with one).
    assert_eq!(
        ty(
            "q = orders & select { b = case { .amount > 100.0 -> 1; true -> 0 } }\n",
            "q"
        ),
        "query { b = int }"
    );
    assert_eq!(
        ty(
            "q = orders & select { b = case { .amount > 100.0 -> 1.5; true -> 0 } }\n",
            "q"
        ),
        "query { b = float }"
    );
    // An arm may be a whole expression over the input row, and the default
    // arm may stand alone when there is nothing to test against.
    assert_eq!(
        ty(
            "people : query { id = int, score = int } = table \"p\" \"people\"\n\
             q = people & select { b = case { .score > 10 -> .score; true -> 0 } }\n",
            "q"
        ),
        "query { b = int }"
    );
    assert_eq!(
        ty(
            "people : query { id = int, score = int } = table \"p\" \"people\"\n\
             q = people & select { b = case { true -> 7 } }\n",
            "q"
        ),
        "query { b = int }"
    );
    // The arms' phase is the expression's: a case of aggregates is an
    // aggregate, and is allowed exactly where `sum` is. Both arms must agree
    // on type, so each is `coalesce`d — `sum` itself is a `maybe`.
    assert_eq!(
        ty(
            "q = orders & agg { k = group .user_id, b = case { count > 3 -> coalesce 0.0 (sum .amount); true -> 0.0 } }\n",
            "q"
        ),
        "query { k = int, b = float }"
    );
    // And with `maybe` arms, the result is a `maybe`.
    assert_eq!(
        ty(
            "q = orders & agg { k = group .user_id, b = case { count > 3 -> sum .amount; true -> sum .amount } }\n",
            "q"
        ),
        "query { k = int, b = maybe float }"
    );
}

/// The mistakes a `case` can make: arms that disagree, conditions that are not
/// booleans, conditions over a different row, and no arm at all.
///
/// The messages are asserted as observed, and each one names the *arm* at
/// fault rather than the `case` as a whole — which is what the `ExprKind::Case`
/// spans are for. The condition cases come back through `select`'s field, so
/// they carry the `field \`b\`:` prefix the projection adds.
#[test]
fn case_rejects_mismatched_arms() {
    let e = err(
        "q = orders & select { b = case { .amount > 1.0 -> 1; true -> \"x\" } }\n",
        "q",
    );
    assert!(e.contains("expected int, found string"), "{e}");
    // A condition has to be a bool, and the message names the condition —
    // not the arm and not the whole case.
    let e = err(
        "q = orders & select { b = case { .amount -> 1; true -> 2 } }\n",
        "q",
    );
    assert!(e.contains("expected bool, found float"), "{e}");
    // Every condition and value is read against the *same* row, so a
    // condition that names a column the input does not have fails here
    // rather than silently in SQL.
    let e = err(
        "q = orders & select { b = case { .nope > 1 -> 1; true -> 2 } }\n",
        "q",
    );
    assert!(e.contains("no column `nope`"), "{e}");
    // A `case` with no arm at all has no result type, so it is refused
    // rather than given a made-up one.
    let e = err("q = orders & select { b = case {} }\n", "q");
    assert!(e.contains("at least one arm"), "{e}");
    // A `case` whose last arm is conditional has a hole: SQL's `CASE` yields
    // NULL for a row no arm matches, which the arms present would type as
    // non-null. Refusing it is what keeps the result type honest.
    let e = err(
        "q = orders & select { b = case { .amount > 1.0 -> 1 } }\n",
        "q",
    );
    assert!(e.contains("default arm"), "{e}");
    let e = err(
        "q = orders & select { b = case { .amount > 1.0 -> 1; .amount > 2.0 -> 2 } }\n",
        "q",
    );
    assert!(e.contains("default arm"), "{e}");
}

/// A condition that decides a branch must not be nullable, exactly as a
/// `where` predicate must not be: a NULL cannot choose an arm, and both SQL and
/// Cagara decline to define which one it would pick.
///
/// `case` gets this from the ordinary machinery — the condition is compared
/// against `expr ?g ?r bool` like any other argument, and a `maybe` is refused
/// there. The message is the one `where` gives, which is the point: there is
/// one rule and one way of stating it, not a rule per conditional form.
#[test]
fn case_rejects_a_nullable_condition() {
    let nullable = "people : query { id = int, score = maybe int } = table \"p\" \"people\"\n";
    let e = err(
        &format!(
            "{nullable}q = people & select {{ b = case {{ .score > 10 -> 1; true -> 2 }} }}\n"
        ),
        "q",
    );
    assert!(
        e.contains("non-null") && (e.contains("??") || e.contains("coalesce")),
        "{e}"
    );
    // `coalesce` clears it, and what the arm *produces* may be a `maybe` as
    // long as every arm agrees.
    assert_eq!(
        ty(
            &format!("{nullable}q = people & select {{ b = case {{ coalesce 0 .score > 10 -> 1; true -> 2 }} }}\n"),
            "q"
        ),
        "query { b = int }"
    );
}

/// The arms of a `case` share one phase, so a case of aggregates is an
/// aggregate and belongs where `sum` belongs.
#[test]
fn case_takes_the_phase_of_its_arms() {
    assert_eq!(
        ty(
            "q = orders & agg { k = group .user_id, b = case { count > 3 -> coalesce 0.0 (sum .amount); true -> 0.0 } }\n",
            "q"
        ),
        "query { k = int, b = float }"
    );
    // ...which is why one does not fit in a `select` field beside plain
    // columns: the same rule that rejects `select { n = sum .amount }`.
    let e = err(
        "q = orders & select { k = .user_id, b = case { count > 3 -> coalesce 0.0 (sum .amount); true -> 0.0 } }\n",
        "q",
    );
    assert!(e.contains("aggregate"), "{e}");
}

#[test]
fn let_polymorphism_across_schemas() {
    let src = "people : query { age = int, city = string } = table \"p\" \"people\"\n\
               adult = .age >= 18\n\
               a = users & where adult\n\
               b = people & where adult\n";
    ty(src, "a");
    ty(src, "b");
}

#[test]
fn polymorphic_field_helpers_are_independent_of_definition_order() {
    // Every helper is generalized once, then instantiated afresh at each use.
    // Varying both the helper declaration order and the order of their users
    // should therefore not change any inferred result. This is a small,
    // deterministic substitute for a property test over the common HM shape.
    let helper_orders = [
        "adult = .age >= 18\nnamed = .name == \"ada\"\n",
        "named = .name == \"ada\"\nadult = .age >= 18\n",
    ];
    let use_orders = [
        "a = users & where adult\n\
         b = metrics & where adult\n\
         c = users & where named\n",
        "b = metrics & where adult\n\
         c = users & where named\n\
         a = users & where adult\n",
    ];
    let metrics = "metrics : query { age = float, name = string } = table \"public\" \"metrics\"\n";

    for helpers in helper_orders {
        for uses in use_orders {
            let source = format!("{helpers}{metrics}{uses}");
            let rs = types(&source);
            assert_eq!(
                result(&rs, "adult").as_deref(),
                Ok("expr ?a { age = ?b | ?c } bool"),
                "the helper scheme changed with declaration/use order: {rs:?}"
            );
            assert_eq!(
                result(&rs, "named").as_deref(),
                Ok("expr ?a { name = ?b | ?c } bool"),
                "the helper scheme changed with declaration/use order: {rs:?}"
            );
            // Row field order is a separate presentation detail of the
            // constraint solver, so compare the semantic field sets here.
            let mut a = row_of(&source, "a");
            let mut b = row_of(&source, "b");
            let mut c = row_of(&source, "c");
            a.sort();
            b.sort();
            c.sort();
            assert_eq!(
                a,
                vec!["active = bool", "age = int", "id = int", "name = string"],
                "int-row instantiation changed with order: {rs:?}"
            );
            assert_eq!(
                b,
                vec!["age = float", "name = string"],
                "float-row instantiation changed with order: {rs:?}"
            );
            assert_eq!(
                c,
                vec!["active = bool", "age = int", "id = int", "name = string"],
                "second helper instantiation changed with order: {rs:?}"
            );
        }
    }
}

#[test]
fn scalar_type_errors() {
    assert!(
        err("q = users & select { x = .name ++ 1 }\n", "q").contains("expected string, found int")
    );
    assert!(err("q = users & limit .name\n", "q").contains("type mismatch"));
    let e = err("f = x => { a = x ++ \"!\", b = x + 1 }\n", "f");
    assert!(
        e.contains("no overload of `+`"),
        "lambda parameters are monomorphic: {e}"
    );
}

/// A parameter's annotation is a type, not a comment.
///
/// The parameter is bound to it before the body is visited, so the body is
/// checked against what the reader wrote rather than against whatever its
/// first use happens to imply.
#[test]
fn a_parameter_annotation_fixes_the_parameter_type() {
    assert_eq!(
        ty("f = (q : query { id = int }) => q\n", "f"),
        "query { id = int } -> query { id = int }"
    );
    // Body side: `+` has no `string` instance, and the parameter is a string.
    assert!(err("f = (x : string) => x + 1\n", "f").contains("no overload of `+`"));
    // Use side: an argument that does not fit is caught where it is passed
    // — here the closed row says the stage reads one column, so the extra
    // ones are named as the problem.
    assert!(
        err("f = (x : query { id = int }) => x\nq = users & f\n", "q").contains("no column `name`")
    );
}

/// When the expectation is also known, the two must agree — the annotation
/// is not silently discarded in favour of the expected type.
#[test]
fn a_parameter_annotation_meets_the_expected_type() {
    assert_eq!(ty("f : int -> int = (x : int) => x\n", "f"), "int -> int");
    assert!(
        err("f : int -> int = (x : string) => x\n", "f").contains("does not match its signature")
    );
}

/// An annotation's type variables relate the rows it mentions: `r` in
/// `expr ?g ?r bool` is one unknown throughout the annotation, so the parameter
/// and the result are over the same row. They are *not* the rigid universals
/// a signature's variables are — the row is whatever the argument turns out
/// to be — which is why `where (p && .active)` type-checks.
#[test]
fn a_parameter_annotation_can_relate_rows() {
    let src = "keep = (p : expr col ?r bool) => where p\n\
                   a = users & keep .active\n\
                   b = orders & keep (.amount > 1.0)\n";
    assert_eq!(ty(src, "keep"), "expr col ?a bool -> query ?a -> query ?a");
    assert_eq!(
        ty(src, "a"),
        "query { id = int, name = string, age = int, active = bool }"
    );
    assert_eq!(
        ty(src, "b"),
        "query { id = int, user_id = int, amount = float, status = string }"
    );
    // A row variable in an annotation is *filled* by the argument, so the
    // body can read the columns of the row it received. A signature's `r`
    // is a universal and could not.
    assert_eq!(
            ty(
                "keep2 = (p : expr col ?r bool) => q => where (p && .active) q\n",
                "keep2"
            ),
            "expr col { active = bool | ?a } bool -> query { active = bool | ?a } -> query { active = bool | ?a }"
        );
}

#[test]
fn signatures_are_checked() {
    assert!(err("f : int -> string = x => x + 1\n", "f").contains("does not match its signature"));
    assert!(err("g : ?a -> int = x => x\n", "g").contains("signature"));
    ty("h : ?a -> ?a = x => x\n", "h");
    ty(
        "a : row (mapValue (expr agg ?r) ?s) -> query ?r -> query ?s = agg\n",
        "a",
    );
    // `agg` and `win` are phases now: they take no arguments, and an expression
    // is written `expr agg <row> <value>`.
    assert!(err("bad : agg (int) = count\n", "bad").contains("takes 0 type argument"));
}

#[test]
fn schema_errors() {
    assert!(err("q = users & where (.salary > 1)\n", "q").contains("no column `salary`"));
    assert!(
        err("q = users & select { id = .id } & where (.age > 1)\n", "q")
            .contains("no column `age`")
    );
    assert!(err("q = users & where .name\n", "q").contains("bool"));
    assert!(err("q = users & where (.name >= 18)\n", "q").contains("expected string, found int"));
}

#[test]
fn phase_errors() {
    assert!(err("q = users & agg { t = sum (sum .age) }\n", "q").contains("cannot nest"));
    assert!(err("q = users & agg { n = count, name = .name }\n", "q").contains("not grouped"));
    assert!(err(
        "q = users & agg { x = coalesce 0 (sum .age) + .age }\n",
        "q"
    )
    .contains("ungrouped"));
    assert!(err("q = users & agg { x = .age + sum .age }\n", "q").contains("ungrouped"));
    assert!(err("q = users & where (count >= 1)\n", "q").contains("aggregate"));
    let where_aggregate = err(
        "orders : query { amount = float, id = int } = table \"public\" \"orders\"\n\
         q = orders & where ((sum .amount ?? 0.0) > 100.0)\n",
        "q",
    );
    assert!(
        where_aggregate.contains("`where` cannot filter on an aggregate")
            && where_aggregate.contains("filter the output of an `agg` stage"),
        "{where_aggregate}"
    );
    assert!(err("q = users & select { n = count }\n", "q").contains("belong in `agg`"));
    let where_window = err(
        "q = users & where (rowNumber { order = [asc .id] } <= 3)\n",
        "q",
    );
    assert!(
        where_window.contains("`where` cannot filter on a window function")
            && where_window.contains("`select` it first, then filter the new column"),
        "{where_window}"
    );
    let where_true_window = err(
        "q = users & whereTrue (just (rowNumber { order = [asc .id] } <= 3))\n",
        "q",
    );
    assert!(
        where_true_window.contains("`where` cannot filter on a window function"),
        "{where_true_window}"
    );
    assert!(err(
        "q = users & select { r = rowNumber { order = [sum .id] } }\n",
        "q"
    )
    .contains("plain column"));
}

#[test]
fn window_types() {
    let src = "spec = { partition = [.user_id], order = [desc .id] }\n\
               q = orders & select { id = .id, rn = rowNumber spec, prev = lag spec .amount }\n";
    assert_eq!(
        ty(src, "q"),
        "query { id = int, rn = int, prev = maybe float }"
    );
    assert!(err(
        "q = users & select { r = rowNumber { bogus = [.id] } }\n",
        "q"
    )
    .contains("unknown window spec field"));
}

#[test]
fn join_errors() {
    assert!(err("q = orders & innerJoin users (.user_id == .id)\n", "q").contains("which input"));
    // `.<x` outside a join predicate: there is no join row to read, so the message
    // names the spelling rather than a kind mismatch.
    let e = err("q = users & where (.<id == 1)\n", "q");
    assert!(e.contains("can only be used in a join predicate"), "{e}");
    // Comparing an `int` key to a `string` one: `==` is an overload set, so the
    // message lists the candidates and names the argument that disagrees.
    let e = err("q = orders & innerJoin users (.<user_id == .>name)\n", "q");
    // The two columns' types meet in `==`'s single type parameter, so the
    // disagreement is reported at the column that carries the other type.
    assert!(
        e.contains("field `name`") && e.contains("type mismatch"),
        "{e}"
    );
    assert!(
        err("q = orders & innerJoin users (.<nope == .>id)\n", "q").contains("no column `nope`")
    );
}

#[test]
fn update_merges_over_the_input_row() {
    assert_eq!(
        ty("u = update\n", "u"),
        "row (mapValue (expr win ?a) ?b) -> query ?a -> query (merge ?a ?b)"
    );
    // An overwritten field keeps its position; the rest pass through.
    assert_eq!(
        ty("q = users & update { age = .age + 1 }\n", "q"),
        "query { id = int, name = string, age = int, active = bool }"
    );
    // A name the input does not have is appended, in field order.
    assert_eq!(
        ty("q = users & update { label = .name }\n", "q"),
        "query { id = int, name = string, age = int, active = bool, label = string }"
    );
    assert_eq!(
        ty("q = users & update { age = 0, tag = \"x\" }\n", "q"),
        "query { id = int, name = string, age = int, active = bool, tag = string }"
    );
    // An overwrite may change a field's type.
    assert_eq!(
        ty("q = users & update { age = 1.5 }\n", "q"),
        "query { id = int, name = string, age = float, active = bool }"
    );
    // Only the first field's own position matters: `update` is not `select`.
    assert_eq!(
        ty("q = users & update { name = \"x\", id = 9 }\n", "q"),
        "query { id = int, name = string, age = int, active = bool }"
    );
    // It composes with the rest of the pipeline, and a later stage sees the
    // new column.
    assert_eq!(
        ty(
            "q = users & update { n = .age + 1 } & where (.n > 3) & select { a = .n }\n",
            "q"
        ),
        "query { a = int }"
    );
}

#[test]
fn field_records_check_without_a_projection_primitive() {
    let patch = "patch : row (mapValue (expr win { id = int, keep = bool }) { id = string, old = int }) =\n\
                 { id = \"new\", old = .id }\n\
                 t : query { id = int, keep = bool } = table \"s\" \"t\"\n\
                 q = t & update patch\n";
    assert_eq!(
        ty(patch, "q"),
        "query { id = string, keep = bool, old = int }"
    );
    compiles(patch, "q").unwrap();
    for (src, reason) in [
        (
            "p : row (mapValue (expr win { a = int }) { x = bool }) = { x = .a }\n",
            "expected bool",
        ),
        (
            "p : row (mapValue (expr win { a = int }) { x = int }) = { x = .b }\n",
            "no column `b`",
        ),
        (
            "p : row (mapValue (expr win ?r) { x = int }) = { x = count }\n",
            "aggregate",
        ),
        (
            "p : row (mapValue (expr col { a = int }) { x = int }) = { x = rowNumber {} }\n",
            "expected at most col",
        ),
        (
            "p : row (mapValue (expr ?g { a = int }) { x = int }) = { x = count }\n",
            "arbitrary",
        ),
        ("p : expr int int (row bool) -> int = p => 1\n", "Phase"),
        (
            "p : row (mapValue (expr int ?r) ?s) -> int = p => 1\n",
            "Phase",
        ),
        (
            "p : row (mapValue (expr win int) ?s) -> int = p => 1\n",
            "Row",
        ),
        (
            "p : row (mapValue (expr win ?r) int) -> int = p => 1\n",
            "Row",
        ),
    ] {
        let why = err(src, "p");
        assert!(why.contains(reason), "{src}: {why}");
    }
    assert_eq!(
        ty("q = users & update { pos = rowNumber {} }\n", "q"),
        "query { id = int, name = string, age = int, active = bool, pos = int }"
    );
}

#[test]
fn update_preserves_an_unknown_tails_field_positions() {
    let src = "t : query { a = int, old = bool, id = int } = table \"s\" \"t\"\n\
               patch : query { a = int | ?r } -> query (merge { a = int | ?r } { id = string }) = q => q & update { id = \"changed\" }\n\
               q = patch t\n";
    assert_eq!(ty(src, "q"), "query { a = int, old = bool, id = string }");
}

#[test]
fn update_cannot_claim_an_unrelated_result_row() {
    for body in ["update", "primitive \"__update\""] {
        for result in ["?r", "{ bogus = int }", "(merge ?s ?r)"] {
            let src = format!(
                "p : row (mapValue (expr win ?r) ?s) -> query ?r -> query {result} = {body}\n"
            );
            let why = err(&src, "p");
            assert!(why.contains("does not match its signature"), "{why}");
        }
    }
}

#[test]
fn update_errors() {
    // An aggregate is not allowed in `update` any more than in `select`.
    assert!(err("q = users & update { n = count }\n", "q").contains("belong in `agg`"));
    assert!(err("q = users & update { n = .nope }\n", "q").contains("no column `nope`"));
    assert!(err("q = users & update { a = 1, a = 2 }\n", "q").contains("twice"));
    assert!(err("q = users & update { }\n", "q").contains("at least one field"));
}

#[test]
fn field_shorthand_selects_columns() {
    // `{.a, .b}` is `{a = .a, b = .b}`: selecting columns is plain `select`
    // now that the shorthand exists.
    assert_eq!(
        ty("q = users & select {.name, .id}\n", "q"),
        "query { name = string, id = int }"
    );
    assert_eq!(
        ty("q = users & select {.id, label = .name}\n", "q"),
        "query { id = int, label = string }"
    );
    assert_eq!(
        ty("q = users & select {.id, .name, .age, .active}\n", "q"),
        "query { id = int, name = string, age = int, active = bool }"
    );
    // The shorthand works anywhere a record does, including `update`.
    assert_eq!(
        ty("q = orders & select {.id, amount = .amount + 1.0}\n", "q"),
        "query { id = int, amount = float }"
    );
    assert_eq!(
        ty("q = users & select {.id} & select {.id}\n", "q"),
        "query { id = int }"
    );
    // A missing column is still a missing column.
    assert!(err("q = users & select {.nope}\n", "q").contains("no column `nope`"));
}

#[test]
fn update_renames_and_recomputes() {
    // Renaming a column is `update` with the value moved to the new name;
    // the old name keeps its place unless it is redefined.
    assert_eq!(
        ty(
            "q = users & update { user_id = .id, label = .name }\n",
            "q"
        ),
        "query { id = int, name = string, age = int, active = bool, user_id = int, label = string }"
    );
    // An update feeding a join and a later select is fully typed.
    assert_eq!(
        ty(
            "q = orders & update { order_id = .id } \
             & select { order_id = .order_id, user_id = .user_id } \
             & innerJoin (users & select { id = .id, name = .name }) (.<user_id == .>id) \
             & select { o = .order_id, n = .name }\n",
            "q"
        ),
        "query { o = int, n = string }"
    );
    // A transformation is reusable through an ordinary definition.
    let src = "keep = q => q & select {.id}\na = users & keep\nb = orders & keep\n";
    assert_eq!(ty(src, "a"), "query { id = int }");
    assert_eq!(ty(src, "b"), "query { id = int }");
    // A list of strings is just a list of strings now, so it is not a sort
    // key: that used to be a key mapper's argument list.
    assert!(err("q = users & order [\"id\"]\n", "q").contains("type mismatch"));
}

#[test]
fn overloads_resolve_by_type() {
    assert_eq!(
        ty(
            "q = users & select { a = .age + 1, s = .name ++ \"!\", f = negate .age }\n",
            "q"
        ),
        "query { a = int, s = string, f = int }"
    );
    // Leftover literals default before overloads are forced.
    assert_eq!(
        ty("q = users & select { x = 1 + 2 }\n", "q"),
        "query { x = int }"
    );
    // A helper with an open overload stays generic and works at both types.
    let src = "people : query { n = int, x = float } = table \"p\" \"people\"\n\
               twice = x => x + x\nq = people & select { a = twice .n, b = twice .x }\n";
    assert_eq!(ty(src, "q"), "query { a = int, b = float }");
    assert!(err("q = users & select { b = .active + .active }\n", "q")
        .contains("no overload of `+` matches"));
    // `+` is numeric only; strings use `<>`, and there are no conversions.
    assert!(err("q = users & select { s = .name + .name }\n", "q")
        .contains("no overload of `+` matches"));
    // Mixing `float` and `int` is refused, whichever sentence reports it: the
    // arithmetic overloads are per type, so one of the two operands is at fault.
    let e = err("q = orders & select { x = .amount + .user_id }\n", "q");
    assert!(
        e.contains("no overload of `+`") || e.contains("type mismatch"),
        "{e}"
    );
    assert!(e.contains("int") && e.contains("float"), "{e}");
    assert!(err("q = users & select { s = .name ++ .age }\n", "q").contains("type mismatch"));
    // `%` has an `int` overload only: a float remainder has to be spelled
    // out, and the docs say so. Pinned here because `+ - * /` do have both.
    assert!(err("q = orders & select { x = .amount % 2.0 }\n", "q")
        .contains("expected int, found float"));
}

/// A type position named with something that is not a built-in constructor is a
/// **type parameter**, not an unknown type.
///
/// Signatures carry their parameters implicitly, so `id : ?a -> a` works; the
/// An overload that fails on a `maybe` says which one, and how to fix it.
///
/// The mismatch path has carried this advice since the `??` fix landed; overload
/// resolution fails before unification does, so `.n + .n` on a `maybe int` used to
/// stop at "no overload of `+` matches". Both paths now say the same two things.
#[test]
fn an_overload_on_a_maybe_says_how_to_take_it_out() {
    let e = err(
        "m : query { n = maybe int } = table \"s\" \"m\"\n\
         q = m & select { x = .n + .n }\n",
        "q",
    );
    assert!(e.contains("no overload of `+` matches"), "{e}");
    assert!(e.contains("`maybe int` is nullable"), "{e}");
    assert!(e.contains("`x ?? default`"), "{e}");
    // The same sentence for money, whose parameters are not optional either.
    let e = err(
        "m : query { a = maybe (decimal 10 2) } = table \"s\" \"m\"\n\
         q = m & select { x = .a + .a }\n",
        "q",
    );
    assert!(e.contains("`maybe (decimal 10 2)` is nullable"), "{e}");
    assert!(e.contains("`x ?? default`"), "{e}");
}

/// A diagnostic that knows its fix carries it, as data the editor can apply.
///
/// The join warning names a rename it could not previously perform, and the
/// `maybe` used as a value comes with the `coalesce` that makes it one. The
/// A join whose inputs share a column needs no fix, because the compiler makes it.
///
/// This test used to check that the *suggestion* on the join warning named the
/// right operand and the predicate — the machinery that carries an edit from the
/// checker to the editor. There is no warning now: the shared column is renamed to
/// `right_<name>` (`rules::join_columns`), so there is nothing to suggest and
/// nothing to lose. The machinery is still exercised by every diagnostic that has
/// a fix; what matters here is that the answer is right without one.
#[test]
fn a_shared_join_column_needs_no_fix() {
    let src = "a : query { id = int, x = int } = table \"s\" \"a\"\n\
               b : query { id = int, y = int } = table \"s\" \"b\"\n\
               q = a & innerJoin b (.<id == .>id)\n";
    let ws = Workspace::from_source(src);
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let tc = check(&ws);
    assert!(
        tc.warnings().is_empty(),
        "a renamed collision loses nothing, so it says nothing: {:?}",
        tc.warnings()
    );
    // The right column is reachable under its new name.
    let q = ty(
        "a : query { id = int, x = int } = table \"s\" \"a\"\n\
         b : query { id = int, y = int } = table \"s\" \"b\"\n\
         q = a & innerJoin b (.<id == .>id) & select { .id, .right_id, .x, .y }\n",
        "q",
    );
    assert_eq!(q, "query { id = int, right_id = int, x = int, y = int }");
}

/// `limit` then `offset` is advice, not an error.
///
/// `limit n & offset m` takes `n` rows and then skips `m` of them, so it is
/// `LIMIT 0` whenever `m >= n` — a query that runs and answers with nothing. The
/// two stages are legal in either order and mean different things, so this is a
/// warning; the point is that a silent empty page is almost never what was meant.
///
/// It is also the first warning the language has again: the join-collision one was
/// removed when the collision became a rename, and the channel outlived it.
#[test]
fn limit_then_offset_is_advised_against() {
    let bad = "t : query { a = int } = table \"p\" \"t\"\n\
               q = t & limit 20 & offset 40\n";
    let w = warnings(bad);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`limit` then `offset`"), "{w:?}");
    assert!(w[0].contains("offset 40 & limit 20"), "{w:?}");
    // A warning, not a failure: the query still compiles.
    assert_eq!(ty(bad, "q"), "query { a = int }");

    // The other order is what a page is, and says nothing.
    let good = "t : query { a = int } = table \"p\" \"t\"\n\
                q = t & offset 40 & limit 20\n";
    assert!(warnings(good).is_empty(), "{:?}", warnings(good));
}

/// `rename "to" "from"` renames one column and keeps the rest.
///
/// It is one stage, not `update` followed by `omit`, so the two things that
/// composition gets wrong are errors: a source name the row does not have (which
/// `update` would *append* as a new column) and a target name already taken (which
/// `update` would overwrite in silence).
#[test]
fn rename_moves_one_column_and_keeps_the_others() {
    let src = "t : query { id = int, age = int } = table \"p\" \"t\"\n\
               q = t & rename \"years\" \"age\"\n";
    assert_eq!(
        ty(src, "q"),
        "query { id = int, years = int }",
        "the old name is gone and the new one has its type"
    );
    // The renamed column is readable, which is the whole point: the type says
    // `years`, so `.years` must resolve.
    assert_eq!(
        ty(
            "t : query { id = int, age = int } = table \"p\" \"t\"\n\
             q = t & rename \"years\" \"age\" & select { .id, .years }\n",
            "q"
        ),
        "query { id = int, years = int }"
    );
    // A misspelled source is an error, not a silently added column. Both refusals
    // come from the normalizer — the checker only knows the row shape — so they
    // are read through `compile`.
    let compile_err = |src: &str| -> String {
        let diags: Vec<String> = crate::compile::compile(&Workspace::from_source(src))
            .queries
            .iter()
            .filter_map(|q| q.result.as_ref().err().map(|d| d.message.clone()))
            .collect();
        assert_eq!(diags.len(), 1, "{diags:?}");
        diags.into_iter().next().expect("one diagnostic")
    };
    let e = compile_err(
        "t : query { id = int, age = int } = table \"p\" \"t\"\n\
         q = t & rename \"years\" \"nope\"\n",
    );
    assert!(e.contains("no column `nope`"), "{e}");
    // So is renaming onto a name that exists.
    let e = compile_err(
        "t : query { id = int, age = int } = table \"p\" \"t\"\n\
         q = t & rename \"id\" \"age\"\n",
    );
    assert!(e.contains("already a column"), "{e}");
    // Two in a row compose.
    assert_eq!(
        ty(
            "t : query { id = int, age = int } = table \"p\" \"t\"\n\
             q = t & rename \"years\" \"age\" & rename \"ident\" \"id\"\n",
            "q"
        ),
        "query { ident = int, years = int }"
    );
}

/// A user typo is never reported as a compiler fault.
///
/// `rowNumber {partition = [asc .k]}` reached `as_expr` with a sort key and came
/// out as "internal error in `main`: this argument is not an expression". That
/// tells the reader the compiler is broken when they wrote `asc` in the one place
/// a key has no direction — `partition` groups rows, it does not sort them. The
/// message names the fix.
/// A sort key in *any* expression position is a program error, not an internal one.
///
/// `order` and a window spec take `[asc .k]`, and `select { … }` is written with the
/// same bracket-and-brace shape, so `select { ks = [asc .k] }` is a reasonable thing
/// to try. It reached the normalizer as an argument of the wrong *kind*, which
/// classified it `Fault::Compiler` and printed "internal error in `q`" — the one
/// phrasing that tells a reader the bug is ours rather than that `asc` has no meaning
/// outside a key position. The `partition` case below was fixed first; this is the
/// same fix at the generic expression position, so every such use gets it.
#[test]
fn a_sort_key_in_an_expression_position_is_a_program_error() {
    let src = "t : query { k = int } = table \"p\" \"t\"\n\
               q = t & select { ks = [asc .k] }\n";
    let diags: Vec<String> = crate::compile::compile(&Workspace::from_source(src))
        .queries
        .iter()
        .filter_map(|q| q.result.as_ref().err().map(|d| d.message.clone()))
        .collect();
    assert_eq!(diags.len(), 1, "{diags:?}");
    let e = &diags[0];
    assert!(e.contains("a sort key is not an expression"), "{e}");
    assert!(!e.contains("internal error"), "{e}");
}

#[test]
fn a_misplaced_sort_key_is_a_program_error() {
    let src = "t : query { k = int } = table \"p\" \"t\"\n\
               q = t & select { r = rowNumber {partition = [asc .k]} }\n";
    // The refusal comes from the normalizer, so the message is reached through
    // `compile`, not the checker.
    let diags: Vec<String> = crate::compile::compile(&Workspace::from_source(src))
        .queries
        .iter()
        .filter_map(|q| q.result.as_ref().err().map(|d| d.message.clone()))
        .collect();
    assert_eq!(diags.len(), 1, "{diags:?}");
    let e = &diags[0];
    assert!(e.contains("a partition key has no direction"), "{e}");
    assert!(e.contains("partition = [.k]"), "{e}");
    assert!(!e.contains("internal error"), "{e}");

    // The spelling it suggests works.
    let ok = "t : query { k = int } = table \"p\" \"t\"\n\
              q = t & select { r = rowNumber {partition = [.k]} }\n";
    assert_eq!(ty(ok, "q"), "query { r = int }");
}

/// A printed type can be pasted back into a signature.
///
/// `--types` and the diagnostics are the only way a reader learns a helper's
/// inferred type, so a type they cannot write is a type they cannot use. The row
/// formers used to print as `merge(a, b)` — a call syntax this language does not
/// have — so `f : query ?a -> query merge(?a, { value = int })` was a *syntax
/// error*. They print as application now, parenthesized where they sit in an
/// argument position, because juxtaposition is greedy: `query removeKey "a" ?r`
/// reads as `query` applied to three things.
#[test]
fn a_printed_type_is_writable() {
    let src = "f = r => r & omit \"a\"\n\
               g = r => r & prefix \"p_\"\n\
               h = q => q & unnest [1]\n";
    for (name, printed) in [
        ("f", "query ?a -> query (removeKey \"a\" ?a)"),
        ("g", "query ?a -> query (keyMap (prefix \"p_\") ?a)"),
        ("h", "query ?a -> query (merge ?a { value = int })"),
    ] {
        assert_eq!(ty(src, name), printed, "{name}");
        // The printed form is a signature the checker accepts, written above a
        // body that has that type.
        let round = format!(
            "{name} : {printed} = {}",
            match name {
                "f" => "r => r & omit \"a\"",
                "g" => "r => r & prefix \"p_\"",
                _ => "q => q & unnest [1]",
            }
        );
        assert_eq!(
            ty(&format!("{round}\n"), name),
            printed,
            "{name} round-trip"
        );
    }
}

/// `(e : ty)` checks the expression against the type instead of inferring it.
///
/// Inference had no escape hatch below a definition: a definition and a lambda
/// parameter could be annotated, a sub-expression could not. The annotation
/// constrains the *value's* type — not the row or the phase, which are properties
/// of where the expression was written — and it erases: the SQL is the
/// expression's own.
///
/// Erasing is sound only when there is nothing to erase: an expression that reads
/// a row has no plain type, so **ascribing one to a bare type is refused**
/// (`an_ascription_to_a_bare_type_does_not_drop_a_row`). Inside a `select` the
/// ordinary `(.a : int)` still works — the result there keeps the `expr` shape and
/// the row comes from the stage.
#[test]
fn a_type_ascription_constrains_and_erases() {
    let src = "t : query { a = int, s = string } = table \"p\" \"t\"\n\
               q = t & select { x = (.a : int), y = (.a + (1 : int)) }\n";
    assert_eq!(
        ty(src, "q"),
        "query { x = int, y = int }",
        "the ascription keeps the value's type"
    );

    // It is a *check*, not a cast: a column of the wrong type is an error, in the
    // same words an unannotated mismatch gets.
    let src = "t : query { s = string } = table \"p\" \"t\"\n\
               q = t & select { x = (.s : int) }\n";
    let e = err(src, "q");
    assert!(e.contains("type mismatch"), "{e}");
    assert!(e.contains("expected int, found string"), "{e}");

    // A scalar definition is where an annotation is most useful: there is no
    // row to supply the type.
    assert_eq!(ty("x : int = (5 : int)\n", "x"), "int");
}

/// An ascription to a bare type erases the expression, so it may not hide a row.
///
/// `(x : int)` where `x : expr { a = int } int` used to produce a plain `int`
/// while the generated SQL still read `a`: the type said the value was a scalar
/// and the value depended on the row. This is the same condition `coerce`'s
/// (Drop) arm applies — `EFFECT-SYSTEM.md` §5.3 — enforced on the other path that
/// erases, the ascription's own type.
#[test]
fn an_ascription_to_a_bare_type_does_not_drop_a_row() {
    // Refused, and the message names both ways to keep the row.
    let e = ty_err(
        "u : query { a = int } = table \"s\" \"u\"\n\
         g = (x : expr ?g { a = int } int) => (x : int)\n",
        "g",
    )
    .expect("a row-reading expression has no bare type");
    assert!(e.contains("reads a row"), "{e}");
    assert!(e.contains("expr ?g ?r t"), "{e}");
    // The ordinary use is untouched: in a `select` field the result keeps its
    // `expr` shape, so the ascription erases nothing.
    assert_eq!(
        ty(
            "t : query { a = int } = table \"p\" \"t\"\n\
             q = t & select { x = (.a : int) }\n",
            "q"
        ),
        "query { x = int }"
    );
    // And a genuinely row-free expression still erases.
    assert_eq!(ty("x : int = (1 + 1 : int)\n", "x"), "int");
    assert_eq!(ty("x : int = (5 : int)\n", "x"), "int");
}

/// Type names are closed: an unknown name is an error, and a type variable is
/// written with a `?` sigil.
///
/// This used to be the opposite — any bare name became a type parameter, so
/// `amount = decimal` made the column polymorphic and two definitions could read
/// it at two unrelated types, checked and wrong. `docs/CAGARA.md` said so in
/// as many words; the fix is the closed set plus a "did you mean".
#[test]
fn a_type_name_must_be_known() {
    let src = "money : query { amount = uuid } = table \"public\" \"money\"\n\
               q = money & select { s = upper .amount }\n";
    let e = err(src, "money");
    assert!(e.contains("unknown type `uuid`"), "{e}");
    assert!(
        e.contains("written with a `?`"),
        "the diagnostic must say how a type variable is written: {e}"
    );

    // A near miss names the constructor it was reaching for.
    let typo = "money : query { s = str } = table \"public\" \"money\"\n\
                q = money & select { .s }\n";
    let e = err(typo, "money");
    assert!(e.contains("did you mean `string`"), "{e}");

    // `?x` is a type variable, in a signature as well as in a row tail.
    let poly = concat!(
        "keep : expr ?g ?r int -> expr ?g ?r int = x => x\n",
        "byId : expr col { id = int | ?t } int -> query { id = int | ?t } -> query { id = int | ?t } =\n",
        "  i => q => where (.id == i) q\n",
        "q = users & byId (keep 3)\n"
    );
    assert_eq!(
        ty(poly, "q"),
        "query { id = int, name = string, age = int, active = bool }"
    );
}

#[test]
fn user_overloads() {
    let src = "describe : expr ?g ?r int -> expr ?g ?r string = sql \"CAST($1 AS TEXT)\"\n\
               describe : expr ?g ?r bool -> expr ?g ?r string = sql \"CASE WHEN $1 THEN 'yes' ELSE 'no' END\"\n\
               q = users & select { a = describe .age, b = describe .active }\n";
    assert_eq!(ty(src, "q"), "query { a = string, b = string }");
    let amb = "pick2 : expr ?g ?r int -> expr ?g ?r int = sql \"$1\"\n\
               pick2 : expr ?g ?r int -> expr ?g ?r float = sql \"$1\"\n\
               q = users & select { a = pick2 .age }\n";
    assert!(err(amb, "q").contains("ambiguous use of `pick2`"));
}

#[test]
fn residual_overloads_have_a_readable_result_type_and_stay_polymorphic() {
    let src = "above = cutoff => .amount > cutoff\n\
               large = above 100.0\n\
               nullableOrders : query { amount = maybe float } = table \"public\" \"nullable_orders\"\n\
               nullableLarge = nullableOrders & whereTrue (above (just 100.0))\n";

    let above = ty(src, "above");
    assert!(above.contains("unresolved overload `_>_`"), "{above}");
    assert!(
        above.starts_with("expr ?a { amount = ?b | ?c } ?b -> expr ?a { amount = ?b | ?c } ?d"),
        "field access should retain one shared open row: {above}"
    );
    assert!(
        above.contains("possible scalar results: bool | maybe bool"),
        "{above}"
    );
    assert_eq!(ty(src, "large"), "expr ?a { amount = float | ?b } bool");
    assert_eq!(ty(src, "nullableLarge"), "query { amount = maybe float }");
}

#[test]
fn overloads_need_signatures() {
    let ws = Workspace::from_source("f = 1\nf = 2\n");
    assert!(
        ws.diags
            .iter()
            .any(|d| d.message.contains("needs a type signature")),
        "{:?}",
        ws.diags
    );
}

/// An overload may replace types, never the number of parameters.
///
/// A name with two arities fits both candidates at a partial application, so
/// `f .a` came out as `ambiguous use of f` far from the definition that caused
/// it. The parameter count is therefore checked where the overloads are:
/// neither the prelude nor the corpus has a name with two arities.
#[test]
fn overloads_share_one_parameter_count() {
    let ws = Workspace::from_source(
        "f : expr ?g ?r int -> expr ?g ?r int = sql \"($1)\"\n\
         f : expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r int = sql \"($1 + $2)\"\n",
    );
    assert!(
        ws.diags
            .iter()
            .any(|d| d.message.contains("different numbers of parameters")),
        "{:?}",
        ws.diags
    );
    // Same arity, different types, is the shape overloading is for.
    let ok = Workspace::from_source(
        "g : expr ?g ?r int -> expr ?g ?r int = sql \"ABS($1)\"\n\
         g : expr ?g ?r (maybe int) -> expr ?g ?r (maybe int) = sql \"ABS($1)\"\n",
    );
    assert!(ok.diags.is_empty(), "{:?}", ok.diags);
}

#[test]
fn checker_rejects_invalid_sort_keys_and_templates() {
    // `asc` takes an expression, not another sort key.
    let e = err("q = users & order [asc (desc .id)]\n", "q");
    assert!(e.contains("sortkey"), "{e}");
    // A template needs its signature to determine its argument shape.
    let e = err("q = users & select { x = sql \"1\" }\n", "q");
    assert!(e.contains("signature"), "{e}");
}

#[test]
fn sql_templates_need_signatures() {
    // A template's arity and phase come from its signature.
    let e = err("f = sql \"1\"\n", "f");
    assert!(e.contains("needs a type signature"), "{e}");
}

#[test]
fn deep_forward_reference_chains_are_reported_not_a_crash() {
    // `def_scheme` recurses once per forward-referenced definition, so a long
    // chain used to overflow the stack before any diagnostic was reported.
    let chain = |n: usize| {
        let mut src = String::new();
        for i in 0..n - 1 {
            src.push_str(&format!("h{i} = x => h{} x\n", i + 1));
        }
        src.push_str(&format!("h{} = x => x\nq = h0 1\n", n - 1));
        src
    };
    // Well under the limit: every definition checks.
    let ok = types(&chain(20));
    assert!(ok.iter().all(|(_, r)| r.is_ok()), "{ok:?}");
    // Past it: reported once, and the rest of the chain still checks.
    let deep = types(&chain(100));
    let failed: Vec<&String> = deep.iter().filter_map(|(_, r)| r.as_ref().err()).collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("forward-referenced"), "{failed:?}");
}

const NULLABLE: &str = "people : query { id = int, email = maybe string, score = maybe int } = table \"p\" \"people\"\n";

/// `requirePresent .k` refines one column and leaves the rest alone — the
/// counterpart of `where (isNotNull .k)`, which keeps the row but cannot change
/// it. The refinement is what makes `upper .email` legal afterwards.
#[test]
fn require_present_refines_one_column_and_keeps_the_rest() {
    let q = |body: &str| format!("{NULLABLE}q = people & {body}\n");
    assert_eq!(
        ty(&q("requirePresent .email"), "q"),
        "query { id = int, email = string, score = maybe int }"
    );
    // The point of the refinement: a nullable-reading operation now accepts the
    // column, and a column that was not named keeps its nullability.
    assert_eq!(
        ty(
            &q("requirePresent .email & select { e = upper .email, s = .score }"),
            "q"
        ),
        "query { e = string, s = maybe int }"
    );
    // A stage after it reads the whole row: the refinement is not a term that
    // only the printing pass understands.
    assert_eq!(
        ty(
            &q("requirePresent .email & where (.id > 0) & select { .id }"),
            "q"
        ),
        "query { id = int }"
    );
    // Named once and reused, which is what a helper's own parameter row is.
    assert_eq!(
        ty(
            &format!(
                "{NULLABLE}keep = requirePresent .email\nq = people & keep & select {{ .email }}\n"
            ),
            "q"
        ),
        "query { email = string }"
    );
    // Applying it twice is *refused*, not ignored: the second has nothing left
    // to refine, and saying so is the same answer `requirePresent .id` gets.
    let e = err(&q("requirePresent .email & requirePresent .email"), "q");
    assert!(e.contains("not nullable"), "{e}");
}

#[test]
fn require_present_rejects_a_column_it_cannot_refine() {
    let q = |body: &str| format!("{NULLABLE}q = people & {body}\n");
    // Not nullable: there is nothing to refine, and the message says so instead
    // of leaving the term stuck.
    let e = err(&q("requirePresent .id"), "q");
    assert!(e.contains("not nullable") && e.contains("int"), "{e}");
    // Not there at all.
    let e = err(&q("requirePresent .nope"), "q");
    assert!(e.contains("no column `nope`"), "{e}");
    // Not a column reference: the label has no source, so it is refused at the
    // argument rather than deferred.
    let e = err(&q("requirePresent (upper \"email\")"), "q");
    assert!(e.contains("direct nullable column"), "{e}");
    let e = err(&q("requirePresent nothing"), "q");
    assert!(e.contains("direct nullable column"), "{e}");
}

#[test]
fn only_physical_table_fields_must_be_concrete_sql_types() {
    for bad in ["?a", "maybe (list ?a)", "(int -> int)", "query { n = int }"] {
        let src = format!("t : query {{ x = {bad} }} = table \"s\" \"t\"\n");
        let msg = compiles(&src, "t").unwrap_err();
        assert!(
            msg.contains("column `x`") && msg.contains("concrete SQL value type"),
            "{bad}: {msg}"
        );
    }
    compiles("t : query { x = list (maybe int) } = table \"s\" \"t\"\nh = q => q & select {.x}\nmain = h t\n", "main").unwrap();
}

#[test]
fn nullable_coalesce_takes_its_result_nullability_from_the_fallback() {
    let t = "t : query { a = maybe int, b = maybe int } = table \"s\" \"t\"\n";
    let src = format!(
        "{t}orZero = coalesce 0\n\
         q = t & select {{ a = coalesce .a .b, b = .b ?? .a, c = .b ?? .a ?? 0, d = orZero .a, e = .b & orZero }}\n"
    );
    assert_eq!(
        ty(&src, "q"),
        "query { a = maybe int, b = maybe int, c = int, d = int, e = int }"
    );
    assert!(ty_err(
        &format!("{t}q = t & select {{ x = coalesce .a .b + 1 }}\n"),
        "q"
    )
    .is_some());
}

#[test]
fn nullable_columns_are_explicit() {
    let q = |body: &str| format!("{NULLABLE}q = people & {body}\n");
    assert_eq!(
        ty(&q("select { e = .email }"), "q"),
        "query { e = maybe string }"
    );
    assert_eq!(
        ty(&q("where (isNotNull .email) & select { e = coalesce \"-\" .email, s = coalesce 0 .score + 1 }"), "q"),
        "query { e = string, s = int }"
    );
    // A nullable column compares to a `maybe`: mixing it with a plain value is
    // a type error, and the message names the two ways to make the literal
    // nullable (`just`) or the column non-null (`??`).
    let e = err(&q("where (.email == \"x\")"), "q");
    assert!(e.contains("??") && e.contains("isNull"), "{e}");
    // `just` makes the comparison nullable, and `where` takes a non-null `bool`,
    // so the filter that reads NULL as false says so: `whereTrue`.
    assert_eq!(
        ty(&q("whereTrue (.email == just \"x\") & select { .id }"), "q"),
        "query { id = int }"
    );
    // The same choice made inline, which is what `whereTrue` stands for.
    assert_eq!(
        ty(
            &q("where (isTrue (.email == just \"x\")) & select { .id }"),
            "q"
        ),
        "query { id = int }"
    );
    // And `where` itself refuses it. The refusal names both nullable filters,
    // because the obvious fix — `??` — answers a different question: it decides
    // which rows survive.
    let e = err(&q("where (.email == just \"x\")"), "q");
    assert!(
        e.contains("whereTrue") && e.contains("isTrue"),
        "the refusal should name the nullable filters: {e}"
    );
    assert!(err(&q("select { s = .score + 1 }"), "q").contains("no overload of `+`"));
    // `just` makes a value nullable explicitly; there is no implicit lift.
    assert_eq!(
        ty(&q("select { m = just .id }"), "q"),
        "query { m = maybe int }"
    );
    // A nullable fallback cannot prove the result present. Literal fallbacks still widen.
    assert_eq!(
        ty(&q("select { m = coalesce (just .id) .score }"), "q"),
        "query { m = maybe int }"
    );
    let widened = ty(
        "orders2 : query { a = maybe float } = table \"p\" \"o\"\n\
         q = orders2 & select { v = coalesce 0 .a }\n",
        "q",
    );
    assert_eq!(widened, "query { v = float }");
    // The subject (last argument) must be nullable.
    let e = err(&q("select { m = coalesce 0 .id }"), "q");
    assert!(e.contains("one side is nullable"), "{e}");
    // `where` takes a non-null `bool`; the nullable filter is `whereTrue`, and
    // `where (isTrue .ok)` is the same choice made inline.
    let src = format!("{NULLABLE}flags : query {{ ok = maybe bool }} = table \"p\" \"f\"\nq = flags & whereTrue .ok\nr = flags & where (isTrue .ok)\n");
    ty(&src, "q");
    ty(&src, "r");
    // A bare `maybe bool` predicate is refused, and the message names both
    // nullable filters rather than leaving the reader to find them.
    let e = err(
        &format!("{NULLABLE}flags : query {{ ok = maybe bool }} = table \"p\" \"f\"\nq = flags & where .ok\n"),
        "q",
    );
    assert!(e.contains("whereTrue") && e.contains("isTrue"), "{e}");

    let helpers = format!(
        "{NULLABLE}flags : query {{ ok = maybe bool }} = table \"p\" \"f\"\n\
         q = flags & whereTrue .ok\n\
         r = people & select {{ same = eqMaybe .email .email, cleared = nullIf (coalesce 0 .score) 0, b = toBool .id }}\n"
    );
    ty(&helpers, "q");
    assert_eq!(
        ty(&helpers, "r"),
        "query { same = bool, cleared = maybe int, b = bool }"
    );
}

#[test]
fn outer_joins_make_the_missing_side_maybe() {
    let j = |kind: &str| {
        ty(
            &format!(
                "q = (orders & select {{ user_id = .user_id, amount = .amount }}) & {kind} \
                 (users & select {{ u_id = .id, name = .name }}) (.<user_id == .>u_id) \
                 & select {{ o = .amount, n = .name }}\n"
            ),
            "q",
        )
    };
    assert_eq!(j("innerJoin"), "query { o = float, n = string }");
    assert_eq!(j("leftJoin"), "query { o = float, n = maybe string }");
    assert_eq!(j("rightJoin"), "query { o = maybe float, n = string }");
    assert_eq!(j("fullJoin"), "query { o = maybe float, n = maybe string }");
    // An already nullable column is not wrapped twice.
    let src = format!(
        "{NULLABLE}q = (users & select {{ id = .id, name = .name }}) \
         & leftJoin (people & select {{ p_id = .id, email = .email, score = .score }}) \
         (.<id == .>p_id) & select {{ e = .email }}\n"
    );
    assert_eq!(ty(&src, "q"), "query { e = maybe string }");
    // The predicate sees the plain column types: `.>active` is a `bool`, not a
    // `maybe bool`, however the join's output row is nulled.
    ty(
        "q = (orders & select { user_id = .user_id }) & leftJoin \
         (users & select { p_id = .id, active = .active, name = .name }) \
         (.<user_id == .>p_id && .>active)\n",
        "q",
    );
}

#[test]
fn aggregate_nullability_is_explicit() {
    let src = format!("{NULLABLE}q = people & agg {{ n = count, c = countOf .id, s = sum (coalesce 0 .score), t = coalesce \"\" (max (coalesce \"\" .email)) }}\n");
    assert_eq!(
        ty(&src, "q"),
        "query { n = int, c = int, s = maybe int, t = string }"
    );
    let e = err(
        "q = orders & agg { r = sum .amount } & where (.r > 100.0)\n",
        "q",
    );
    assert!(e.contains("maybe float") && e.contains("??"), "{e}");
    ty(
        "q = orders & agg { r = coalesce 0.0 (sum .amount) } & where (.r > 100.0)\n",
        "q",
    );
    assert!(err(
        "q = orders & agg { u = group .user_id } & select { x = sum .u }\n",
        "q"
    )
    .contains("belong in `agg`"));
    // A nullable input takes the same name: `sum`'s signatures differ in
    // nullability, so `sum` over a `maybe int` column is `maybe int`.
    let t = ty(
        &format!("{NULLABLE}q = people & agg {{ s = sum .score }}\n"),
        "q",
    );
    assert!(t.contains("s = maybe int"), "{t}");
    let e = err(
        &format!(
            "{NULLABLE}spec = {{ partition = [.id], order = [desc .id] }}\nq = people & select {{ l = lag spec .email }}\n"
        ),
        "q",
    );
    assert!(e.contains("non-null") && e.contains("??"), "{e}");
    // `countOf` is the exception, and deliberately: `COUNT(x)` skips NULLs by
    // definition, so counting the non-null values of a nullable column is what
    // it is *for* — no `??` needed, and the count is never nullable.
    let t = ty(
        &format!("{NULLABLE}q = people & agg {{ c = countOf .email }}\n"),
        "q",
    );
    assert!(t.contains("c = int"), "{t}");
    // Explicit nullable aggregates are the escape hatch: the signature says
    // `maybe`, so the template is the place that decides what NULL means.
    let t = ty(
        "sumMaybeCustom : expr ?g ?r (maybe ?a) -> expr agg ?r (maybe ?a) = sql \"SUM($1)\"\n",
        "sumMaybeCustom",
    );
    assert!(t.contains("agg"), "{t}");
    // `sum` takes the nullable column under the same name: the `*Maybe`
    // spellings were pure aliases once the nullable overloads landed, so they
    // are gone.
    let t = ty(
        &format!("{NULLABLE}q = people & agg {{ s = sum .score }}\n"),
        "q",
    );
    assert!(t.contains("s = maybe int"), "{t}");
}

/// A keystroke inside one definition re-checks that definition and the checks
/// that read it — not the file.
///
/// This is the property the per-definition split exists for: before it,
/// `module_check` was one query, so any edit re-ran inference over every
/// definition in the file (~140 ms at 1000 definitions) whatever was touched.
///
/// What a check reads is what decides the count. A body that changes only its
/// own literal depends on nothing but its own input, so editing it re-checks
/// exactly one definition however many definitions follow — which is what this
/// test guards, because a single big-module check makes this number the number
/// of definitions in the file.
///
/// The second test below records where the granularity stops: an edit that
/// changes a type still ripples further. That ripple is a known limitation,
/// asserted as a bound rather than as a wished-for number.
#[test]
fn editing_one_definition_rechecks_only_it_and_its_readers() {
    let src = "a = 1\nb = a + 1\nc = 2\nd = c + 1\ne = 3\nf = e + 1\nq = f + 1\n";
    let mut ws = Workspace::from_source(src);
    assert!(check(&ws).errors().is_empty(), "{:?}", ws.diags);

    let check_root = |ws: &mut Workspace, target: String| {
        assert!(ws.set_source(ws.root, target));
        let _ = check(ws);
        super::check_runs()
    };
    let edit = |from: &str, to: &str| src.replace(from, to);

    // A body that only changes its own literal: one definition, not seven.
    let _ = check_root(&mut ws, edit("c = 2", "c = 20"));
    let c_1 = check_root(&mut ws, edit("c = 2", "c = 21"));
    let c_2 = check_root(&mut ws, edit("c = 2", "c = 22"));
    assert_eq!(c_2 - c_1, 1, "editing `c` re-checks `c` alone");

    // The same at the end of the file.
    let _ = check_root(&mut ws, edit("q = f + 1", "q = f + 11"));
    let q_1 = check_root(&mut ws, edit("q = f + 1", "q = f + 12"));
    let q_2 = check_root(&mut ws, edit("q = f + 1", "q = f + 13"));
    assert_eq!(q_2 - q_1, 1, "editing `q` re-checks `q` alone");

    // Re-checking without an edit re-runs nothing at all.
    let _ = check(&ws);
    assert_eq!(
        super::check_runs(),
        q_2,
        "nothing changed, nothing rechecked"
    );
}

/// The remaining ripple, recorded so that it is measured rather than assumed.
///
/// Editing `a` changes the type `b` is computed at, so `b` must be checked
/// again; that much is inference, not cache. The count is higher than `b`
/// alone because the other definitions read `a` in their own scope — through
/// the module's name map — even though none of their bodies mentions it. What a
/// check reads therefore extends past what a body spells; narrowing that is the
/// next step, not a property of this one.
///
/// Asserted as a bound so the test fails if the split stops helping, while
/// documenting that this number is not yet 2.
#[test]
fn an_edit_that_changes_a_type_rechecks_a_bounded_set() {
    let src = "a = 1\nb = a + 1\nc = 2\nd = c + 1\ne = 3\nf = e + 1\nq = f + 1\n";
    let mut ws = Workspace::from_source(src);
    assert!(check(&ws).errors().is_empty(), "{:?}", ws.diags);
    let edit = |from: &str, to: &str| src.replace(from, to);
    let check_root = |ws: &mut Workspace, target: String| {
        assert!(ws.set_source(ws.root, target));
        let _ = check(ws);
        super::check_runs()
    };
    let _ = check_root(&mut ws, edit("a = 1", "a = 10"));
    let base = check_root(&mut ws, edit("a = 1", "a = 11"));
    let after = check_root(&mut ws, edit("a = 1", "a = 12"));
    let n = after - base;
    assert!(n >= 1, "editing `a` must re-check at least `a`");
    assert!(n <= 7, "editing `a` re-checked {n} definitions of 7");
}

#[test]
fn editing_the_root_rechecks_only_the_root() {
    let mut ws = Workspace::from_source(&format!("{TABLES}q = users & where (.age > 1)\n"));
    assert!(check(&ws).errors().is_empty());
    let runs = super::check_runs();
    let _ = check(&ws);
    assert_eq!(
        super::check_runs(),
        runs,
        "nothing changed, so nothing is rechecked"
    );
    // Edit through the workspace, as an editor does, so the db and the
    // workspace's cached text stay in step.
    assert!(ws.set_source(
        ws.root,
        format!("{TABLES}q = users & where (.age > \"x\")\n")
    ));
    let after = check(&ws);
    assert_eq!(
        super::check_runs(),
        runs + 1,
        "only the edited root is rechecked, not the prelude"
    );
    assert!(
        after
            .errors()
            .iter()
            .any(|e| e.module == ws.root && e.diag.message.contains("type mismatch")),
        "{:?}",
        after.errors()
    );
}

#[test]
fn compilation_reuses_the_workspace_cache_and_invalidates_dependents() {
    let root_path = PathBuf::from("/tmp/cagara-cache/root.cagara");
    let lib_path = PathBuf::from("/tmp/cagara-cache/lib.cagara");
    let root_src = "import \"lib.cagara\" as lib\nq = lib.value\n";
    let lib_src = "value = 42\n";
    let mut buffers = HashMap::new();
    buffers.insert(root_path.clone(), root_src.to_string());
    buffers.insert(lib_path.clone(), lib_src.to_string());
    let mut ws = Workspace::open_with_buffers(&root_path, root_src.to_string(), &buffers);

    let first = crate::compile::compile(&ws);
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
    let after_first = super::check_runs();

    let second = crate::compile::compile(&ws);
    assert!(second.diagnostics.is_empty(), "{:?}", second.diagnostics);
    assert_eq!(
        super::check_runs(),
        after_first,
        "repeated compilation should reuse cached module checks"
    );

    let root = ws.root;
    assert!(ws.set_source(
        root,
        "import \"lib.cagara\" as lib\nq = lib.value + 1\n".into()
    ));
    let after_root_edit = crate::compile::compile(&ws);
    assert!(
        after_root_edit.diagnostics.is_empty(),
        "{:?}",
        after_root_edit.diagnostics
    );
    assert_eq!(
        super::check_runs(),
        after_first + 1,
        "editing the root should only recheck the root"
    );

    let lib = ws
        .module_for_path(Path::new("/tmp/cagara-cache/lib.cagara"))
        .expect("imported module should be loaded");
    assert!(ws.set_source(lib, "value = true\n".into()));
    let after_lib_edit = crate::compile::compile(&ws);
    assert!(!after_lib_edit.diagnostics.is_empty());
    assert_eq!(
        super::check_runs(),
        after_first + 3,
        "editing an imported module should recheck it and its root dependent"
    );
}

#[test]
fn checks_share_immutable_module_results_across_requests() {
    let mut ws = Workspace::from_source("value = 1\n");
    let first = check(&ws);
    let repeated = check(&ws);
    for (a, b) in first.modules.iter().zip(&repeated.modules) {
        assert!(std::sync::Arc::ptr_eq(a, b));
    }
    assert!(ws.set_source(ws.root, "value = true\n".into()));
    let edited = check(&ws);
    assert!(std::sync::Arc::ptr_eq(
        &first.modules[0],
        &edited.modules[0]
    ));
    assert!(!std::sync::Arc::ptr_eq(
        &first.modules[ws.root],
        &edited.modules[ws.root]
    ));
    assert_eq!(first.type_of(ws.root, 0), Some("int"));
    assert_eq!(edited.type_of(ws.root, 0), Some("bool"));
}

#[test]
fn edits_update_names_checks_and_diagnostics() {
    let mut ws = Workspace::from_source(&format!("{TABLES}q = users & where (.age > 1)\n"));
    let root = ws.root;
    // A new definition is visible to later ones (scope is a query, not a
    // snapshot from load time), and to compilation.
    assert!(ws.set_source(
        root,
        format!("{TABLES}adult = .age >= 18\nq = users & where adult\n")
    ));
    assert!(check(&ws).errors().is_empty(), "{:?}", check(&ws).errors());
    let q = crate::root_queries(&ws)
        .into_iter()
        .find(|(n, _)| n == "q")
        .unwrap()
        .1;
    assert!(q.is_ok(), "{q:?}");
    // Syntax errors appear and disappear with the text.
    assert!(ws.set_source(root, format!("{TABLES}q = (\n")));
    assert!(
        ws.diags
            .iter()
            .any(|d| d.message.starts_with("syntax error")),
        "{:?}",
        ws.diags
    );
    assert!(ws.set_source(root, format!("{TABLES}q = users\n")));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    // Changing imports needs a reload.
    assert!(!ws.set_source(root, format!("import \"other.cagara\"\n{TABLES}")));
}

#[test]
fn unused_definitions_still_report_impossible_overloads() {
    // Nothing uses `bad`, so it is never normalized; its `+` cannot be resolved
    // for any type, and that must be reported anyway.
    let e = err("bad = .age + \"x\"\n", "bad");
    assert!(e.contains("no overload of `+`"), "{e}");
    assert!(e.contains("int") && e.contains("float"), "{e}");
    // A helper that *can* be instantiated keeps its open overloads, and stays
    // usable at more than one type.
    let poly = "twice = x => x + x\n";
    let twice = ty(poly, "twice");
    assert!(
        twice.starts_with("expr ?a ?b ?c -> expr ?a ?b ?c"),
        "{twice}"
    );
    assert!(
        twice.contains("unresolved overload `_+_`")
            && twice.contains("possible scalar results:")
            && twice.contains("int")
            && twice.contains("float"),
        "{twice}"
    );
    ty(
        &format!("{poly}q = users & select {{ a = twice .age }}\n"),
        "q",
    );
    let both = format!(
        "{poly}q = users & innerJoin (orders & select {{ user_id = .user_id, amount = .amount }}) \
         (.<id == .>user_id) & select {{ a = twice .age, b = twice .amount }}\n"
    );
    assert!(
        ty(&both, "q").contains("a = int") && ty(&both, "q").contains("b = float"),
        "{}",
        ty(&both, "q")
    );
}

#[test]
fn constants_keep_their_polymorphic_type_when_unused() {
    // `.age >= 18` may be int or float; checking it must not narrow the
    // literal, so the definition stays usable at both widths.
    let src = "adult = .age >= 18\n";
    assert_eq!(ty(src, "adult"), "expr ?a { age = ?b | ?c } bool");
    // Used on an int column.
    ty(
        &format!("{src}q = users & where (adult) & select {{ a = .age }}\n"),
        "q",
    );
    // Used on a float column of the same name.
    let widths = "metrics : query { age = float } = table \"p\" \"metrics\"\n";
    ty(
        &format!("{src}{widths}q = metrics & where (adult) & select {{ a = .age }}\n"),
        "q",
    );
    // A column that does not exist is still an error.
    assert!(err(&format!("{src}q = orders & where (adult)\n"), "q").contains("no column `age`"));
}

#[test]
fn overload_candidates_resolve_their_own_overloads() {
    // `1 + 2` is open inside the int candidate. Uses pick a candidate by its
    // signature alone, so the candidate resolves it (defaulting the
    // literals) instead of leaving a hole no use can fill. This used to hit
    // an `unreachable!` in the checker.
    let src = "k = x => y => x\n\
               f : expr ?g ?r int -> expr ?g ?r int = x => k x (1 + 2)\n\
               f : expr ?g ?r float -> expr ?g ?r float = x => x\n\
               q = users & select { v = f .age, w = f 1.5 }\n";
    assert_eq!(ty(src, "q"), "query { v = int, w = float }");
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    let tc = check(&ws);
    for (name, r) in crate::root_queries_checked(&ws, &tc) {
        assert!(r.is_ok(), "`{name}`: {:?}", r.err());
    }
}

#[test]
fn users_of_a_failed_definition_fail_too() {
    // `r` has a type error; `q` must not be compiled against a made-up type.
    let src = "r = users & select { s = .name, bad = .id + \"x\" }\n\
               q = r & select { z = .s + 1 }\n\
               q2 = q & select { y = .z }\n";
    assert!(err(src, "r").contains("found string"), "{}", err(src, "r"));
    assert!(
        err(src, "q").contains("`r` has a type error"),
        "{}",
        err(src, "q")
    );
    assert!(
        err(src, "q2").contains("`q` has a type error"),
        "{}",
        err(src, "q2")
    );
    // So nothing is normalized either.
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    let tc = check(&ws);
    let out = crate::root_queries_checked(&ws, &tc);
    for name in ["r", "q", "q2"] {
        let (_, r) = out.iter().find(|(n, _)| n == name).expect("reported");
        assert!(r.is_err(), "`{name}` compiled");
    }
}

/// Every root definition the checker accepts must also normalize and pass the
/// IR validator: the two share their rules (`crate::rules`), and a program
/// that only the validator rejects is a checker bug. Returns each checked
/// definition's type or error, like `types`.
fn consistent(ws: &Workspace) -> Vec<(String, Result<String, String>)> {
    let tc = check(ws);
    let m = ws.root;
    let verdicts = crate::root_verdicts(ws, &tc);
    let mut out = Vec::new();
    for (i, d) in ws.modules[m].module.defs.iter().enumerate() {
        let r = match tc.error_for(m, i) {
            Some(e) => Err(e.message.clone()),
            None => {
                match verdicts
                    .iter()
                    .find(|(n, _, _)| *n == d.name)
                    .map(|(_, r, f)| (r, *f))
                {
                    // A definition the checker accepted but a later phase could
                    // not build is a *compiler capability gap*, and this helper
                    // deliberately does not treat it as a rule violation: its
                    // contract is "the checker accepts a program => the program
                    // compiles, and any rejection came from a rule the checker
                    // shares rather than from the IR validator alone". Counting
                    // the gap as a failure here would take the whole suite down
                    // for any un-migrated construct, hiding gaps instead of
                    // surfacing them.
                    //
                    // This reads the structured [`crate::Fault`] rather than
                    // matching the rendered message. The old substring test on
                    // "internal error in" classified by user-facing wording:
                    // rewording the diagnostic would have silently turned every
                    // gap into a panic here, and a *program* error that happened
                    // to quote that phrase would have been swallowed. The
                    // dedicated gates are
                    // `compile::tests::shipped_examples_have_no_compiler_gaps`,
                    // `…::accepted_programs_have_no_checker_errors`, and the
                    // fuzzer's totality check.
                    Some((Err(e), crate::Fault::Compiler)) => {
                        Err(format!("compiler gap: {}", e.message))
                    }
                    Some((Err(e), _)) => {
                        panic!("`{}` type-checks but fails later: {}", d.name, e.message)
                    }
                    _ => Ok(tc.type_of(m, i).unwrap_or("?").to_string()),
                }
            }
        };
        out.push((d.name.clone(), r));
    }
    out
}

fn consistent_src(src: &str) -> Vec<(String, Result<String, String>)> {
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    consistent(&ws)
}

fn result<'a>(
    rs: &'a [(String, Result<String, String>)],
    name: &str,
) -> &'a Result<String, String> {
    &rs.iter()
        .find(|(n, _)| n == name)
        .expect("no such definition")
        .1
}

#[test]
fn examples_are_consistent() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for f in [
        "report.cagara",
        "public.cagara",
        "errors.cagara",
        "schema.cagara",
    ] {
        let ws = Workspace::open(&dir.join(f));
        assert!(ws.diags.is_empty(), "{f}: {:?}", ws.diags);
        let results = consistent(&ws);
        if f != "errors.cagara" {
            for (name, result) in results {
                assert!(result.is_ok(), "{f} / `{name}`: {result:?}");
            }
        }
    }
}

#[test]
fn a_select_helper_types_at_each_use() {
    // One helper whose stage is applied to two different rows: each use is
    // checked against its own input, so both are valid.
    let rs = consistent_src(
        "h = p => users & select { id = .id } & p\n\
         a = h (select { z = .id })\n\
         b = users & select {.id}\n",
    );
    assert_eq!(result(&rs, "a").as_deref(), Ok("query { z = int }"));
    assert_eq!(result(&rs, "b").as_deref(), Ok("query { id = int }"));
}

#[test]
fn select_fields_stay_out_of_the_aggregate_phase() {
    // `e` is open inside `h`; `select` now fixes it to row-or-window, so
    // passing an aggregate fails at the use instead of in the validator.
    let h = "h = e => users & select { x = e + 1, id = .id }\n";
    let rs = consistent_src(&format!(
        "{h}q = h count\nok = h .age\nwin = h (rowNumber {{ order = [asc .id] }})\n"
    ));
    assert!(
        result(&rs, "q")
            .as_ref()
            .is_err_and(|e| e.contains("`select`")),
        "{rs:?}"
    );
    assert!(result(&rs, "ok").is_ok(), "{rs:?}");
    assert!(result(&rs, "win").is_ok(), "{rs:?}");
}

#[test]
fn windows_compose_in_an_expression() {
    // A window is an expression like any other: it may be the whole field, an
    // operand, or part of a larger expression. Only a filter, a key, and a
    // join predicate reject it (a window is computed per row).
    let rs = consistent_src(
        "spec = { order = [asc .id] }\n\
         whole = users & select { id = .id, rn = rowNumber spec }\n\
         operand = users & select { id = .id, x = rowNumber spec + 1 }\n\
         two = users & select { id = .id, x = rowNumber spec + rowNumber spec }\n\
         filtered = users & where (rowNumber spec <= 3)\n\
         scoped = users & select { id = .id, rn = over spec count }\n",
    );
    assert_eq!(
        result(&rs, "whole").as_deref(),
        Ok("query { id = int, rn = int }")
    );
    assert_eq!(
        result(&rs, "operand").as_deref(),
        Ok("query { id = int, x = int }")
    );
    assert_eq!(
        result(&rs, "two").as_deref(),
        Ok("query { id = int, x = int }")
    );
    assert!(
        result(&rs, "filtered")
            .as_ref()
            .is_err_and(|e| e.contains("window")),
        "{rs:?}"
    );
    assert_eq!(
        result(&rs, "scoped").as_deref(),
        Ok("query { id = int, rn = int }")
    );
}

#[test]
fn a_scalar_template_over_an_aggregate_is_an_aggregate() {
    // A definition whose *declared* phase is an aggregate is an aggregate, and
    // using it in a `select` is refused.
    let rs = consistent_src(
        "inc : expr agg ?r int -> expr agg ?r int = sql \"$1 + 1\"\n\
         bad = users & select { v = inc count, id = .id }\n\
         both : expr agg ?r int -> expr win ?r int -> expr agg ?r int = sql \"$1 + $2\"\n\
         useBoth = users & select { v = both (sum .age ?? 0) (rowNumber { partition = [] }) }\n",
    );
    assert!(
        result(&rs, "bad")
            .as_ref()
            .is_err_and(|e| e.contains("aggregate")),
        "{rs:?}"
    );
    // A definition that consumes a window function cannot be a `select` field:
    // its result is only readable in a later stage.
    assert!(
        result(&rs, "useBoth")
            .as_ref()
            .is_err_and(|e| e.contains("aggregate")),
        "{rs:?}"
    );
    // KNOWN LIMIT: a `?g` phase variable in a signature is fixed where the
    // definition is checked, so an aggregate-phase *result* cannot be passed to
    // it. The error is the nesting message even though nothing is nested:
    //
    //     inc : expr ?g ?r int -> expr agg ?r int = sql "$1 + 1"
    //     q = users & agg { v = inc (sum .age ?? 0) }     -- "aggregates cannot nest"
    //
    // `coalesce 0 (sum .x)` works directly in an `agg` field; it fails only once
    // handed to a helper. Recorded here as a failing expectation so the day it
    // is fixed this test says so rather than passing silently.
    let limit = "inc : expr ?g ?r int -> expr agg ?r int = sql \"$1 + 1\"\n\
                 q = users & agg { v = inc (coalesce 0 (sum .age)) }\n";
    let ws = Workspace::from_source(&format!("{TABLES}{limit}"));
    // The rejection happens in compilation, not in the checker: the aggregate
    // reaches normalization, where the nesting rule fires.
    let nested = crate::compile::compile(&ws).queries.iter().any(|q| {
        q.result
            .as_ref()
            .is_err_and(|d| d.message.contains("aggregates cannot nest"))
    });
    assert!(
        nested,
        "the `?g`-parameter limitation was fixed; delete this expectation"
    );
}

#[test]
fn select_needs_at_least_one_field() {
    let rs = consistent_src(
        "a = users & select { }\n\
         b = users & select {.active}\n",
    );
    assert!(
        result(&rs, "a")
            .as_ref()
            .is_err_and(|e| e.contains("at least one field")),
        "{rs:?}"
    );
    assert_eq!(result(&rs, "b").as_deref(), Ok("query { active = bool }"));
}

#[test]
fn outer_joins_wrap_once_even_through_helpers() {
    // The right input's column types are unknown inside `f`; wrapping them
    // there made `u.v : maybe int` a `maybe (maybe int)`.
    let rs = consistent_src(
        "u : query { uid = int, v = maybe int, n = int } = table \"p\" \"u\"\n\
         f = q => users & leftJoin (q & select { uid = .uid, v = .v, n = .n }) (.<id == .>uid)\n\
         q = f u & select { w = .v ?? 0, n = .n ?? 0 }\n",
    );
    assert_eq!(
        result(&rs, "q").as_deref(),
        Ok("query { w = int, n = int }")
    );
}

/// A long left-associative chain is one level of parser recursion but a
/// left-nested AST of that depth, and the checker walks it recursively. With
/// the parser's budget at 256 the checker ran out of stack on a 200-operator
/// chain: the `cagara` binary aborted (`SIGABRT`) rather than reporting
/// anything, so a user could crash the compiler with a long expression. The
/// parser budget is now low enough that the checker never sees a chain it
/// cannot descend.
///
/// This runs at every length around the limit, since the failure appeared in a
/// window (200..250) rather than at one value.
/// The chain lengths, split across tests so they run at once.
///
/// Every length costs a whole `Workspace::from_source`, which parses and checks
/// the 86 KB prelude before the chain is even reached — so the sixteen lengths were
/// sixteen prelude checks on one thread, and that was the slowest test in the
/// workspace at 37 seconds. libtest and nextest parallelise *across* tests, so the
/// lengths are grouped here rather than looped.
///
/// The groups are ordered by cost, not by size: a chain under `MAX_DEPTH` (128) is
/// actually checked and is expensive; one over it is rejected by the parser budget
/// and costs almost nothing. So the first three groups carry the real work and the
/// last one is the "well past the budget" cases.
fn chains_never_crash(lengths: &[usize]) {
    let chain = |n: usize| {
        let e = vec![".a"; n + 1].join(" + ");
        format!("t : query {{ a = int }} = table \"s\" \"t\"\nq = t & select {{ x = {e} }}\n")
    };
    for &n in lengths {
        let ws = Workspace::from_source(&chain(n));
        // Either the parser rejected it (a diagnostic) or the checker ran.
        // The point is that neither panics or recurses until the stack ends.
        let tc = check(&ws);
        let _ = tc.errors().len();
    }
}

#[test]
fn a_chain_below_the_parser_budget_checks() {
    chains_never_crash(&[1, 2, 10, 40]);
}

#[test]
fn a_chain_near_the_parser_budget_is_bounded() {
    chains_never_crash(&[80, 100]);
}

#[test]
fn a_chain_at_the_parser_budget_is_bounded() {
    chains_never_crash(&[120, 140, 150]);
}

#[test]
fn a_chain_just_past_the_parser_budget_is_reported() {
    chains_never_crash(&[160, 180]);
}

/// The window the crash actually appeared in. Split from its neighbours because
/// `Workspace::from_source` re-parses the prelude each time, so a handful of
/// lengths is a handful of prelude checks and they parallelise better apart.
#[test]
fn a_chain_in_the_two_hundreds_is_reported() {
    chains_never_crash(&[190, 200]);
}

#[test]
fn a_chain_far_past_the_parser_budget_is_reported() {
    chains_never_crash(&[250, 300]);
}

/// The extreme case on its own: a thousand operands is the size that used to
/// overflow the stack, and it costs more than the other six lengths together.
#[test]
fn a_thousand_term_chain_is_reported() {
    chains_never_crash(&[1000]);
}

/// The deepest chain the parser accepts must also check, so the parser's
/// budget stays below what the rest of the pipeline can walk. `MAX_DEPTH` in
/// `cagara-syntax` is 128; a chain of that many operators is rejected, and one
/// comfortably under it is accepted and checked.
#[test]
fn the_parser_budget_leaves_the_checker_room() {
    let chain = |n: usize| {
        let e = vec![".a"; n + 1].join(" + ");
        format!("t : query {{ a = int }} = table \"s\" \"t\"\nq = t & select {{ x = {e} }}\n")
    };
    // Well inside the budget: accepted and well-typed.
    let ws = Workspace::from_source(&chain(100));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    assert!(check(&ws).errors().is_empty(), "{:?}", check(&ws).errors());
    // Past it: a diagnostic, not a crash.
    let ws = Workspace::from_source(&chain(300));
    assert!(
        !ws.diags.is_empty(),
        "a chain past the parser budget must be reported"
    );
}

/// A nesting limit is reported as a limit, not as a syntax mistake.
///
/// The message keeps its `syntax error:` prefix — that is the phrase a reader
/// looks for — but the *kind* is [`DiagKind::Limit`], because the text is well
/// formed and the compiler is the thing that stopped. A client grouping failures
/// for a human needs to tell "you wrote a typo" from "this is deeper than the
/// compiler goes"; before the kind existed, both arrived as `syntax`.
#[test]
fn a_nesting_limit_is_reported_as_a_limit() {
    let src = format!(
        "t : query {{ a = int }} = table \"s\" \"t\"\nq = t & select {{ x = {}1{} }}\n",
        "(".repeat(300),
        ")".repeat(300)
    );
    let ws = Workspace::from_source(&src);
    let kinds: Vec<crate::workspace::DiagKind> = ws.diags.iter().map(|d| d.kind).collect();
    assert!(
        kinds.contains(&crate::workspace::DiagKind::Limit),
        "a nesting limit must carry the limit kind, got {kinds:?}: {:?}",
        ws.diags
    );
    assert!(
        !kinds.contains(&crate::workspace::DiagKind::Syntax),
        "a nesting limit is not a syntax mistake: {:?}",
        ws.diags
    );
}

#[test]
fn omit_is_a_row_equation() {
    // `omit "k"` states `input ~ { k : t | output }`, so the unifier's own
    // leftover rule produces the columns — in the input's order — and a missing
    // key is the ordinary `no column` error. No bespoke rule is involved.
    let rs = consistent_src("no_id = omit \"id\"\na = users & no_id\nb = orders & no_id\n");
    // The equation travels in the scheme: one definition, two output rows.
    assert_eq!(
        result(&rs, "a").clone().expect("a checks"),
        "query { name = string, age = int, active = bool }"
    );
    assert_eq!(
        result(&rs, "b").clone().expect("b checks"),
        "query { user_id = int, amount = float, status = string }"
    );
    // Order is the input's: a middle column leaves the others in place.
    assert_eq!(
        ty("q = users & omit \"name\"\n", "q"),
        "query { id = int, age = int, active = bool }"
    );
    // A later stage sees the row the equation produced.
    assert_eq!(
        ty(
            "q = users & omit \"age\" & where (.active) & select {.id}\n",
            "q"
        ),
        "query { id = int }"
    );
}

#[test]
fn omit_errors() {
    assert!(err("q = users & omit \"nope\"\n", "q").contains("no column `nope`"));
    // A computed key cannot name a column when the query is checked.
    assert!(err("q = users & omit .id\n", "q").contains("needs a literal column name"));
    // The omitted column is gone for later stages too.
    assert!(err("q = users & omit \"age\" & where (.age > 1)\n", "q").contains("no column `age`"));
    // Removing the last column is refused, not diagnosed as a stage mismatch.
    //
    // It used to panic: the reducer built `Row([], Empty)` for the emptied row
    // while every other spelling of "no fields" is `Ty::Empty`, and the stage
    // check compared the two spellings for equality. Fixing the spelling alone
    // left `SELECT  FROM …`, which no target accepts — so the answer is a
    // diagnostic, the same way `select {}` is refused.
    let e = err(
        "t : query { a = int } = table \"s\" \"t\"\nq = t & omit \"a\"\n",
        "q",
    );
    assert!(e.contains("no columns"), "{e}");
}

#[test]
fn prefix_rewrites_every_name() {
    // `prefix "u_"` applies the `prefix "u_"` mapper to every column name, and the types
    // follow the source column: `age` is renamed and stays an int.
    assert_eq!(
        row_of("q = users & prefix \"u_\"\n", "q"),
        vec![
            "u_id = int",
            "u_name = string",
            "u_age = int",
            "u_active = bool"
        ]
    );
    assert_eq!(
        row_of("q = users & suffix \"_v2\"\n", "q"),
        vec![
            "id_v2 = int",
            "name_v2 = string",
            "age_v2 = int",
            "active_v2 = bool"
        ]
    );
    assert_eq!(
        row_of("q = users & prefix \"c_\"\n", "q"),
        vec![
            "c_id = int",
            "c_name = string",
            "c_age = int",
            "c_active = bool"
        ]
    );
}

#[test]
fn prefix_composes() {
    // Chaining renames in order: `prefix` first, then `suffix`. This pins the
    // Composition direction is `g ∘ f` — apply the first, then the second.
    // Getting it backwards would produce `_v2u_id`.
    assert_eq!(
        row_of("q = users & prefix \"u_\" & suffix \"_v2\"\n", "q"),
        vec![
            "u_id_v2 = int",
            "u_name_v2 = string",
            "u_age_v2 = int",
            "u_active_v2 = bool"
        ]
    );
    // A later stage sees the renamed row.
    assert_eq!(
        row_of("q = users & prefix \"u_\" & select {.u_id, .u_name}\n", "q"),
        vec!["u_id = int", "u_name = string"]
    );
}

#[test]
fn stage_nodes_chain_their_rows() {
    // Each stage application records the row it read and the row it produced,
    // and the two chain: the second stage's input is the first stage's output.
    // That boundary is what a body with two key stages lost — the second stage
    // used to read the *composed* row as if it were its own input.
    let users: Vec<String> = ["id", "name", "age", "active"].map(str::to_string).to_vec();
    let renamed: Vec<String> = ["u_id", "u_name", "u_age", "u_active"]
        .map(str::to_string)
        .to_vec();
    let suffixed: Vec<String> = ["u_id_v2", "u_name_v2", "u_age_v2", "u_active_v2"]
        .map(str::to_string)
        .to_vec();
    let nodes = row_stage_nodes("q = users & prefix \"u_\" & suffix \"_v2\"\n", "q");
    assert_eq!(nodes.len(), 2, "{nodes:?}");
    assert_eq!(nodes[0].0, RowStage::Prefix);
    assert_eq!(nodes[0].1.as_ref(), Some(&users));
    assert_eq!(nodes[0].2.as_ref(), Some(&renamed));
    // The second stage reads exactly what the first one produced, and its own
    // output is the row the later stages see.
    assert_eq!(nodes[1].1, nodes[0].2);
    assert_eq!(nodes[1].0, RowStage::Suffix);
    assert_eq!(nodes[1].2.as_ref(), Some(&suffixed));
}

#[test]
fn two_deferred_key_stages_record_two_nodes() {
    // The reported program: two key stages whose affix is a parameter. Each
    // application owns a node, and the helper's rows stay open (they are its
    // parameter), which is exactly why the chain is instantiated at the use.
    let nodes = row_stage_nodes("two = p => q => q & prefix p & prefix p\n", "two");
    assert_eq!(nodes.len(), 2, "{nodes:?}");
    assert!(
        nodes.iter().all(|(kind, ..)| *kind == RowStage::Prefix),
        "{nodes:?}"
    );
    assert_eq!(nodes[0].1, None, "a helper's input row is its parameter");
    assert_eq!(
        nodes[1].1, nodes[0].2,
        "the second stage reads the first's output"
    );
}

#[test]
fn an_omit_node_records_the_removed_column() {
    let users: Vec<String> = ["id", "name", "age", "active"].map(str::to_string).to_vec();
    let kept: Vec<String> = ["id", "name", "active"].map(str::to_string).to_vec();
    let nodes = row_stage_nodes("q = users & omit \"age\"\n", "q");
    assert_eq!(nodes.len(), 1, "{nodes:?}");
    assert_eq!(nodes[0].0, RowStage::Omit);
    assert_eq!(nodes[0].1.as_ref(), Some(&users));
    assert_eq!(nodes[0].2.as_ref(), Some(&kept));
}

#[test]
fn two_key_stages_with_a_deferred_affix() {
    // The two programs the redesign exists for: a body that renames twice where
    // the first affix is a helper's parameter. `prefix`'s row rule belongs to
    // `prefix`'s own definition and is instantiated once per use, so the second
    // stage consumes the *first* stage's output instead of being recovered from
    // the composed result type.
    //
    // Reading that composed `keyMap (m, keyMap (m, r))` as one layer over `r`
    // — which is what a use site used to do — asked for `keyMap (m, r) ~ r`,
    // and the occurs check refused it.
    assert_eq!(
        row_of(
            "two = p => q => q & prefix p & prefix p\n\
             main = users & two \"b_\"\n",
            "main"
        ),
        vec![
            "b_b_id = int",
            "b_b_name = string",
            "b_b_age = int",
            "b_b_active = bool"
        ]
    );
    // A deferred stage followed by a literal one keeps *both* renames, in order.
    assert_eq!(
        row_of(
            "two = p => q => q & prefix p & prefix \"z_\"\n\
             main = users & two \"b_\"\n",
            "main"
        ),
        vec![
            "z_b_id = int",
            "z_b_name = string",
            "z_b_age = int",
            "z_b_active = bool"
        ]
    );
    // The helper's own type names both mappers, so the composition is visible
    // before any affix is known.
    let t = ty("two = p => q => q & prefix p & prefix p\n", "two");
    assert_eq!(t.matches("keyMap").count(), 2, "{t}");
}

#[test]
fn three_key_stages_compose_in_order() {
    assert_eq!(
        row_of(
            "three = p => q => q & prefix p & suffix \"_v2\" & prefix \"x_\"\n\
             main = users & three \"b_\"\n",
            "main"
        ),
        vec![
            "x_b_id_v2 = int",
            "x_b_name_v2 = string",
            "x_b_age_v2 = int",
            "x_b_active_v2 = bool"
        ]
    );
}

#[test]
fn one_helper_two_affixes_have_independent_rows() {
    // Each use instantiates the stage's rule with its own variables, so two
    // uses of one helper at two literal affixes cannot share a row.
    let src = "two = p => q => q & prefix p & prefix p\n\
               a = users & two \"b_\"\n\
               b = users & two \"c_\"\n";
    assert_eq!(
        row_of(src, "a"),
        vec![
            "b_b_id = int",
            "b_b_name = string",
            "b_b_age = int",
            "b_b_active = bool"
        ]
    );
    assert_eq!(
        row_of(src, "b"),
        vec![
            "c_c_id = int",
            "c_c_name = string",
            "c_c_age = int",
            "c_c_active = bool"
        ]
    );
}

#[test]
fn mixed_prefix_and_suffix_through_a_helper() {
    let src = "mix = p => q => q & prefix p & suffix \"_v2\"\n\
               a = users & mix \"u_\"\n\
               b = users & mix \"c_\"\n";
    assert_eq!(
        row_of(src, "a"),
        vec![
            "u_id_v2 = int",
            "u_name_v2 = string",
            "u_age_v2 = int",
            "u_active_v2 = bool"
        ]
    );
    assert_eq!(
        row_of(src, "b"),
        vec![
            "c_id_v2 = int",
            "c_name_v2 = string",
            "c_age_v2 = int",
            "c_active_v2 = bool"
        ]
    );
}

#[test]
fn a_projection_after_a_deferred_rename() {
    assert_eq!(
        row_of(
            "two = p => q => q & prefix p & prefix p\n\
             main = users & two \"b_\" & select { .b_b_id, .b_b_name }\n",
            "main"
        ),
        vec!["b_b_id = int", "b_b_name = string"]
    );
    // The un-renamed name is gone: the row the stage produced is the one later
    // stages see.
    let e = err("main = users & prefix \"b_\" & select { .id }\n", "main");
    assert!(e.contains("no column `id`"), "{e}");
}

#[test]
fn a_key_stage_rule_travels_in_the_scheme() {
    // `omit`'s rule is its own definition's, so a helper whose key is a
    // parameter is checked: the label stays a type variable until the use site
    // binds it to a literal, and the row equation is instantiated there.
    let src = "drop = k => q => q & omit k\n\
               a = users & drop \"id\"\n\
               b = users & drop \"name\"\n";
    assert_eq!(
        row_of(src, "a"),
        vec!["name = string", "age = int", "active = bool"]
    );
    assert_eq!(
        row_of(src, "b"),
        vec!["id = int", "age = int", "active = bool"]
    );
    // A missing column is still the stage's own error, reported at the use.
    let e = err(
        "drop = k => q => q & omit k\nmain = users & drop \"nope\"\n",
        "main",
    );
    assert!(e.contains("no column `nope`"), "{e}");
    // And a *computed* key still cannot name a column.
    let e = err(
        "drop = k => q => q & omit k\nmain = users & drop .id\n",
        "main",
    );
    assert!(e.contains("literal"), "{e}");
}

#[test]
fn prefix_over_an_open_row_is_retained() {
    // The mapping is part of the type, so a helper whose affix is a parameter
    // type-checks: the term is retained until the argument settles.
    let t = ty("prefixAll = p => q => q & prefix p\n", "prefixAll");
    assert!(t.contains("keyMap"), "{t}");
    // And the row reduces once the affix is known at a use site.
    assert_eq!(
        row_of(
            "addPrefix = p => q => q & prefix p\nr = users & addPrefix \"u_\"\n",
            "r"
        ),
        vec![
            "u_id = int",
            "u_name = string",
            "u_age = int",
            "u_active = bool"
        ]
    );
}

#[test]
fn polymorphic_map_keys() {
    // A helper that adds a prefix, with the affix as a parameter.
    assert_eq!(
        row_of(
            "prefixAll = p => query => query & prefix p\n\
             q = users & prefixAll \"u_\"\n",
            "q"
        ),
        vec![
            "u_id = int",
            "u_name = string",
            "u_age = int",
            "u_active = bool"
        ]
    );
    // The suffix form renames at the end, not the start.
    assert_eq!(
        row_of(
            "suffixAll = s => query => query & suffix s\n\
             q = users & suffixAll \"_v2\"\n",
            "q"
        ),
        vec![
            "id_v2 = int",
            "name_v2 = string",
            "age_v2 = int",
            "active_v2 = bool"
        ]
    );
}

#[test]
fn prefix_needs_a_literal() {
    // The affix decides the output row's labels, so a *computed* one is
    // refused rather than deferred: `upper "u"` is not a literal, and the
    // stage cannot know what to rename to.
    let e = err("q = users & prefix (upper \"u\")\n", "q");
    assert!(e.contains("literal") || e.contains("string"), "{e}");
}

#[test]
fn compose_polymorphic_helpers() {
    // Compose two key helpers: each stage's own row rule is instantiated once
    // per use, so the second consumes the first's output.
    assert_eq!(
        ty(
            "prefixAll = p => query => query & prefix p\n\
             suffixAll = s => query => query & suffix s\n\
             q = users & prefixAll \"u_\" & suffixAll \"_v2\"\n",
            "q"
        ),
        "query { u_id_v2 = int, u_name_v2 = string, u_age_v2 = int, u_active_v2 = bool }"
    );
}

#[test]
fn prefix_suffix_type_level() {
    // prefix adds a string to the beginning of each column name
    assert_eq!(
        ty("q = users & prefix \"u_\"\n", "q"),
        "query { u_id = int, u_name = string, u_age = int, u_active = bool }"
    );
    // suffix adds a string to the end of each column name
    assert_eq!(
        ty("q = users & suffix \"_old\"\n", "q"),
        "query { id_old = int, name_old = string, age_old = int, active_old = bool }"
    );
    // The mapping is visible in the type when the row is not reducible yet:
    // `keyMap (prefix "u_") r` is the row term.
    assert_eq!(
        ty("q = users & prefix \"u_\"\n", "q"),
        "query { u_id = int, u_name = string, u_age = int, u_active = bool }"
    );
}

#[test]
fn key_map_is_a_type_level_row_former() {
    assert_eq!(
        ty(
            "q : query (keyMap (prefix \"u_\") { id = int, name = string, age = int, active = bool }) = \
             users & prefix \"u_\"\n",
            "q"
        ),
        "query { u_id = int, u_name = string, u_age = int, u_active = bool }"
    );
    assert_eq!(
        ty(
            "q : query (keyMap (suffix \"_v2\") { id = int, name = string, age = int, active = bool }) = \
             users & suffix \"_v2\"\n",
            "q"
        ),
        "query { id_v2 = int, name_v2 = string, age_v2 = int, active_v2 = bool }"
    );
    // The signature's row names the rename's **input** row — `keyMap ?m ?r`
    // denotes `m` applied to `r` — so a one-column signature describes a
    // one-column *input*, not a one-column result. The pipeline here is handed
    // all four of `users`' columns, so the composed rename produces four
    // columns and this signature is rejected.
    //
    // The narrowing this test once asserted here is not a feature: it was the
    // comparison being skipped for a *chained* key stage. The form that really
    // narrows is a projection, `& select { id = .id }`, which produces the
    // one-column input the signature describes.
    let e = err(
        "q : query (keyMap (compose (prefix \"u_\") (suffix \"_v2\")) { id = int }) = \
         users & prefix \"u_\" & suffix \"_v2\"\n",
        "q",
    );
    assert!(e.contains("no column `u_name_v2`"), "{e}");
    assert_eq!(
        ty(
            "q : query (keyMap (compose (prefix \"u_\") (suffix \"_v2\")) { id = int }) = \
             users & select { id = .id } & prefix \"u_\" & suffix \"_v2\"\n",
            "q"
        ),
        "query { u_id_v2 = int }"
    );
}

#[test]
fn key_map_rejects_a_non_mapper() {
    let e = err(
        "q : query (keyMap (AsNullable) { id = int }) = users\n",
        "q",
    );
    assert!(
        e.contains("key mapper") || e.contains("KeyMap") || e.contains("kind"),
        "{e}"
    );
}

#[test]
fn directional_affix_witness_is_shared_with_result_mapper() {
    // The label parameter and the result row must mention the same mapper.
    // Otherwise a signature could claim that `prefix` changes a row with an
    // unrelated mapping witness.
    //
    // The witness is a label now, so the mismatch is between two label
    // variables: `symbol ?k` is the parameter's, while the result names
    // `prependSym m`. Tying them is what the `keyLabel` path does, so this
    // asserts on the specific disagreement rather than on any error at all.
    let e = err(
        "bad : symbol ?k -> query ?r -> query (keyMap (prependSym m) ?r) = prefix\n",
        "bad",
    );
    assert!(e.contains("type mismatch"), "{e}");
    // The printer spells a type variable with its sigil, so the message names
    // `?m` and `?k` — the same spelling the source would use.
    assert!(e.contains("expected ?m") && e.contains("found ?k"), "{e}");
}

#[test]
fn a_label_variable_cannot_also_be_a_row_variable() {
    // `?k` is the row parameter in `query ?k`; using the same variable as the
    // symbol label of a mapper used to bind it to `keyMap (labelPrefix ?k) ?r`
    // and overflow the stack while printing the cyclic type.
    let e = ty_err(
        "f = (p : query ?k -> query (keyMap (prependSym ?k) ?r)) => p\n",
        "f",
    )
    .expect("one variable cannot be both a row and a column label");
    assert!(e.contains("symbol label"), "{e}");
    assert!(e.contains("Row"), "{e}");
    // The row and the label are still allowed to be different variables.
    let t = ty(
        "f = (p : query (keyMap (prependSym ?k) ?r) -> query (keyMap (prependSym ?k) ?r)) => p\n",
        "f",
    );
    assert!(t.contains("keyMap"), "{t}");
}

#[test]
fn deferred_mapkey_polymorphic_helpers() {
    // A helper that adds a prefix (row is polymorphic)
    assert_eq!(
        ty(
            "addPrefix = p => q => q & prefix p\nresult = users & addPrefix \"u_\"\n",
            "result"
        ),
        "query { u_id = int, u_name = string, u_age = int, u_active = bool }"
    );

    // Helper function that adds a suffix
    assert_eq!(
        ty(
            "addSuffix = s => q => q & suffix s\nresult = users & addSuffix \"_v2\"\n",
            "result"
        ),
        "query { id_v2 = int, name_v2 = string, age_v2 = int, active_v2 = bool }"
    );

    // Composition through helpers
    assert_eq!(
        ty(
            "wrap = q => q & prefix \"tbl_\" & suffix \"_old\"\nresult = users & wrap\n",
            "result"
        ),
        "query { tbl_id_old = int, tbl_name_old = string, tbl_age_old = int, tbl_active_old = bool }"
    );
}

/// A key stage's rename must survive the stages around it.
///
/// `prefix`/`suffix` rename the row they are handed, and the rename is carried
/// as a `keyMap` term rather than a shape constraint. A `keyMap` term only
/// reduces once its inner row is closed, so a stage between the source and the
/// rename that narrows the row — `order`'s sort key, `where`'s predicate — must
/// still leave the term reducible by the time the row is used. It did not: the
/// rename was lost, so the columns the following `select` could see were the
/// *pre-rename* ones and every renamed column was reported missing.
#[test]
fn a_key_stage_survives_the_stages_around_it() {
    // Bare rename, and via a stage that does not constrain the row.
    assert!(ty("q = users & prefix \"lit_\"\n", "q").contains("lit_id"));
    assert!(ty("q = users & limit 1 & prefix \"lit_\"\n", "q").contains("lit_id"));

    // `order` constrains the row through its sort key; `where` through its
    // predicate. The rename must still land on the rows they produce.
    for stages in [
        "& order [asc .id] ",
        "& where (.age >= 1) ",
        "& order [asc .id] & limit 1 ",
    ] {
        let src = format!("q = users {stages}& prefix \"lit_\"\n");
        assert!(
            ty(&src, "q").contains("lit_id"),
            "the rename was dropped after {stages:?}: {}",
            ty(&src, "q")
        );
    }

    // The renamed columns must be *usable*, not merely present in a printed
    // type: reading one back through `select` is what completion does.
    assert_eq!(
        ty(
            "q = users & order [asc .id] & prefix \"lit_\" & select {x = .lit_id}\n",
            "q"
        ),
        "query { x = int }"
    );
    assert_eq!(
        ty(
            "q = users & where (.age >= 1) & prefix \"lit_\" & select {x = .lit_name}\n",
            "q"
        ),
        "query { x = string }"
    );
}

/// A signature that names too few columns says so.
///
/// The two ways a signature's row can disagree with the body's used to read the
/// same. Naming a column the body lacks is `no column `x``, which is right, but
/// the mirror case — the body having a column the signature does not — was
/// reported the same way, over the *signature's* columns. That named a column
/// that does exist and listed the very set that was short, so a signature that
/// had simply forgotten a column read as a complaint about the query.
///
/// A signature does not *narrow* a row; it has to match it. Narrowing is a
/// projection, `& select { … }`, which is an operation on the row
/// rather than a claim about it. A key stage's rename is not an exception: it
/// renames whatever row reaches it, so a one-column signature over a four-column
/// pipeline is missing columns like any other.
#[test]
fn a_signature_that_is_missing_a_column_says_so() {
    let msg = err("q : query { id = int } = users\n", "q");
    assert!(msg.contains("signature is missing column `name`"), "{msg}");
    // It still lists what the body produced, which is what to add.
    assert!(
        msg.contains("the query has: id, name, age, active"),
        "{msg}"
    );

    // The opposite mistake keeps its own wording: the column really is absent.
    let msg = err(
        "q : query { id = int, name = string, age = int, active = bool, oops = int } = users\n",
        "q",
    );
    assert!(msg.contains("no column `oops`"), "{msg}");
    assert!(msg.contains("available: id, name, age, active"), "{msg}");

    // The same rule holds across a key stage: `prefix`/`suffix` rename every
    // column they are handed, so the pipeline below still produces four, and a
    // one-column signature is missing three of them. This once read as
    // accepted — not because narrowing was allowed there, but because a
    // *chained* key stage left the term looking unreduced and the comparison
    // was skipped, which also let a nonexistent column through.
    let msg = err(
        "q : query { u_id_v2 = int } = users & prefix \"u_\" & suffix \"_v2\"\n",
        "q",
    );
    assert!(msg.contains("no column `u_name_v2`"), "{msg}");

    // The projection is what narrows, and then the signature matches.
    assert_eq!(
        ty(
            "q : query { u_id_v2 = int } = users & select { id = .id } & prefix \"u_\" & suffix \"_v2\"\n",
            "q"
        ),
        "query { u_id_v2 = int }"
    );
}

/// A chained key stage is checked like any other row.
///
/// A key stage's result is a `keyMap` term, and a *chained* one nests:
/// `keyMap (suffix "_v2") (keyMap (prefix "u_") users)`. Deciding whether that
/// term was reducible followed only a top-level variable, so the nested inner
/// row still looked open, the term was judged "not reducible yet", and
/// `unify_inner` treats that as satisfied-and-pending — the signature was never
/// compared. One key stage checked correctly, two silently did not, so a
/// signature naming a column no stage produces was accepted.
#[test]
fn a_chained_key_stage_is_still_checked_against_its_signature() {
    // A column the pipeline never produces. A single stage rejects it (and
    // still does, below); chaining must not make it acceptable.
    let e = err(
        "q : query { bogus = int } = users & prefix \"u_\" & suffix \"_v2\"\n",
        "q",
    );
    assert!(e.contains("no column `u_id_v2`"), "{e}");
    let e = err(
        "q : query { bogus = int } = users & suffix \"_v2\" & prefix \"u_\"\n",
        "q",
    );
    assert!(e.contains("no column `u_id_v2`"), "{e}");

    // A wrong column type is caught too, rather than accepted silently.
    let e = err(
        "q : query { u_id_v2 = string } = users & prefix \"u_\" & suffix \"_v2\"\n",
        "q",
    );
    assert!(e.contains("expected string, found int"), "{e}");

    // Three stages chain the same way.
    let e = err(
        "q : query { bogus = int } = users & prefix \"u_\" & suffix \"_v2\" & suffix \"_v3\"\n",
        "q",
    );
    assert!(e.contains("no column `u_id_v2_v3`"), "{e}");

    // The single-stage behavior is unchanged, and the honest signature over a
    // chained rename still matches.
    assert!(
        err("q : query { bogus = int } = users & prefix \"u_\"\n", "q")
            .contains("no column `u_id`")
    );
    assert_eq!(
        ty(
            "q : query { u_id_v2 = int, u_name_v2 = string, u_age_v2 = int, u_active_v2 = bool } = \
             users & prefix \"u_\" & suffix \"_v2\"\n",
            "q"
        ),
        "query { u_id_v2 = int, u_name_v2 = string, u_age_v2 = int, u_active_v2 = bool }"
    );
}

#[test]
fn kind_checking_basic() {
    // `prefix` and `suffix` share a shape, so the direction has to come from
    // the parameter's own type. Both must be present and distinct in the
    // prelude, or `suffix` silently prepends.
    assert!(ty("q = users & prefix \"u_\"\n", "q").contains("u_id"));
    assert!(ty("q = users & suffix \"_v2\"\n", "q").contains("id_v2"));
}

/// Whether `name` is a program the whole pipeline accepts: the checker takes
/// it and it compiles. `Err` is whatever rejected it.
fn compiles(src: &str, name: &str) -> Result<(), String> {
    let ws = Workspace::from_source(&format!("{TABLES}{src}"));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let tc = check(&ws);
    match crate::root_queries_checked(&ws, &tc)
        .into_iter()
        .find(|(n, _)| n == name)
    {
        Some((_, Ok(_))) => Ok(()),
        Some((_, Err(e))) => Err(e.message.clone()),
        None => Err(format!("`{name}` was not compiled")),
    }
}

/// A stage that *adds* a column is visible to the next stage of the same
/// helper.
///
/// Each stage of a helper is deferred: the helper's parameter is an open row
/// until the definition is applied to a query, so `q & update { up1 = … }`
/// types its result as the symbolic row `merge α { up1 = int }`. The next
/// stage's input is that term, and its columns have not been computed yet.
///
/// Every stage that reads its input's columns used to ask only "is this a bare
/// variable?", so an unreduced `merge` was read as a *finished* row and the
/// column the merge was about to contribute was reported missing. Only
/// `select` asked the right question, which is why the same pipeline worked
/// with `select` and failed with `update`, `where`, `order`, joins and `omit`.
/// Every case below was a rejection before the fix.
#[test]
fn a_stage_sees_the_column_the_previous_stage_added() {
    for (helper, expected) in [
        // The added column is read by the next `update`.
        (
            "h = q => q & update { up1 = .id } & update { up2 = .up1 }\n",
            "query { id = int, name = string, age = int, active = bool, up1 = int, up2 = int }",
        ),
        // ... by a `where`, and by an `order`.
        (
            "h = q => q & update { up1 = .id } & where (.up1 > 0)\n",
            "query { id = int, name = string, age = int, active = bool, up1 = int }",
        ),
        (
            "h = q => q & update { up1 = .id } & order [asc .up1]\n",
            "query { id = int, name = string, age = int, active = bool, up1 = int }",
        ),
        // ... and as a join's left key.
        (
            "h = q => q & update { up1 = .id } & leftJoin (orders & prefix \"o_\") (.<up1 == .>o_user_id)\n",
            "query { id = int, name = string, age = int, active = bool, up1 = int, \
             o_id = maybe int, o_user_id = maybe int, o_amount = maybe float, \
             o_status = maybe string }",
        ),
        // `omit` names the added column — a row equation, so before the fix the
        // equation met the unfinished `merge` term and the key looked absent.
        (
            "h = q => q & update { up1 = .id } & omit \"up1\"\n",
            "query { id = int, name = string, age = int, active = bool }",
        ),
        // A following `select` reads it too. This spelling worked before, and
        // must keep working.
        (
            "h = q => q & update { up1 = .id } & select {.up1}\n",
            "query { up1 = int }",
        ),
    ] {
        let src = format!("{helper}q = users & h\n");
        assert_eq!(ty(&src, "q"), expected, "{helper}");
        assert!(
            compiles(&src, "q").is_ok(),
            "{helper}: {:?}",
            compiles(&src, "q")
        );
    }

    // The renamed row is the subject's row, so the helper hands back every
    // column the subject declared, in the subject's order. A row requirement
    // adds a column to look for; it does not add or reorder fields.
    assert_eq!(
        ty(
            "h = q => q & suffix \"_a\" & where (.id_a > 0)\nq = users & h\n",
            "q"
        ),
        "query { id_a = int, name_a = string, age_a = int, active_a = bool }"
    );
}

/// The fix must not *accept* a column that no stage produces.
///
/// The deferral above is only sound because the equation stays pending: once
/// the helper is applied, the row is closed and a name nothing contributes is
/// still rejected. Reading the unfinished `merge` as final was wrong; so would
/// be skipping the comparison entirely.
///
/// Which phase reports it depends on the stage. An `update` field, an `omit`
/// key, a join predicate and a `select` field are checked against the row the
/// helper closes to, so the checker rejects them. A `where` condition and an
/// `order` key keep their `Within`/`Filter` equation pending with an open tail
/// — the same shape the `keyMap` helper above has — so the *compiler* is what
/// reports the absent column, and the message still names it.
#[test]
fn a_stage_still_rejects_a_column_no_stage_adds() {
    for helper in [
        "h = q => q & update { up1 = .id } & update { up2 = .nope }\n",
        "h = q => q & update { up1 = .id } & where (.nope > 0)\n",
        "h = q => q & update { up1 = .id } & order [asc .nope]\n",
        "h = q => q & update { up1 = .id } & leftJoin (orders & prefix \"o_\") (.<nope == .>o_user_id)\n",
        "h = q => q & update { up1 = .id } & omit \"nope\"\n",
        "h = q => q & update { up1 = .id } & select {.nope}\n",
    ] {
        let src = format!("{helper}q = users & h\n");
        // However the program is stopped — by the checker or by the compiler —
        // it is stopped, and the message names the column.
        let why = ty_err(&src, "q").unwrap_or_else(|| {
            compiles(&src, "q").expect_err("a column no stage adds must not compile")
        });
        assert!(why.contains("no column `nope`"), "{helper}: {why}");
    }
}

/// Diagnostics are rendered once per module text, inside the memoized check, so
/// a rendered message must still follow an edit to that text.
#[test]
fn a_rendered_diagnostic_follows_an_edit() {
    let src = "q : query { a = int } = table \"s\" \"t\" & where \"x\"\n";
    let mut ws = Workspace::from_source(src);
    let before = check(&ws);
    assert_eq!(before.errors().len(), 1, "{:?}", before.errors());
    assert_eq!(before.errors()[0].diag.line, 1);
    assert!(
        before.errors()[0].diag.source.contains("where \"x\""),
        "{:?}",
        before.errors()[0]
    );

    assert!(ws.set_source(ws.root, format!("# a comment line\n{src}")));
    let after = check(&ws);
    assert_eq!(after.errors().len(), 1, "{:?}", after.errors());
    assert_eq!(after.errors()[0].diag.line, 2, "{:?}", after.errors()[0]);
    assert!(
        after.errors()[0].diag.source.contains("where \"x\""),
        "{:?}",
        after.errors()[0]
    );
}

/// Checking mode pushes an expected type **down**; synthesis recovers it by
/// unifying afterwards.
///
/// # What these tests do and do not establish
///
/// They pin the *observable behavior* of the checker at the forms where an
/// expectation is available: a lambda parameter, a record field, a list
/// element, a `case` arm. That behavior is what the language promises, and it
/// is worth locking down.
///
/// They do **not** establish that the checking overrides are *necessary*.
/// Measured, not assumed: with `check_record`, `check_lambda` and `check_list`
/// all disabled so that every expression took the synthesize-then-coerce path,
/// this entire suite still passed. The existing constraint solver already
/// handles every case covered below — its `solve` worklist defers a comparison
/// and re-runs it, which recovers by scheduling what checking recovers by
/// direction.
///
/// So the overrides are a *replacement for a workaround*, not a fix for a
/// failing test, and Phase 1 of the consolidation is not yet earning its
/// complexity here. The direction becomes load-bearing when the deferral
/// protocol is removed: a case that currently waits for `solve` to re-run has
/// nowhere to wait once the expectation arrives up front. Deleting the
/// `Ok(false)` paths without first having this direction in place is where the
/// `5d34464` class of bug would return.
mod bidirectional {
    use super::*;

    /// A lambda's parameter type comes from the expected function type.
    ///
    /// `>>>` is `(?a -> ?b) -> (?b -> c) -> ?a -> c`, so both operands are checked
    /// against a *known* function type. Before checking mode, `infer_lambda`
    /// bound the parameter to a fresh variable and the body decided the type:
    /// sound, but it meant the expectation contributed nothing, and an
    /// annotated helper was the workaround when the body could not determine
    /// the parameter on its own.
    #[test]
    fn a_lambda_parameter_comes_from_the_expected_type() {
        // The inline lambda is checked against `expr ?g ?r string -> expr ?g ?r string`
        // from `>>>`'s signature, so `.name` is known to be a string column and
        // the whole expression is a string — not an unsolved variable.
        assert_eq!(
            ty("q = users & select { x = (f => upper f) .name }\n", "q"),
            "query { x = string }"
        );
        // The same shape at another column type must select that type, which is
        // only possible if the expectation reached the parameter.
        assert_eq!(
            ty("q = users & select { x = (f => f + 1) .age }\n", "q"),
            "query { x = int }"
        );
    }

    /// A parameter pinned to one row names itself in a later column error.
    ///
    /// A bare parameter is still one variable that its first expression use
    /// fixes — changing that would break `(f => upper f) .name` above, because
    /// the caller is what supplies the row. What is fixable is the message: the
    /// second use after a projection used to report `no column k2; available k,
    /// status`, which names neither the parameter nor the reason. The advice
    /// carries the annotation that makes the program compile.
    #[test]
    fn a_parameter_pinned_to_one_row_is_named_in_the_column_error() {
        let msg = types(
            "a : query { k = string, status = string } = table \"s\" \"a\"\n\
             f = pd => a & where (.k == pd) & select { k2 = .k } & where (.k2 >= pd)\n",
        )
        .into_iter()
        .find(|(name, _)| name == "f")
        .expect("the definition is there")
        .1
        .expect_err("the second use is at another row");
        assert!(msg.contains("`pd`"), "{msg}");
        assert!(msg.contains("(pd : t)"), "{msg}");
        assert!(msg.contains("(pd : expr ?g ??r t)"), "{msg}");
    }

    /// A record literal's field types come from the expected row.
    ///
    /// A stage's record argument is checked against the row that stage
    /// declares, so a field that is wrong is reported against that field rather
    /// than against the whole record.
    #[test]
    fn a_record_field_is_checked_against_the_expected_row() {
        // `ifThenElse` takes `expr ?g ?r a` in both branches, so both are checked
        // at one type. A mismatched branch is a type error, not an unsolved
        // variable that later becomes one.
        assert_eq!(
            ty(
                "q = users & select { x = ifThenElse .active \"y\" \"n\" }\n",
                "q"
            ),
            "query { x = string }"
        );
        assert_eq!(
            ty("q = users & select { x = ifThenElse .active 1 2 }\n", "q"),
            "query { x = int }"
        );
    }

    /// A `case`'s conditions and values are checked against the types the form
    /// fixes in advance, so both directions agree.
    #[test]
    fn a_case_arm_is_checked_against_the_expected_type() {
        assert_eq!(
            ty(
                "q = users & select { x = case { .age > 18 -> \"adult\"; true -> \"minor\" } }\n",
                "q"
            ),
            "query { x = string }"
        );
        // Every value arm must be the *same* type, which is what checking all
        // of them against one expected type enforces.
        assert!(
            ty_err(
                "q = users & select { x = case { .age > 18 -> 1; true -> \"minor\" } }\n",
                "q"
            )
            .is_some(),
            "arms of different types must be rejected"
        );
    }

    /// A list literal's element type comes from the expected `list t`.
    ///
    /// `inList : list a -> expr ?g ?r a -> expr ?g ?r bool`, so once the second
    /// argument fixes `a` the first is checked against a *known* `list a`.
    /// Checking the list downwards is what lets the literal be typed by that
    /// element type rather than by a fresh variable the second argument later
    /// solves.
    #[test]
    fn a_list_is_checked_against_its_expected_element_type() {
        assert_eq!(
            ty("q = users & where (inList [\"a\", \"b\"] .name)\n", "q"),
            "query { id = int, name = string, age = int, active = bool }"
        );
        // Elements of the wrong type are rejected against the element type the
        // second argument established.
        assert!(
            ty_err("q = users & where (inList [1, 2] .name)\n", "q").is_some(),
            "an int list against a string column must be rejected"
        );
    }

    /// A duplicate record field is reported on both the checked and the
    /// synthesized path.
    ///
    /// The rule lives in `infer_record`; checking mode visits the fields
    /// itself, so it has to apply the same rule. Reporting it in only one
    /// direction would make the diagnostic depend on which way the type flowed.
    #[test]
    fn a_duplicate_record_field_is_reported_when_checked_too() {
        assert!(
            ty_err(
                "q = users & select { x = ifThenElse .active \"a\" \"a\" }\n",
                "q"
            )
            .is_none(),
            "a well-formed case must still check"
        );
        // Two different fields with the same name in one record literal.
        assert!(
            ty_err(
                "h : row (mapValue (expr ?g ?r) { a = string }) -> expr ?g ?r string = sql \"$1\"\n\
                 q = users & select { x = h { a = \"1\", a = \"2\" } }\n",
                "q"
            )
            .is_some(),
            "a duplicate field must be reported"
        );
    }
}

/// Every expression node is typed **completely**, rows included.
///
/// `use_ty` answers "what scalar is this node", which by construction answers
/// `None` for a query: it filters to `Scalar`/`Open` and drops everything else.
/// The checker does record the whole type per `ExprId`, but it stored
/// `self.resolve(&t)` — a *shallow* resolve that chases a top-level variable and
/// stops. `query ?r` therefore came back with `r` still a variable, so the row
/// was recorded and unreachable at the same time: the printed form said
/// `query { id = int }` while the structured read said `None`.
///
/// That is what forced a consumer to recover a `table`'s columns from the
/// *declaring definition's* signature — a second reading of a fact the node
/// already carried. This asserts the node answers for itself, on the shapes
/// where the old shallow resolve gave nothing: a table, a stage applied to one,
/// a projection that changes the row, and a join whose row is the merge of two.
#[test]
fn every_node_records_its_whole_type() {
    let ws = Workspace::from_source(
        "users : query { id = int, name = string } = table \"s\" \"users\"\n\
         orders : query { oid = int, uid = int } = table \"s\" \"orders\"\n\
         q = users & where (.id > 1) & select { .name }\n\
         r = users & innerJoin orders (.<id == .>uid)\n",
    );
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());

    // The row each node denotes, found by its source text so the assertion names
    // the construct rather than an opaque id.
    let text = &ws.modules[ws.root].text;
    let fields_of = |needle: &str| -> Option<Vec<(String, crate::core::ScalarType)>> {
        tc.use_ids(ws.root).into_iter().find_map(|id| {
            let span = ws.modules[ws.root]
                .module
                .defs
                .iter()
                .flat_map(|d| all_exprs(&d.body))
                .find(|e| {
                    e.id == id
                        && text
                            .get(e.span.start as usize..e.span.end as usize)
                            .is_some_and(|s| s == needle)
                })
                .map(|e| e.span)?;
            let _ = span;
            match tc.use_scheme(ws.root, id)? {
                crate::check::SchemeView::Query { fields } => fields,
                _ => None,
            }
        })
    };

    let names = |fs: &[(String, crate::core::ScalarType)]| {
        fs.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>()
    };

    for (src, want) in [
        ("table \"s\" \"users\"", vec!["id", "name"]),
        ("table \"s\" \"orders\"", vec!["oid", "uid"]),
        ("users & where (.id > 1)", vec!["id", "name"]),
        ("users & where (.id > 1) & select { .name }", vec!["name"]),
        (
            "users & innerJoin orders (.<id == .>uid)",
            vec!["id", "name", "oid", "uid"],
        ),
    ] {
        let got = fields_of(src).unwrap_or_else(|| {
            panic!("`{src}` recorded no query row; a node that carries a row must expose it")
        });
        assert_eq!(names(&got), want, "`{src}` recorded the wrong row: {got:?}");
    }
}

#[test]
fn join_and_set_nodes_record_both_query_boundaries() {
    let ws = Workspace::from_source(
        "users : query { id = int, name = string } = table \"s\" \"users\"\n\
         orders : query { oid = int, uid = int } = table \"s\" \"orders\"\n\
         vips : query { id = int, name = string } = table \"s\" \"vips\"\n\
         joined = users & innerJoin orders (.<id == .>uid)\n\
         combined = users & union vips\n",
    );
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());
    let root = ws.root;
    for (name, kind, output) in [
        (
            "joined",
            crate::check::CombineKind::Join(crate::ir::JoinKind::Inner),
            vec!["id", "name", "oid", "uid"],
        ),
        (
            "combined",
            crate::check::CombineKind::Set(crate::ir::SetKind::Union),
            vec!["id", "name"],
        ),
    ] {
        let def = ws.modules[root]
            .module
            .defs
            .iter()
            .position(|d| d.name == name)
            .expect("definition");
        let combine = tc
            .typed_body(root, def)
            .expect("typed body")
            .nodes()
            .iter()
            .find_map(|node| node.combine.as_ref());
        let combine = combine.expect("combine record");
        assert_eq!(combine.kind, kind);
        assert_eq!(combine.inputs.len(), 2);
        assert_eq!(
            combine
                .output
                .as_ref()
                .unwrap()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            output
        );
    }
}

/// A typed node answers by the span it was filed under, and an untyped one not
/// at all.
///
/// `use_type` is keyed by span rather than by node, and the typed tree is what
/// answers it now. Two directions matter, and a program that fails partway is
/// included on purpose because that is where the two sets differ:
///
/// * a node the checker typed is reachable by its span, through the same node
///   the `ExprId` index reaches, and answers with that node's printed form;
/// * a node it did not type is not reachable — an untyped node that published
///   itself would hand a caller a type the checker never recorded, which is the
///   shape the `use_ids` regression had.
#[test]
fn a_typed_node_answers_by_the_span_it_was_filed_under() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut programs: Vec<(String, Workspace)> = vec![
        (
            "names, columns, and literals".into(),
            Workspace::from_source(&format!(
                "{TABLES}q = users & select {{ x = upper .name, y = 1 + 2.0 }}\n"
            )),
        ),
        (
            "a literal lifted to its signature".into(),
            Workspace::from_source("d : date = \"2025-12-31\"\n"),
        ),
        (
            "a case whose forks disagree on a type".into(),
            Workspace::from_source(&format!(
                "{TABLES}q = case {{ .active -> 1; true -> 2.0 }}\n"
            )),
        ),
        (
            "a definition that failed partway".into(),
            Workspace::from_source(&format!("{TABLES}q = 1 + nosuch\n")),
        ),
    ];
    for f in [
        "report.cagara",
        "public.cagara",
        "schema.cagara",
        "errors.cagara",
    ] {
        programs.push((f.to_string(), Workspace::open(&dir.join(f))));
    }

    let (mut typed, mut untyped) = (0usize, 0usize);
    for (what, ws) in &programs {
        let tc = check(ws);
        for (m, module) in ws.modules.iter().enumerate() {
            for i in 0..module.module.defs.len() {
                let Some(tree) = tc.typed_body(m, i) else {
                    continue;
                };
                for node in tree.nodes() {
                    let span = node.key_span;
                    let answer = tc.use_type(m, span);
                    if node.view.is_some() {
                        assert_eq!(
                            tc.typed_node_at(m, span).map(|n| n.id),
                            Some(node.id),
                            "{what}: module {m}, node {} is filed under {span:?}",
                            node.id
                        );
                        assert_eq!(
                            answer,
                            Some(node.shown.as_str()),
                            "{what}: module {m}, node {} printed type",
                            node.id
                        );
                        typed += 1;
                    } else {
                        assert_eq!(
                            answer, None,
                            "{what}: module {m}, untyped node {} published a type",
                            node.id
                        );
                        untyped += 1;
                    }
                }
            }
        }
    }
    assert!(
        typed > 0 && untyped > 0,
        "the programs must exercise both a typed and an untyped node: {typed} typed, {untyped} untyped"
    );
}

/// Every expression in a body, for a test locating a node by its source text.
fn all_exprs(e: &cagara_syntax::ast::Expr) -> Vec<&cagara_syntax::ast::Expr> {
    use cagara_syntax::ast::ExprKind as K;
    let mut out = vec![e];
    match &e.kind {
        K::App(f, args) => {
            out.extend(all_exprs(f));
            for a in args {
                out.extend(all_exprs(a));
            }
        }
        K::Record(fs) => {
            for (_, v) in fs {
                out.extend(all_exprs(v));
            }
        }
        K::Lambda(_, b) => out.extend(all_exprs(b)),
        K::List(xs) => {
            for x in xs {
                out.extend(all_exprs(x));
            }
        }
        K::Case(arms) => {
            for (c, v) in arms {
                out.extend(all_exprs(c));
                out.extend(all_exprs(v));
            }
        }
        K::Proj(b, _) => out.extend(all_exprs(b)),
        _ => {}
    }
    out
}

/// The checker records **what each name resolved to**, not only its type.
///
/// This is the fact normalization needs and could not previously get: `use_ty`
/// says an expression is a `string`, but not *which* definition produced it.
/// Without the resolution, any phase expanding a call has to look the name up
/// again — a second answer waiting to disagree with the checker's.
#[test]
fn the_checker_records_what_each_name_resolved_to() {
    let ws = Workspace::from_source(&format!(
        "{TABLES}up = upper\nq = users & select {{ x = up .name }}\n"
    ));
    let tc = check(&ws);
    // `up` in `up .name` is a name occurrence, so it has a resolution.
    let ids = tc.resolved_ids(ws.root);
    assert!(!ids.is_empty(), "no resolutions were recorded");
    // Every resolved occurrence must name a real definition in this module.
    let defs = &ws.modules[ws.root].module.defs;
    for id in &ids {
        match tc.resolution(ws.root, *id).expect("listed but absent") {
            crate::check::Resolved::Def((m, d)) => {
                assert!(
                    *d < ws.modules[*m].module.defs.len(),
                    "resolution points at a definition that does not exist"
                );
            }
            crate::check::Resolved::Overloads { module, defs: ds } => {
                assert!(!ds.is_empty(), "an overload resolution with no candidates");
                for d in ds {
                    assert!(*d < ws.modules[*module].module.defs.len());
                }
            }
        }
    }
    // `upper` is reached through the alias `up`, and the resolution must name
    // the *definition the name was written as* — following the alias is
    // normalization's job, not the checker's.
    let up = defs.iter().position(|d| d.name == "up").unwrap();
    assert!(
        ids.iter().any(|id| matches!(
            tc.resolution(ws.root, *id),
            Some(crate::check::Resolved::Def((_, d))) if *d == up
        )),
        "the alias `up` was not recorded as the resolution of its own use"
    );
}

/// The resolution covers the cases that produced the alias and computed-head
/// bugs, including the shapes where a name is used *as a value* rather than
/// applied directly.
///
/// `07a7e12` and `3624dfc` were each about a call the checker accepted and the
/// elaborator refused, and each was a *different spelling* of the same program.
/// The resolution exists so the elaborator never has to re-derive what a name
/// meant; these are the spellings that must therefore be recorded.
///
/// A resolution may point into another module: `upper` is the prelude's, and
/// the occurrence is the user's. That is the point — the location of the *use*
/// and the location of the *definition* are independent, which is exactly what
/// a name-based second lookup in the elaborator could get wrong.
#[test]
fn resolution_covers_the_shapes_that_produced_the_alias_bugs() {
    for (what, src, want) in [
        // A direct call into the prelude.
        (
            "direct",
            "q = users & select { x = upper .name }\n",
            "upper",
        ),
        // A bare-name alias, applied. `f = upper` then `f .name`.
        (
            "alias",
            "f = upper\nq = users & select { x = f .name }\n",
            "f",
        ),
        // An alias of an alias.
        (
            "alias chain",
            "f = upper\ng = f\nq = users & select { x = g .name }\n",
            "g",
        ),
        // A name used as a *value*, passed to a composition rather than
        // applied. This is the path that failed differently from a direct call.
        (
            "value in composition",
            "p = trim >>> upper\nq = users & select { x = p .name }\n",
            "p",
        ),
        // An alias used as a value inside a composition.
        (
            "alias as value",
            "up = upper\np = trim >>> up\nq = users & select { x = p .name }\n",
            "up",
        ),
        // A parameter holding a function, applied through the body.
        (
            "function parameter",
            "app = g => (g .name)\nq = users & select { x = app upper }\n",
            "app",
        ),
    ] {
        let ws = Workspace::from_source(&format!("{TABLES}{src}"));
        let tc = check(&ws);
        assert!(tc.errors().is_empty(), "{what}: {:?}", tc.errors());
        // Look the wanted name up in *every* module: it may be the prelude's.
        let want_index = (0..ws.modules.len()).find_map(|m| {
            ws.modules[m]
                .module
                .defs
                .iter()
                .position(|d| d.name == want)
                .map(|i| (m, i))
        });
        let (want_module, want_def) =
            want_index.unwrap_or_else(|| panic!("{what}: no definition `{want}` anywhere"));
        let found = tc.resolved_ids(ws.root).iter().any(|id| {
            match tc.resolution(ws.root, *id) {
                Some(crate::check::Resolved::Def((m, d))) => (*m, *d) == (want_module, want_def),
                // An overloaded name records its *set*, and the choice for this
                // use travels with it: the definition reached is a member.
                Some(crate::check::Resolved::Overloads { module, defs }) => {
                    *module == want_module && defs.contains(&want_def)
                }
                _ => false,
            }
        });
        assert!(
            found,
            "{what}: the use of `{want}` (module {want_module}, def {want_def}) was not \
             recorded as a resolution; the elaborator would have to look it up again"
        );
    }
}

/// The checker records a type for an **application** node, not only for its
/// head and arguments.
///
/// Found by the normalization migration: `infer_app` returned the function
/// result type but never pushed the application's own `ExprId` into `uses`, so
/// `use_ty(app_id)` had no answer. A consumer that builds a node from the
/// application — which is every consumer that wants the type of `upper .name`
/// rather than of `upper` — had nothing to read.
#[test]
fn an_application_records_its_own_type() {
    let ws = Workspace::from_source(&format!(
        "{TABLES}q = users & select {{ x = upper .name }}\n"
    ));
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());
    // Find the `upper .name` application's `ExprId` and ask for its type.
    // By *name*, not by index: `TABLES` already defines `users`, so position 1
    // is a table definition and its only application is the `table` call.
    let def = ws.modules[ws.root]
        .module
        .defs
        .iter()
        .find(|d| d.name == "q")
        .expect("the test program defines `q`");
    let mut apps = Vec::new();
    fn walk<'a>(e: &'a cagara_syntax::ast::Expr, out: &mut Vec<&'a cagara_syntax::ast::Expr>) {
        use cagara_syntax::ast::ExprKind as K;
        match &e.kind {
            K::App(f, args) => {
                out.push(e);
                walk(f, out);
                for a in args.iter() {
                    walk(a, out);
                }
            }
            K::Record(fs) => {
                for (_, v) in fs {
                    walk(v, out);
                }
            }
            K::Proj(b, _) => walk(b, out),
            K::Lambda(_, b) => walk(b, out),
            _ => {}
        }
    }
    walk(&def.body, &mut apps);
    assert!(!apps.is_empty(), "no application found in the test program");
    // The walk collects every application, including the outer pipeline
    // (`users & select {…}`), whose type is a `query` and therefore not a
    // scalar. What must have a recorded type is the *inside* one — the
    // `upper .name` whose type is `expr ?g ?r string`. Asserting on any
    // application at all would pass for the wrong reason.
    let scalars: Vec<(u32, crate::core::ScalarType)> = apps
        .iter()
        .filter_map(|a| tc.use_ty(ws.root, a.id).map(|t| (a.id, t)))
        .collect();
    assert!(
        !scalars.is_empty(),
        "no scalar application had a recorded type; apps={:?} all-use-ids={:?}",
        apps.iter().map(|a| a.id).collect::<Vec<_>>(),
        tc.use_ids(ws.root)
    );
    assert!(
        scalars
            .iter()
            .any(|(_, t)| *t == crate::core::ScalarType::String),
        "the `upper .name` application should be a string, got {scalars:?}"
    );
}

/// `use_ids` lists the nodes the checker recorded a type for — no more.
///
/// The typed tree covers the **whole** body, typed or not, because a consumer
/// walking it wants the shape of the definition. `use_ids` answers a narrower
/// question: "which nodes did the checker give a type". A definition that fails
/// partway leaves the node it failed on in the tree with no view, and listing
/// that id hands a caller something `use_scheme` and `use_ty` both answer `None`
/// for — the reason the predicate below reads the node rather than the index.
#[test]
fn use_ids_lists_only_nodes_the_checker_typed() {
    // The application fails on its unknown second operand, after the head and
    // the literal were typed, so the definition has a tree with untyped nodes
    // in it.
    let ws = Workspace::from_source(&format!("{TABLES}q = 1 + nosuch\n"));
    let def = ws.modules[ws.root]
        .module
        .defs
        .iter()
        .position(|d| d.name == "q")
        .expect("the test program defines `q`");
    let tc = check(&ws);
    assert!(
        tc.error_for(ws.root, def).is_some(),
        "the test program must fail, or the partial case is not exercised"
    );
    let tree = tc
        .typed_body(ws.root, def)
        .expect("a definition that typed some node still has a tree");
    assert!(
        tree.nodes().iter().any(|n| n.view.is_none()),
        "the test program must leave a node untyped"
    );

    let ids = tc.use_ids(ws.root);
    for node in tree.nodes() {
        assert_eq!(
            ids.contains(&node.id),
            node.view.is_some(),
            "node {} ({:?}) is listed by use_ids exactly when it was typed",
            node.id,
            node.span
        );
    }
}

/// `ExprId`s are unique within a module, which is what makes `(module, ExprId)`
/// a sound key for `use_ty` and the resolution map.
///
/// Worth pinning because both maps depend on it and neither would fail
/// *loudly* if it stopped being true: a colliding id would silently return
/// another expression's type, which is the kind of wrong answer that looks
/// like a plausible one.
#[test]
fn exprids_are_unique_within_a_module() {
    let ws = Workspace::from_source(
        "a : query { x = int } = table \"s\" \"t1\"\n\
         b : query { y = float } = table \"s\" \"t2\"\n",
    );
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());
    // Every expression id the checker recorded, with the type it recorded.
    let ids = tc.use_ids(ws.root);
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "use_ids returned a duplicate");
    // Two definitions in one module still number their expressions into one
    // sequence, so their applications have distinct ids.
    let mut app_ids: Vec<u32> = Vec::new();
    for d in &ws.modules[ws.root].module.defs {
        if let cagara_syntax::ast::ExprKind::App(_, _) = &d.body.kind {
            app_ids.push(d.body.id);
        }
    }
    assert_eq!(app_ids.len(), 2, "expected two applications: {app_ids:?}");
    assert_ne!(
        app_ids[0], app_ids[1],
        "two definitions in one module must not share an ExprId"
    );
}

/// A literal is polymorphic, so every fork of a `case` ends up with the `case`'s
/// own type.
///
/// `1` is not `int`. It is a value that takes whatever numeric type its context
/// demands, like Haskell's `fromInteger`; `"paid"` is the same for
/// `fromString`. So a `case` whose forks mention literals of different kinds is
/// not a type error — each literal is instantiated at the one type the `case`
/// settles on, and the `case` therefore does not claim a type that one of its
/// own forks lacks.
///
/// This is what made `case { c -> 1; true -> 2.0 }` look wrong: the `1` fork was
/// being *recorded* at its default kind `int` while the `case` resolved to
/// `float`. The fix is not to reject the program but to record the literal at
/// the type it was lifted to, which is what `check` now does for every checked
/// literal.
#[test]
fn a_literal_fork_takes_the_cases_type() {
    // `1` beside `2.0` is one numeric type, and the literal takes it.
    assert_eq!(
        ty(
            "q = users & select { x = case { .active -> 1; true -> 2.0 } }\n",
            "q"
        ),
        "query { x = float }"
    );
    // The same in the other order, and with the literal in the default arm.
    assert_eq!(
        ty(
            "q = users & select { x = case { .active -> 2.0; true -> 1 } }\n",
            "q"
        ),
        "query { x = float }"
    );
    assert_eq!(
        ty(
            "q = users & select { x = case { .active -> 1.5; true -> 0 } }\n",
            "q"
        ),
        "query { x = float }"
    );
    // Two integer literals stay integer.
    assert_eq!(
        ty(
            "q = users & select { x = case { .active -> 1; true -> 2 } }\n",
            "q"
        ),
        "query { x = int }"
    );
    // A string literal beside a `date` column is instantiated at `date`: the
    // `fromString` half of the same rule. `TABLES` has no date column, so the
    // table is declared here.
    assert_eq!(
        ty(
            "d : query { id = int, at = date } = table \"s\" \"d\"\n\
             q = d & select { x = ifThenElse (.id > 0) \"2020-01-01\" .at }\n",
            "q"
        ),
        "query { x = date }"
    );

    // `ifThenElse` is the same construct written as a definition, so it must
    // agree with `case` rather than differing — the rule lives in `check`, not
    // in the `case` form.
    assert_eq!(
        ty("q = users & select { x = ifThenElse .active 1 2.0 }\n", "q"),
        "query { x = float }"
    );
    assert_eq!(
        ty("q = users & select { x = ifThenElse .active 1 2 }\n", "q"),
        "query { x = int }"
    );

    // The *recorded* fork type is the lifted one, not the literal's default
    // kind. This is the fact the type above cannot show: the fork `1` must be
    // recorded as `float`, or the `case` is typed `float` while a fork inside it
    // says `int`.
    let ws = Workspace::from_source(&format!(
        "{TABLES}q = users & select {{ x = case {{ .active -> 1; true -> 2.0 }} }}\n"
    ));
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());
    let body = &ws.modules[ws.root].module.defs[2].body;
    let mut lits = Vec::new();
    collect_lits(body, &mut lits);
    let one = lits
        .iter()
        .find(|(_, text)| text.starts_with("Int("))
        .expect("the `1` fork");
    assert_eq!(
        format!("{:?}", tc.use_ty(ws.root, one.0)),
        "Some(Float)",
        "`1` in a float `case` is a float, not an int"
    );

    fn collect_lits(e: &cagara_syntax::ast::Expr, out: &mut Vec<(u32, String)>) {
        use cagara_syntax::ast::ExprKind as K;
        if let K::Lit(l) = &e.kind {
            out.push((e.id, format!("{l:?}")));
        }
        match &e.kind {
            K::Record(fs) => {
                for (_, v) in fs {
                    collect_lits(v, out);
                }
            }
            K::Case(arms) => {
                for (c, v) in arms {
                    collect_lits(c, out);
                    collect_lits(v, out);
                }
            }
            K::Proj(b, _) => collect_lits(b, out),
            K::App(f, a) => {
                collect_lits(f, out);
                for x in a.iter() {
                    collect_lits(x, out);
                }
            }
            K::Lambda(_, b) => collect_lits(b, out),
            _ => {}
        }
    }
}

/// Self and mutual recursion are rejected even without a type annotation.
///
/// An unannotated cycle used to receive a fresh type variable: `q = q` checked
/// as `q : a`, and the file exited successfully with no SQL because only the
/// normalizer — reached for query-typed definitions — noticed the recursion.
#[test]
fn unannotated_recursion_is_rejected() {
    for src in ["q = q\n", "a = b\nb = a\n", "q = q + 1\n"] {
        let ts = types(src);
        assert!(
            ts.iter().any(|(_, r)| r
                .as_ref()
                .is_err_and(|e| e.contains("refers to itself; recursion is not supported"))),
            "{src:?} produced {ts:?}"
        );
    }
}

/// The time constants are **values**, so a date can name one without a row.
///
/// `currentDate : date` (not `expr ?g ?r date`) is what makes
/// `start : date = currentDate` a definition, and a value still works
/// everywhere an expression is expected — `addDays 1 currentDate` and
/// `(.d >= start)` both take it. `nothing` stays row-indexed: it is a column
/// value in a projection, and a bare polymorphic value is not accepted there.
#[test]
fn date_constants_are_values() {
    let src = "t : query { d = date } = table \"s\" \"t\"\n\
               start : date = currentDate\n\
               q = t & select { x = addDays 1 currentDate, z = .d >= start }\n";
    assert_eq!(ty(src, "start"), "date");
    assert_eq!(ty(src, "q"), "query { x = date, z = bool }");
    // A value type parameter takes a computed value.
    let param = "t : query { d = date } = table \"s\" \"t\"\n\
                 after = (x : date) => t & where (.d >= x)\n\
                 q = after currentDate\n";
    assert_eq!(ty(param, "q"), "query { d = date }");
}

/// A join's row lists the left side first, then what it takes from the right.
///
/// Both halves matter: a take field whose name is new (`o_amount`) and one that
/// renames a column the left side also has (`o_id` beside `id`). The order is
/// what `--types` prints and what a positional diagnostic reads, so it is worth
/// pinning rather than being whatever the row reducer happened to produce.
#[test]
fn a_join_row_is_the_left_side_then_its_takes() {
    let order = "u : query { id = int, name = string } = table \"s\" \"u\"\n\
                 o : query { id = int, user_id = int, amount = float } = table \"s\" \"o\"\n\
                 o2 = o & select { user_id = .user_id, o_id = .id, o_amount = .amount }\n\
                 q = u & leftJoin o2 (.<id == .>user_id)\n";
    assert_eq!(
        ty(order, "q"),
        "query { id = int, name = string, user_id = maybe int, o_id = maybe int, o_amount = maybe float }"
    );
    // An inner join keeps the right side non-null, and the order is the same.
    let inner = order.replace("leftJoin", "innerJoin");
    assert_eq!(
        ty(&inner, "q"),
        "query { id = int, name = string, user_id = int, o_id = int, o_amount = float }"
    );
}

/// There is no separate join spelling for "keep these columns from the right".
///
/// A `select` on the operand already says it, for every join kind, and the join
/// itself is three arguments rather than five. The four `*JoinWith` names were
/// tried and removed: they were a second way to say what `select` says, and they
/// made the overlap rule ("a name both sides have is a type error") look like it
/// needed a join-level answer instead of an operand-level one.
#[test]
fn reshaping_a_join_operand_is_what_names_the_output_columns() {
    // The old spellings are gone.
    for stale in [
        "innerJoinWith",
        "leftJoinWith",
        "rightJoinWith",
        "fullJoinWith",
    ] {
        let e = err(
            &format!("q = users & {stale} orders (.<id == .>user_id) {{}}\n"),
            "q",
        );
        assert!(
            e.contains("unknown name") || e.contains("no overload"),
            "`{stale}` should not exist: {e}"
        );
    }
    // An overlapping join is expressible by renaming on the operand, and the
    // join keeps the ordinary three-argument shape.
    assert_eq!(
        ty(
            "q = users & innerJoin (orders & select { user_id = .user_id, order_id = .id }) \
             (.<id == .>user_id)\n",
            "q"
        ),
        "query { id = int, name = string, age = int, active = bool, user_id = int, order_id = int }"
    );
    // A name both sides have is *renamed*: the left keeps its name and its
    // position, and the right keeps its value under `right_<name>`. Nothing is
    // dropped, so there is nothing to warn about — the previous version kept the
    // left one and dropped the right, which made it unreachable and warned
    // instead of preventing the wrong answer.
    assert_eq!(
        ty("q = users & innerJoin orders (.<id == .>user_id)\n", "q"),
        "query { id = int, name = string, age = int, active = bool, right_id = int, user_id = int, amount = float, status = string }",
        "the left `id` keeps its name and the right one is `right_id`"
    );
    assert!(
        warnings("q = users & innerJoin orders (.<id == .>user_id)\n").is_empty(),
        "a renamed collision loses nothing, so it says nothing"
    );
    // A join with nothing in common says nothing.
    assert!(warnings(
        "q = users & innerJoin (orders & select { user_id = .user_id }) (.<id == .>user_id)\n"
    )
    .is_empty());
}

/// `asc`/`desc` take an `expr`, and an aggregate is not one.
///
/// The key phase rule is stated where a key is *built*, not where one is
/// consumed: `asc` and `desc` are the only producers, and their argument is the
/// expression being sorted by. It used to be checked only for a bare key
/// (`order [sum .id]`), so `order [asc (sum .id)]` was accepted by the checker
/// and refused much later by the compiler — the same program, two verdicts.
#[test]
fn an_aggregate_cannot_be_a_sort_key_even_when_wrapped() {
    for src in [
        "q = users & order [asc (sum .id)]\n",
        "q = users & order [desc (over { partition = [.active] } (sum .age))]\n",
        "q = users & select { r = rowNumber { order = [asc (count)] } }\n",
        "q = users & where (rowNumber { order = [desc (sum .id)] } <= 3)\n",
    ] {
        let e = err(src, "q");
        // `asc` takes a `col`-phase expression, so an aggregate inside it is
        // refused where it is written rather than later as a sort-key complaint.
        assert!(
            e.contains("plain column")
                || e.contains("aggregates cannot nest")
                || e.contains("windows cannot nest")
                || e.contains("cannot filter on an aggregate"),
            "{src}: {e}"
        );
    }
    // A window function is a key's other disqualification: its result is only
    // readable in a later stage, so a key in the same one cannot name it.
    let e = err(
        "q = users & select { rn = rowNumber { order = [asc .age] }, r = rank { order = [asc (rowNumber { order = [asc .id] })] } }\n",
        "q",
    );
    assert!(e.contains("plain column") || e.contains("window"), "{e}");
    assert_eq!(
        ty("q = users & order [asc .age, desc .name]\n", "q"),
        "query { id = int, name = string, age = int, active = bool }"
    );
}

/// An expression that reads no row is a value.
///
/// The date family returns row expressions — `year : expr ?g ?r int` — because the
/// same call reads a column (`year .d`) and a constant (`year currentDate`).
/// One signature covers both: a column reference puts the column into the
/// expression's row, and a call built from constants leaves that row ?a
/// variable, so the value position can read it as the scalar it is. Before
/// this, a second `date -> int` overload was needed beside the row one, and the
/// two tied whenever a column's type was not yet known.
#[test]
fn a_date_function_over_constants_is_a_value() {
    // Values: nothing in them reads a row.
    assert_eq!(ty("y : int = yearOfDate currentDate\n", "y"), "int");
    assert_eq!(ty("m : int = monthOfYear currentTimestamp\n", "m"), "int");
    assert_eq!(
        ty("start : date = truncYear currentDate\n", "start"),
        "date"
    );
    assert_eq!(
        ty("later : date = addDays 3 currentDate\n", "later"),
        "date"
    );
    assert_eq!(ty("n : int = toInt 3.7\n", "n"), "int");
    assert_eq!(ty("f : float = toFloat 3\n", "f"), "float");
    // The same names still read columns, and `.d` is typed by the row it is
    // read from: `d` is a `date`, and the result follows.
    assert_eq!(
        ty(
            "t : query { d = date, ts = timestamp } = table \"s\" \"t\"\n\
             q = t & select { a = truncYear .d, b = yearOfDate .d, c = yearOfDate .ts }\n",
            "q"
        ),
        "query { a = date, b = int, c = int }"
    );
    // A column reference is *not* row-free, so it cannot be read as a value —
    // which is what keeps `x : int = .a` an error.
    assert!(
        err("x : int = .a\n", "x").contains("type mismatch"),
        "a column reference is not a value"
    );
    // Nor is an aggregate: its phase says it is a row computation.
    assert!(err("n : int = count\n", "n").contains("type mismatch"));
    assert!(err("n : int = sum .a\n", "n").contains("type mismatch"));
}

/// `list` is a value type, so a column can hold one.
///
/// It comes from an aggregate (`arrayAgg`), from a literal, and it composes
/// with `<>` — the same combining operator the strings use, which is what
/// "one operation on one type" means when the type is a list.
#[test]
fn a_list_is_a_column_type() {
    let src = "t : query { id = int, n = int } = table \"s\" \"t\"\n";
    assert_eq!(
        ty(
            &format!("{src}a = t & agg {{ k = group .id, xs = arrayAgg .n }}\n"),
            "a"
        ),
        "query { k = int, xs = list int }"
    );
    assert_eq!(
        ty(&format!("{src}b = t & select {{ xs = [1, 2, 3] }}\n"), "b"),
        "query { xs = list int }"
    );
    assert_eq!(
        ty(
            &format!(
                "{src}c = t & agg {{ k = group .id, xs = arrayAgg .n }} \
                 & select {{ k = .k, twice = .xs <> .xs }}\n"
            ),
            "c"
        ),
        "query { k = int, twice = list int }"
    );
    // A list of the wrong element type is still a type error, and a list cannot
    // be compared with a scalar.
    assert!(
        err(&format!("{src}d = t & select {{ xs = [1, \"a\"] }}\n"), "d").contains("type mismatch")
    );
    assert!(err(
        &format!("{src}e = t & select {{ xs = [1, 2] <> .n }}\n"),
        "e"
    )
    .contains("type mismatch"));
}

/// `{ a = e1; b = e2; body }` binds every name, each seeing the ones above it.
///
/// One `BlockExpr` node holds the flat list rather than nesting, so `fmt` prints
/// the chain the way it was written. The desugaring folds from the right, which
/// is what makes `b`'s value able to read `a`.
#[test]
fn a_block_can_bind_several_names() {
    // One binding still works, and the row flows through it.
    assert_eq!(
        ty(
            "t : query { a = int } = table \"s\" \"t\"\n\
             q = { s1 = t & select { y = .a + 1 }; s1 & select { z = .y * 2 } }\n",
            "q"
        ),
        "query { z = int }"
    );
    // Two bindings, the second reading the first.
    assert_eq!(
        ty(
            "t : query { a = int } = table \"s\" \"t\"\n\
             q = { s1 = t & select { y = .a + 1 }; s2 = s1 & select { z = .y * 2 }; s2 & select { .z } }\n",
            "q"
        ),
        "query { z = int }"
    );
    // Three, each reading the one above.
    assert_eq!(
        ty(
            "t : query { a = int } = table \"s\" \"t\"\n\
             q = { s1 = t & select { y = .a + 1 }; s2 = s1 & select { z = .y * 2 }; s3 = s2 & where (.z > 0); s3 & select { .z } }\n",
            "q"
        ),
        "query { z = int }"
    );
}

/// `??` marks a **row**, so it is refused where a value type belongs.
///
/// `??a` is not a more polymorphic `?a`: it says "each use instantiates its own
/// *row*", at rank 2 (`EFFECT-SYSTEM.md` §7.4–7.5). At kind `Type` there is no
/// row to instantiate, so the marker has no meaning. It used to be accepted
/// there, building a `Ty::Poly` whose kind is `Row` and then unifying it against
/// a value type — which surfaced much later, as "`??a` cannot unify", at a use
/// site rather than at the declaration. A marker quantifies an **index**, which is
/// a row or a phase, so the message names both.
#[test]
fn a_double_question_variable_belongs_where_a_row_does() {
    // A value position is refused, and the message says which sigil to use.
    let e = ty_err("apply2 = (f : ??a -> ??a) => x => f x\n", "apply2")
        .expect("`??a` at kind `Type` must be refused");
    assert!(e.contains("per-use index"), "{e}");
    assert!(e.contains("`?a`"), "{e}");
    // The row slots of `expr` and `query` still accept it.
    assert_eq!(
        ty(
            "u : query { pt_dt = date } = table \"s\" \"u\"\n\
             f = (p : expr col ??r date) => u & where (.pt_dt == p)\n",
            "f"
        ),
        "expr col ??r date -> query { pt_dt = date }"
    );
    // And the *value* slot of the same `expr` refuses it: the two slots share a
    // syntax, which is why the check is told which position it is in rather than
    // reading the text.
    let e = ty_err("f = (p : expr ?g ?r ??a) => p\n", "f")
        .expect("the value slot of `expr` is not an index position");
    assert!(e.contains("per-use index"), "{e}");
}

/// An infinite type says what the program did, not what the unifier computed.
///
/// `f = g => g g` and `both = k => a => (k a) & (k a)` are both genuinely
/// untypeable — the second because `&`'s second operand must be a *function*, so
/// `k a` is asked to be a value and a function of that value at once. The old
/// message showed the equation (`a type would contain itself (?a -> ?b)`) naming a
/// variable that appears nowhere in the source, so a reader could not tell which
/// of their subexpressions was self-referential.
#[test]
fn an_infinite_type_names_what_the_reader_did() {
    let e = ty_err("f = g => g g\n", "f").expect("self application has no type");
    assert!(e.contains("has no type"), "{e}");
    assert!(e.contains("g g"), "the message quotes the shape: {e}");
    // The other shape: `&`'s second operand has to be a function.
    let e = ty_err("both = k => a => (k a) & (k a)\n", "both")
        .expect("`k a` cannot be both a value and a function");
    assert!(e.contains("`x & f`"), "the message names `&`: {e}");
    // And the boundary: the same double application is fine when it is a
    // round-trip through one type rather than an occurrence.
    assert_eq!(ty("f = k => a => k (k a)\n", "f"), "(?a -> ?a) -> ?a -> ?a");
}

/// Two `??` markers are never the same row, and the message must say so.
///
/// `??r` is a marker — "each use gets its own row" — not a variable with an
/// identity, so two occurrences cannot unify even when they are spelled
/// identically. Printing both sides showed `expected ??r, found ??r`, which
/// describes a type failing to equal itself. The message is
/// `EFFECT-SYSTEM.md` §7.4's one remaining requirement on the implementation.
#[test]
fn two_double_question_rows_are_not_the_same_row() {
    let e = ty_err("f : expr ?g ??r date -> expr ?g ??r date = x => x\n", "f")
        .expect("`??r` in the result position cannot be satisfied");
    assert!(e.contains("written twice"), "{e}");
    assert!(e.contains("each use gets its own row"), "{e}");
    // Written with two names, the message names both rather than one of them.
    let e = ty_err("f : expr ?g ??a date -> expr ?g ??b date = x => x\n", "f")
        .expect("two different `??` markers are still not a match");
    assert!(e.contains("`??a`") && e.contains("`??b`"), "{e}");
    // The advice must be actionable: `?r` is the spelling that does mean one row.
    assert!(e.contains("`?r`"), "{e}");
}

/// `??r` is a row-polymorphic variable: each use gets its own row.
///
/// `?r` is one row, shared by every use of the value it types, so a helper taking a
/// date could not be used on both sides of a join — the two sides are different
/// rows, and unifying them reported a column of the *other* operand:
///
/// ```text
/// nat = p => (x & where (.pt_dt == p)) & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)
/// # error: no column `amt`; available: id, pt_dt, name
/// ```
///
/// Annotating the parameter `??r` says the opposite: freshen at each mention, so
/// the uses never meet. This is the local polymorphism a *value* parameter needs;
/// the parameter itself stays monomorphic, which is why
/// `x => { a = x ++ "!"; b = x + 1 }` is still rejected (see
/// `scalar_type_errors`).
#[test]
fn a_polymorphic_row_parameter_is_fresh_at_each_use() {
    let tables = "x : query { id = int, pt_dt = string, amt = float } = table \"s\" \"x\"\n\
                  y : query { id = int, pt_dt = string, name = string } = table \"s\" \"y\"\n";
    // One use works with either annotation.
    assert_eq!(
        ty(
            &format!("{tables}q = (p : expr col ??r string) => x & where (.pt_dt == p)\n"),
            "q"
        ),
        // `??r` survives into the printed type: it is what parses back.
        "expr col ??r string -> query { id = int, pt_dt = string, amt = float }"
    );
    // Two uses on different rows: this is what `?r` could not express.
    assert_eq!(
        ty(
            &format!(
                "{tables}q = (p : expr col ??r string) =>\n\
                 \x20 (x & where (.pt_dt == p))\n\
                 \x20 & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)\n"
            ),
            "q"
        ),
        "expr col ??r string -> query { id = int, pt_dt = string, amt = float, \
         right_id = maybe int, right_pt_dt = maybe string, name = maybe string }"
    );
    // `?r` still means one shared row, so the same program without the extra `?`
    // is still the error it always was.
    assert!(
        ty_err(
            &format!(
                "{tables}q = (p : expr ?g ?r string) =>\n\
                 \x20 (x & where (.pt_dt == p))\n\
                 \x20 & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)\n"
            ),
            "q"
        )
        .is_some(),
        "`?r` must keep its single-row meaning"
    );
}

/// The two sigils are different variables, and both print back.
#[test]
fn the_row_sigils_are_distinct_and_round_trip() {
    // `??r` in the parameter, `?a` in the value: the printed type keeps both.
    assert_eq!(
        ty("f = (p : expr col ??r string) => p\n", "f"),
        "expr col ??r string -> expr col ?a string"
    );
    // A row variable of kind `Row` can stand where a row belongs.
    assert_eq!(
        ty(
            "t : query { a = int } = table \"s\" \"t\"\n\
             f = (p : expr col ??r string) => t & where (true)\n",
            "f"
        ),
        "expr col ??r string -> query { a = int }"
    );
}

/// A projection field that is a bare parameter keeps the stage in the type.
///
/// `step_expr_row` waits while a field is an unresolved variable, because a use
/// site can still resolve it. At the definition's own final solve there is
/// nothing left to wait for, and waiting anyway lost the whole stage:
///
/// ```text
/// n = p => q => q & select { v = p }
/// # printed: ?a -> query ?b -> query ?c
/// ```
///
/// The row, the value, and the connection between them were all absent from the
/// definition's type, so a signature could not be checked against it and every
/// reader saw an unconstrained function. The field is a stage field, and the one
/// thing the position says is that it is read over the stage's input row.
#[test]
fn a_bare_parameter_in_a_projection_field_keeps_the_stage_row() {
    assert_eq!(
        ty("n = p => q => q & select { v = p }\n", "n"),
        "expr win ?a ?b -> query ?a -> query { v = ?b }"
    );
    // The use site works with a value (lifted) and with a column, and the result
    // row says `v` is there.
    assert_eq!(
        ty(
            "q = (p => r => r & select { v = p }) \"x\" users & select { .v }\n",
            "q"
        ),
        "query { v = string }"
    );
    assert_eq!(
        ty(
            "q = (p => r => r & select { v = p }) .age users & select { .v }\n",
            "q"
        ),
        "query { v = int }"
    );
}

/// A definition's signature can describe a rank-2 parameter.
///
/// Until now only a lambda annotation could say `??r`: a signature and its body
/// were compared by coercing the inferred body type against the declared one, so
/// the body's parameter was a bare variable that its first use pinned to one
/// row, and the parameter types met as two markers. The arrow's *parameters* are
/// a binder position, so the two writings are alpha-equivalent and are allowed to
/// meet; a marker in a result position is still refused (see
/// `two_double_question_rows_are_not_the_same_row`).
#[test]
fn a_signature_can_describe_a_rank_two_parameter() {
    let src = "two : expr col ??r string -> query { id = int, name = string, age = int, \
               active = bool } = (p : expr col ??r string) => users & where (.name == p)\n";
    assert_eq!(
        ty(src, "two"),
        "expr col ??r string -> query { id = int, name = string, age = int, active = bool }"
    );
    // An alias of a rank-2 helper is the same promise, not two rows.
    assert_eq!(
        ty(
            &format!(
                "{src}alias : expr col ??r string -> query {{ id = int, name = string, \
                     age = int, active = bool }} = two\n"
            ),
            "alias"
        ),
        "expr col ??r string -> query { id = int, name = string, age = int, active = bool }"
    );
    // A bare parameter does not become rank-2 just because the signature says
    // so; the message names the annotation that joins the two.
    let e = ty_err(
        "two : expr col ??r string -> query { id = int, name = string, age = int, active = bool } \
         = p => users & where (.name == p)\n",
        "two",
    )
    .expect("a bare parameter is one row");
    assert!(e.contains("bare parameter"), "{e}");
    assert!(e.contains("(p : expr ?g ??r t)"), "{e}");
}

/// A rank-2 parameter used at two call sites is two mentions, not one marker.
///
/// `h = q => two q` infers `expr col ??r string -> …`: the only thing the body
/// does with `q` is pass it to a `??r` parameter, so `q` itself is rank-2. A
/// *second* use of `q` in the same body must be a second mention of that
/// parameter. `freshen_poly` matched the unbound variable instead of the type
/// it was bound to, so the second use met the first marker and failed with
/// "`??r` (written twice) cannot unify" — an error about text the reader never
/// wrote. Joining two applications of one parameter is the shape the port hit.
#[test]
fn a_parameter_used_at_two_rank_two_arguments_is_freshened_each_time() {
    let src = "two = (p : expr col ??r string) => users & where (.name == p)\n\
               w = q => (two q) & leftJoin (two q) (.<id == .>id)\n";
    assert_eq!(
        ty(src, "w"),
        "expr col ??r string -> query { id = int, name = string, age = int, active = bool, \
         right_id = maybe int, right_name = maybe string, right_age = maybe int, \
         right_active = maybe bool }"
    );
    // The same through two different helpers, so the fix is not "the same scheme
    // twice": each mention of `q` gets its own row independently.
    assert_eq!(
        ty(
            "a = (p : expr col ??r string) => users & where (.name == p)\n\
             b = (p : expr col ??r string) => users & where (.name ++ \"!\" == p)\n\
             w = q => (a q) & leftJoin (b q) (.<id == .>id)\n",
            "w"
        ),
        "expr col ??r string -> query { id = int, name = string, age = int, active = bool, \
         right_id = maybe int, right_name = maybe string, right_age = maybe int, \
         right_active = maybe bool }"
    );
}

/// A `??g` argument's failure talks about phases, not rows.
///
/// The marker carries its kind, but both `step_field` and `mismatch` printed the
/// `??r` sentence whatever it was. A column read then failed as "a column
/// expression cannot have phase ??g" — a sentence about a binding the reader
/// never wrote — and the advice named `?r` for an `??g` parameter.
#[test]
fn a_double_question_phase_argument_is_explained_as_a_phase() {
    let e = ty_err(
        "h = (p : expr ??g ?r int) => p\n\
         bad = users & select { v = h .age }\n",
        "bad",
    )
    .expect("a column is not phase-free");
    assert!(e.contains("phase"), "{e}");
    assert!(
        !e.contains("reads a row"),
        "phase rule described as a row: {e}"
    );
    assert!(
        e.contains("`?g`"),
        "the advice names the one-index sigil: {e}"
    );
    // A literal is phase-free and still accepted.
    assert_eq!(
        ty(
            "h = (p : expr ??g ?r int) => p\n\
             ok = users & select { v = h 1 }\n",
            "ok"
        ),
        "query { v = int }"
    );
}

/// A universal phase the body specialises says which edits are possible.
///
/// `?g` in a *definition's* signature is universal: the definition promises to
/// accept an expression at any phase. A body that wraps a stage can only work at
/// that stage's phase, so the promise is stronger than the body. The equation was
/// reported as "expected col, found ?g", which names neither the cause nor the
/// fix.
#[test]
fn a_signature_phase_the_body_specialises_names_the_edits() {
    let e = ty_err(
        "byId : expr ?g ?r int -> query ?r -> query ?r = i => q => where (.id == i) q\n",
        "byId",
    )
    .expect("a `where` fixes the phase to `col`");
    assert!(e.contains("universal phase"), "{e}");
    assert!(
        e.contains("`col`"),
        "the edit is the phase the stage needs: {e}"
    );
    assert!(
        e.contains("lambda") || e.contains("(p : expr ?g ?r t)"),
        "{e}"
    );
    // The same helper with the phase the body needs is accepted. The row has to
    // name the column it reads, which is the second half of the same lesson:
    // `query ?r` says nothing about the fields, so `.id` cannot be found in it.
    assert_eq!(
        ty(
            "byId : expr col { id = int | ?r } int -> query { id = int | ?r } \
             -> query { id = int | ?r } = i => q => where (.id == i) q\n",
            "byId"
        ),
        "expr col { id = int | ?r } int -> query { id = int | ?r } -> query { id = int | ?r }"
    );
}

/// A parameter reused at a second row is named in a *row* error too.
///
/// `step_field` already appended the annotation advice when the failing column
/// read was the parameter's second use. When the two uses are on different
/// tables, the failure is a row equation instead (`users`'s row against
/// `orders`'s), and the bare "no column `name`; available …" names a column of a
/// table the reader never mentioned. The parameter is what both uses share.
#[test]
fn a_reused_parameter_is_named_in_a_row_mismatch() {
    let e = ty_err(
        "f = pd => (users & where (.name == pd)) & leftJoin (orders & where (.status == pd)) \
         (.<id == .>id)\n",
        "f",
    )
    .expect("one row cannot be two rows");
    assert!(e.contains("`pd`"), "{e}");
    assert!(e.contains("(pd : expr ?g ??r t)"), "{e}");
}

/// `ifThenElse` accepts nullable branches, exactly as `case` does.
///
/// Its signature says `expr ?g ?r ?a -> expr ?g ?r ?a -> expr ?g ?r ?a`, and `?a` there is a
/// **value** type, which is never `maybe` — so `ifThenElse p (just x) nothing` was
/// rejected while the same program written as
/// `case { p -> just x; true -> nothing }` was accepted. `case` has no such limit:
/// its arms are checked against a result type that may be `maybe`.
///
/// That made the two spellings of one conditional disagree, and the disagreement
/// surfaced as `expected a non-null value, found a maybe` pointing at a branch that
/// was written correctly.
#[test]
fn a_conditional_may_have_nullable_branches() {
    // The rejected case: a nullable branch.
    assert_eq!(
        ty(
            "q = users & select { n = ifThenElse true (just 1) nothing }\n",
            "q"
        ),
        "query { n = maybe int }"
    );
    // Both branches nullable.
    assert_eq!(
        ty(
            "q = users & select { n = ifThenElse true (just 1) (just 2) }\n",
            "q"
        ),
        "query { n = maybe int }"
    );
    // The non-null form is unchanged, and still non-null.
    assert_eq!(
        ty("q = users & select { n = ifThenElse true 1 0 }\n", "q"),
        "query { n = int }"
    );
    // `caseWhen` is the same function under another name, so it follows.
    assert_eq!(
        ty(
            "q = users & select { n = caseWhen true (just 1) nothing }\n",
            "q"
        ),
        "query { n = maybe int }"
    );
    // And `case` keeps agreeing with both.
    assert_eq!(
        ty(
            "q = users & select { n = case { true -> just 1; true -> nothing } }\n",
            "q"
        ),
        "query { n = maybe int }"
    );
}

#[test]
fn mapped_records_infer_the_least_common_phase_independently_of_stages() {
    // A type-level observer: expose the shared index in the result, unlike
    // select, whose query result intentionally forgets it. Never lower the SQL stub.
    let src = r#"
observe : row (mapValue (expr ?g ?r) ?s) -> expr ?g ?r int = sql "$1"
via = f => observe f
plain = via { x = upper .name }
mixed = via { x = upper .name, n = rowNumber {} }
reverse = via { n = rowNumber {}, x = upper .name }
constants = via { x = 1, y = "hi" }
aggregate = via { x = count, y = 1 }
empty = via {}
withArgument = x => via { n = x + .a }
withWindow = withArgument (rowNumber {})
first : row (mapValue (expr ?g ?r) { x = int }) -> expr ?g ?r int = f => f.x
one = first { x = .a }
clash = via { x = count, y = upper .name }
"#;
    let got: HashMap<_, _> = types(src).into_iter().collect();
    for (name, expected) in [
        ("withWindow", "expr win { a = int | ?a } int"),
        ("one", "expr col { a = int | ?a } int"),
        ("plain", "expr col { name = string | ?a } int"),
        ("mixed", "expr win { name = string | ?a } int"),
        ("reverse", "expr win { name = string | ?a } int"),
        ("constants", "expr const ?a int"),
        ("aggregate", "expr agg ?a int"),
        ("empty", "expr const ?a int"),
    ] {
        assert_eq!(got[name].as_deref(), Ok(expected), "{name}");
    }
    assert!(got["clash"].as_ref().unwrap_err().contains("ungrouped"));
}

#[test]
fn mapping_expr_preserves_record_structure_and_does_not_mean_expr_of_record() {
    let src = r#"
p : row (mapValue (expr col { id = int }) { b = string, a = int }) = { b = "s", a = .id }
expanded : row { b = expr col { id = int } string, a = expr col { id = int } int } = p
read = expanded.b
empty : row (mapValue (expr col {}) {}) = {}
q = users & select empty
wrong : expr col { id = int } (row { b = string, a = int }) = p
"#;
    let got: HashMap<_, _> = types(src).into_iter().collect();
    assert_eq!(got["p"], got["expanded"]);
    assert_eq!(
        got["p"].as_deref(),
        Ok("row { b = expr col { id = int } string, a = expr col { id = int } int }")
    );
    assert_eq!(got["read"].as_deref(), Ok("expr col { id = int } string"));
    assert_eq!(got["empty"].as_deref(), Ok("row {}"));
    assert!(got["q"]
        .as_ref()
        .unwrap_err()
        .contains("at least one field"));
    assert!(got["wrong"].is_err());
}

#[test]
fn a_stage_cannot_claim_to_accept_every_phase() {
    for body in ["select", "primitive \"__select\""] {
        let src = format!("p : row (mapValue (expr ?g ?r) ?s) -> query ?r -> query ?s = {body}\n");
        assert!(err(&src, "p").contains("does not match its signature"));
    }
    for (src, why) in [
        ("p : expr col ?r -> int = x => 1\n", "type argument"),
        (
            "p : fields col ?r ?s -> int = x => 1\n",
            "unknown type constructor",
        ),
        (
            "p : row (mapValue typo ?s) -> int = x => 1\n",
            "unknown value mapper",
        ),
    ] {
        assert!(err(src, "p").contains(why), "{src}");
    }
}

#[test]
fn structural_projection_from_an_open_expression_map_requires_the_label() {
    let src = r#"
get : row (mapValue (expr ?g ?r) { x = int | ?s }) -> expr ?g ?r int = rec => rec.x
v = get { x = 1, y = upper .name }
wrong : row (mapValue (expr ?g ?r) { x = int | ?s }) -> string = rec => rec.x
absent : row (mapValue (expr ?g ?r) ?s) -> expr ?g ?r int = rec => rec.x
"#;
    let got: HashMap<_, _> = types(src).into_iter().collect();
    assert_eq!(
        got["v"].as_deref(),
        Ok("expr col { name = string | ?a } int")
    );
    assert!(got["wrong"]
        .as_ref()
        .unwrap_err()
        .contains("expected string"));
    assert!(got["absent"]
        .as_ref()
        .unwrap_err()
        .contains("no column `x`"));
}

#[test]
fn a_value_mapper_is_a_constructor_missing_its_final_value() {
    let got: HashMap<_, _> = types(
        r#"
wrapped : row (mapValue list { a = int, b = string }) = { a = [1], b = ["ok"] }
read : row (mapValue maybe { id = int | ?s }) -> maybe int = f => f.id
lists : row (mapValue list ?s) -> query ?s = sql "$1"
values = lists wrapped
wrong = lists { a = 1 }
wrongKind : row (mapValue query { x = int }) -> int = f => 1
"#,
    )
    .into_iter()
    .collect();
    assert_eq!(
        got["wrapped"].as_deref(),
        Ok("row { a = list int, b = list string }")
    );
    assert_eq!(
        got["values"].as_deref(),
        Ok("query { a = int, b = string }")
    );
    assert!(got["read"].is_ok(), "{:?}", got["read"]);
    assert!(got["wrong"].is_err());
    assert!(got["wrongKind"].is_err());
}

#[test]
fn mapped_record_subsumption_does_not_widen_a_stage_contract() {
    let got: HashMap<_, _> = types(
        r#"
cols : row (mapValue (expr col ?r) ?s) -> query ?r -> query ?s = select
project : row (mapValue (expr col ?r) ?s) -> query ?r -> query ?s = f => select f
q = users & project { v = .id }
polyResult : row (mapValue (expr const ?r) ?s) -> row (mapValue (expr ?g ?r) ?s) = x => x
tooWide : row (mapValue (expr win ?r) ?s) -> query ?r -> query ?s = cols
bad = users & cols { n = rowNumber {} }
"#,
    )
    .into_iter()
    .collect();
    assert_eq!(got["q"].as_deref(), Ok("query { v = int }"));
    assert!(got["cols"].is_ok(), "{:?}", got["cols"]);
    assert!(got["polyResult"].is_ok(), "{:?}", got["polyResult"]);
    assert!(got["tooWide"].is_err());
    assert!(got["bad"].is_err());
}

/// `values` infers its row from the records, and every record must agree.
///
/// The output row is the records' own row, which is what lets a values table be
/// used with no annotation. The empty list is the exception: it has no row of
/// its own, so the annotation says the columns.
#[test]
fn values_infers_its_row_from_the_records() {
    let got: HashMap<_, _> = types(
        r#"
v = values [{ id = 1, name = "a" }, { id = 2, name = "b" }]
empty : query { id = int, note = maybe string } = values []
nullable = values [{ n = nothing }, { n = just 1 }]
"#,
    )
    .into_iter()
    .collect();
    assert_eq!(got["v"].as_deref(), Ok("query { id = int, name = string }"));
    assert_eq!(
        got["empty"].as_deref(),
        Ok("query { id = int, note = maybe string }")
    );
    assert_eq!(got["nullable"].as_deref(), Ok("query { n = maybe int }"));
    assert!(err(
        r#"bad : query { id = int, name = string } =
                 values [{ id = 1, name = "a" }, { id = 2, label = "b" }]
"#,
        "bad"
    )
    .contains("no column `label`"));
}

/// A misnamed column in a wide warehouse row names the nearest columns, not all
/// of them.
///
/// The directory this language is used against has tables of two hundred
/// columns, and the old diagnostic answered a typo with every column in the row.
/// That is two hundred names in the compiler's answer and in every repair turn
/// of a code-generating loop, while the correction is almost always one of the
/// nearest few. The row is still reported as wide, so the reader knows the list
/// was truncated rather than that the row is small.
#[test]
fn a_wide_row_lists_the_nearest_columns_not_all_of_them() {
    let fields: Vec<String> = (0..40).map(|i| format!("col_{i:02} = int")).collect();
    let src = format!(
        "wide : query {{ {} }} = table \"s\" \"wide\"\nq = wide & select {{ z = .col_00x }}\n",
        fields.join(", ")
    );
    let msg = err(&src, "q");
    assert!(msg.contains("this row has 40 columns"), "{msg}");
    assert!(msg.contains("closest: "), "{msg}");
    assert!(msg.contains("col_00"), "{msg}");
    assert!(
        !msg.contains("available: "),
        "a wide row must not list every column: {msg}"
    );

    // A hand-written record stays fully listed: it is short enough to read and
    // the whole set is often what the author needs to see.
    let msg = err(
        "q : query { id = int, name = string, age = int, active = bool, oops = int } = users\n",
        "q",
    );
    assert!(msg.contains("available: id, name, age, active"), "{msg}");
}

/// The two checking paths that visit an expression exactly once — an ascription
/// wrapper and a string literal in a `symbol`/label position — still record the
/// node's own type, so hover and span-keyed type queries can find it.
#[test]
fn ascribe_and_symbol_literal_nodes_record_their_types() {
    let ws = Workspace::from_source(&format!(
        "{TABLES}q = users & where (.id > (1 : int))\nr = users & omit \"name\"\n"
    ));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());
    let m = ws.root;
    let text = &ws.modules[m].text;
    let mut ascribe = None;
    let mut symbol = None;
    for d in &ws.modules[m].module.defs {
        for e in all_exprs(&d.body) {
            match &e.kind {
                cagara_syntax::ast::ExprKind::Ascribe { .. } => ascribe = Some(e.span),
                cagara_syntax::ast::ExprKind::Lit(cagara_syntax::ast::Lit::Str(s))
                    if s == "name"
                        && &text[e.span.start as usize..e.span.end as usize] == "\"name\"" =>
                {
                    symbol = Some(e.span);
                }
                _ => {}
            }
        }
    }
    let ascribe = ascribe.expect("ascription in fixture");
    let symbol = symbol.expect("symbol literal in fixture");
    let ascribe_node = tc.typed_node_at(m, ascribe).unwrap_or_else(|| {
        panic!(
            "ascription recorded no type: {:?}",
            &text[ascribe.start as usize..ascribe.end as usize]
        )
    });
    assert_eq!(
        ascribe_node.ty(),
        Some(ScalarType::Int),
        "ascription type: {:?}",
        ascribe_node.shown
    );
    let symbol_node = tc.typed_node_at(m, symbol).unwrap_or_else(|| {
        panic!(
            "symbol literal recorded no type: {:?}",
            &text[symbol.start as usize..symbol.end as usize]
        )
    });
    assert!(
        symbol_node.shown.contains("name"),
        "symbol literal shows its label: {:?}",
        symbol_node.shown
    );
}

/// Trial unification rolls back kind adoption as well as bindings. A candidate
/// that is only being tried must leave the target variable's kind where it was.
#[test]
fn a_trial_rollback_restores_kind_changes() {
    use super::ty::{Kind, Ty};
    let ws = Workspace::from_source("main = 1\n");
    let scope: HashMap<String, crate::workspace::Binding> = HashMap::new();
    let env = super::ModuleEnv {
        module: ws.root,
        scope: &scope,
        owns: HashMap::new(),
        schemes: HashMap::new(),
    };
    let input = ws.inputs[ws.root];
    let mut c = super::Checker::new(env, &ws.db, input, 0);
    let v = c.fresh_with(false, false, Kind::Type);
    let row = c.fresh_row();
    let (trail, nvars) = (c.trail.len(), c.vars.len());
    // Unifying a Type variable with a Row variable makes both adopt Row.
    assert!(c.unify(&Ty::Var(v), &row).is_ok());
    assert_eq!(c.vars[v as usize].kind, Kind::Row);
    c.rollback(trail, nvars);
    assert_eq!(
        c.vars[v as usize].kind,
        Kind::Type,
        "a trial leaked kind adoption"
    );
}

/// A warning produced while checking a forward-referenced definition is not
/// copied into the caller's report: the target's own `def_check` reports it
/// once, at the target's span and definition.
#[test]
fn forward_reference_warnings_are_not_duplicated_or_misattributed() {
    let ws = Workspace::from_source(&format!(
        "{TABLES}q = helper\nhelper = users & limit 5 & offset 2\n"
    ));
    assert!(ws.diags.is_empty(), "{:?}", ws.diags);
    let tc = check(&ws);
    assert!(tc.errors().is_empty(), "{:?}", tc.errors());
    let warnings = tc.warnings();
    assert_eq!(
        warnings.len(),
        1,
        "one warning, not a copy per reader: {warnings:?}"
    );
    assert_eq!(warnings[0].def, 3, "attributed to helper: {warnings:?}");
    assert_eq!(
        warnings[0].diag.line, 4,
        "helper's line, not q's: {:?}",
        warnings[0].diag
    );
    assert!(
        warnings[0].diag.message.contains("`limit` then `offset`"),
        "{:?}",
        warnings[0].diag
    );
}
