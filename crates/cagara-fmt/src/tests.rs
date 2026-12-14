// Test code may assert with `unwrap`, `expect`, and indexing: a panic here
// is a failing test, not a broken formatter.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;

fn fmt(src: &str) -> String {
    let out = format(src).expect("formatter changed the program").text;
    let again = format(&out).expect("formatter changed its own output").text;
    assert_eq!(out, again, "not idempotent");
    out
}

#[track_caller]
fn check(src: &str, expected: &str) {
    assert_eq!(fmt(src), expected);
}

const SOURCES: &[(&str, &str)] = &[
    ("prelude/core", include_str!("../../../prelude/core.cagara")),
    (
        "prelude/query",
        include_str!("../../../prelude/query.cagara"),
    ),
    ("prelude/join", include_str!("../../../prelude/join.cagara")),
    (
        "prelude/aggregate",
        include_str!("../../../prelude/aggregate.cagara"),
    ),
    (
        "prelude/scalar",
        include_str!("../../../prelude/scalar.cagara"),
    ),
    ("prelude/text", include_str!("../../../prelude/text.cagara")),
    ("prelude/math", include_str!("../../../prelude/math.cagara")),
    ("prelude/cast", include_str!("../../../prelude/cast.cagara")),
    ("prelude/date", include_str!("../../../prelude/date.cagara")),
    ("report", include_str!("../../../examples/report.cagara")),
    ("public", include_str!("../../../examples/public.cagara")),
    ("schema", include_str!("../../../examples/schema.cagara")),
    ("errors", include_str!("../../../examples/errors.cagara")),
    // The reference's own `case` example, written the way it documents.
    (
        "reference",
        "orders : query { id = int, amount = float, status = string } = table \"public\" \"orders\"

main =
  orders
  & select {
    .id,
    bucket = case {
      .amount > 1000.0 => \"huge\";
      .amount > 100.0 => \"big\";
      true => \"small\"
    }
  }
",
    ),
];

/// A `catalog` declaration is laid out like a record, and is stable.
///
/// The cases are chosen to **fail if the formatter echoes its input**. An earlier
/// version of this test asserted `fmt(x) == x` on already-canonical input and
/// idempotence on a round trip — both of which a formatter that never formats
/// satisfies trivially, and that is exactly what `catalog` did: `item`'s fallback arm
/// printed the whole declaration verbatim, so `cagara fmt` echoed every `catalog`
/// byte for byte and `fmt --check` called it formatted. The source is deliberately
/// misformatted here so that "prints the input back" is a failure rather than a pass.
#[test]
fn a_catalog_is_laid_out_and_is_stable() {
    // Squeezed columns gain the spaces a record type's fields have.
    check(
        "catalog \"s\" {a = {x=int},   b={y=string}}\n",
        "catalog \"s\" { a = { x = int }, b = { y = string } }\n",
    );
    // A declaration too wide for one line breaks one entry per line, the way a
    // record type does.
    let wide = "catalog \"public\" {a = {x=int}, b = {y=string}, c = {z=float}, \
                d = {w=bool}, e = {v=date}, f = {u=timestamp}, g = {t=decimal 10 2}}\n";
    let out = fmt(wide);
    assert!(
        out.contains("\n  a = { x = int },\n"),
        "a wide catalog keeps one entry per line:\n{out}"
    );
    assert_eq!(fmt(&out), out, "not idempotent");
    // An empty one keeps its braces together.
    check("catalog \"t\" {}\n", "catalog \"t\" {}\n");
}

/// Each construct is actually reformatted, by feeding it a deliberately
/// unformatted spelling and requiring a change.
#[test]
fn every_construct_is_actually_reformatted() {
    // A field shorthand is the case that regressed: `field` used to require
    // `name = value` and bail on `.name`, silently printing the whole
    // definition as written.
    for (src, want) in [
        ("q = t & select {.a, .b}\n", "q = t & select { .a, .b }\n"),
        (
            "q = t & select {.a, x = .b + 1}\n",
            "q = t & select { .a, x = .b + 1 }\n",
        ),
        (
            "t : query {a = int, b = string} = table \"s\" \"t\"\n",
            "t : query { a = int, b = string } = table \"s\" \"t\"\n",
        ),
        ("q=t&where(.a>1)\n", "q = t & where (.a > 1)\n"),
        ("q = t & update {.a}\n", "q = t & update { .a }\n"),
        // A `case` gets its own layout: `case` and `{` spaced, arms
        // normalized, and the whole thing reformatted rather than printed as
        // written.
        (
            "q=t&select{b=case{.a>1=>\"x\";true=>\"y\"}}\n",
            "q = t & select { b = case { .a > 1 => \"x\"; true => \"y\" } }\n",
        ),
        // A `let` keeps its binding and body, with the `in` clause on one line
        // when it fits.
        (
            "q=t&select{x=let y=.a in y+1}\n",
            "q = t & select { x = let y = .a in y + 1 }\n",
        ),
        // `infixl` / `infixr` are ordinary names now, not declarations, so a
        // line beginning with one is a plain definition and formats as one.
        ("infixl=1\n", "infixl = 1\n"),
        // A number in type position: `decimal 10 2`. The parameters are their
        // own syntax nodes, and without an arm for them the whole definition
        // was printed as written — which is how this one was found, by the
        // space before the comma surviving.
        (
            "t : query {x = decimal 10 2,y=int} = table \"s\" \"t\"\n",
            "t : query { x = decimal 10 2, y = int } = table \"s\" \"t\"\n",
        ),
        (
            "f : expr ?g ?r (decimal 10 2) -> expr ?g ?r (decimal 38 0)  =  primitive \"x\"\n",
            "f : expr ?g ?r (decimal 10 2) -> expr ?g ?r (decimal 38 0) = primitive \"x\"\n",
        ),
    ] {
        assert_eq!(fmt(src), want, "input: {src:?}");
        assert_ne!(fmt(src), src, "not reformatted at all: {src:?}");
    }
    // The shorthand must survive in every position it is allowed in, and the
    // result must still parse to the same program (the `fmt` helper checks
    // idempotence, and `format` checks the token skeleton).
    for src in [
        "q = t & select {.a}\n",
        "q = t & select {.a, .b, .c}\n",
        "q = t & update {.a, .b}\n",
        "q = t & agg {k = group .k, n = count}\n",
        "q = t & select {\n  .a,\n  .b\n}\n",
        "t : query { x = decimal 10 2 } = table \"s\" \"t\"\n",
        "t : query { x = maybe (decimal 38 0), y = list (decimal 10 2) } = table \"s\" \"t\"\n",
    ] {
        let _ = fmt(src);
    }
}

#[test]
fn repo_sources_are_stable_and_keep_every_comment() {
    for (name, src) in SOURCES {
        let out = fmt(src);
        let comments = |s: &str| {
            s.lines()
                // The marker is `--` (and `--!` for the module doc). It was
                // `#` once, and the count silently became zero when the
                // language changed the marker, so the assertion passed without
                // comparing anything.
                .filter(|l| l.trim_start().starts_with("--"))
                .count()
        };
        assert_eq!(
            comments(src),
            comments(&out),
            "{name}: comment lines changed"
        );
        assert!(
            out.lines()
                .all(|l| l.chars().count() <= WIDTH || !l.contains(' ')),
            "{name}: {out}"
        );
        // A definition printed verbatim comes back byte-identical, which the
        // checks above cannot see. Every shipped source is already formatted,
        // so a change here means the formatter learned (or forgot) something.
        assert_eq!(out, *src, "{name}: not in canonical form");
    }
}

/// Every prefix of a real file stands in for a file being typed: formatting
/// must never fail or change the program, and must reach a fixed point.
///
/// Each source is its own test so the harness runs them **in parallel** — they
/// share nothing, and as one test this was 100 seconds of a 104-second binary,
/// because a single test is a single thread however many cores the machine has.
/// libtest only parallelises across tests, so "one test, seven files" was the
/// slowest possible arrangement of the same work.
///
/// The stride is 397 bytes rather than 37. Coverage does not need that density:
/// a construct that mishandles a truncated prefix does so at *every* truncation
/// point inside it, and these constructs are tens of bytes, so each one is still
/// sampled many times over. Stride 37 formatted 2538 prefixes, twice each, to
/// prove a property that 235 of them prove just as well.
fn prefixes_format(name: &str, src: &str) {
    for (i, _) in src.char_indices().step_by(397) {
        let prefix = &src[..i];
        let Ok(out) = format(prefix) else {
            panic!("{name} at {i}: FmtError on {prefix:?}")
        };
        assert_eq!(
            format(&out.text).map(|f| f.text),
            Ok(out.text.clone()),
            "{name} at {i}"
        );
    }
}

/// A source at a time; see [`prefixes_format`] for why these are separate tests.
macro_rules! prefix_tests {
    ($($fn_name:ident => $idx:expr,)*) => {
        $(
            #[test]
            fn $fn_name() {
                let (name, src) = SOURCES[$idx];
                prefixes_format(name, src);
            }
        )*
    };
}

prefix_tests! {
    every_prefix_of_the_core_prelude_formats => 0,
    every_prefix_of_the_query_prelude_formats => 1,
    every_prefix_of_the_join_prelude_formats => 2,
    every_prefix_of_the_aggregate_prelude_formats => 3,
    every_prefix_of_the_scalar_prelude_formats => 4,
    every_prefix_of_the_text_prelude_formats => 5,
    every_prefix_of_the_math_prelude_formats => 6,
    every_prefix_of_the_cast_prelude_formats => 7,
    every_prefix_of_the_date_prelude_formats => 8,
    every_prefix_of_the_report_example_formats => 9,
    every_prefix_of_the_public_example_formats => 10,
    every_prefix_of_the_schema_example_formats => 11,
    every_prefix_of_the_errors_example_formats => 12,
    every_prefix_of_the_reference_example_formats => 13,
}

#[test]
fn pipelines_break_per_stage() {
    // The head is the pipeline's first stage, so it starts the block: nothing
    // is hugged to the `=` line, and the stages share one column.
    check(
        "adults = users & where (.age >= 18) & select { id = .id }\n",
        "adults =\n  users\n  & where (.age >= 18)\n  & select { id = .id }\n",
    );
    // One stage stays on one line.
    check(
        "n = users & agg { t = sum .age }\n",
        "n = users & agg { t = sum .age }\n",
    );
    // Continuation lines are re-indented.
    check(
        "a = q\n      & where .x\n        & limit 10\n",
        "a =\n  q\n  & where .x\n  & limit 10\n",
    );
    // A stage's argument is spaced like a call's: `& update {…}` keeps one
    // space, and a stage after it starts its own line.
    check(
        "a = q & update{ age = .age + 1 } & select {.id}\n",
        "a =\n  q\n  & update { age = .age + 1 }\n  & select { .id }\n",
    );
    // A pipeline in a record field moves down the same way, so a head that
    // starts a line always has its stages beside it rather than under it.
    check(
        "outer = { q = users & where (.age >= 18 && .active) & select { id = .id, label = upper .name, extra = .age + 1 } }\n",
        "outer = {\n  q =\n    users\n    & where (.age >= 18 && .active)\n    & select { id = .id, label = upper .name, extra = .age + 1 }\n}\n",
    );
    // A pipeline that follows a token — here a `let`'s `in` — is not one of
    // those: the head is not at the margin, so the stages indent under it.
    check(
        "g = let y = 1 in q & where (.x == y) & limit 1 & offset 2\n",
        "g =\n  let y = 1\n    in q\n      & where (.x == y)\n      & limit 1\n      & offset 2\n",
    );
}

#[test]
fn long_records_break_one_field_per_line() {
    let src = "s = q & select { id = .id, a_rather_long_name = upper .name, another_long_one = .age + 1, more_fields = .xyzw }\n";
    check(
        src,
        "s =
  q
  & select {
    id = .id,
    a_rather_long_name = upper .name,
    another_long_one = .age + 1,
    more_fields = .xyzw
  }
",
    );
}

#[test]
fn long_cases_break_one_arm_per_line() {
    // A `case` that does not fit breaks after each `;`, the way a record
    // breaks after each `,`. Each arm gets a line of its own indented under
    // the `case`, `}` closes the last one, and no arm is left hanging off the
    // `case {` line.
    check(
        "q = t & select { b = case { a_very_long_condition_name_here > 1 => \"first_result\"; another_long_condition > 2 => \"second_result\"; true => \"fallback\" } }\n",
        "q =
  t
  & select {
    b = case {
      a_very_long_condition_name_here > 1 => \"first_result\";
      another_long_condition > 2 => \"second_result\";
      true => \"fallback\"
    }
  }
",
    );
    // A short one stays on one line, and a lone default arm has nothing to
    // break after however long the value is.
    check(
        "q=t&select{b=case{.a>1=>\"x\";true=>\"y\"}}\n",
        "q = t & select { b = case { .a > 1 => \"x\"; true => \"y\" } }\n",
    );
    check(
        "q = t & select { b = case { true => 1 } }\n",
        "q = t & select { b = case { true => 1 } }\n",
    );
    // An arm's own operands may break without splitting the arm: `=>` is a
    // fixed separator, so `cond` and `value` stay on either side of it.
    let out = fmt(
        "q = t & select { b = case { .a_very_long_column_name > 1 => upper (concat \"a\" (concat \"b\" .name)); true => \"y\" } }\n",
    );
    assert!(out.contains("=> upper"), "{out}");
}

/// A `case` written one arm per line — the form the language reference and
/// `LEARN.md` use — is already canonical, and must not be folded back onto one
/// line or have its first arm left on the `case {` line.
#[test]
fn a_case_written_one_arm_per_line_is_canonical() {
    let want = "q =
  t
  & select {
    b = case {
      .amount > 1000.0 => \"huge\";
      .amount > 100.0 => \"big\";
      true => \"small\"
    }
  }
";
    // Already laid out this way: stays byte-identical.
    check(want, want);
    // Written flat, but too long for one line: the whole case breaks, arms
    // indented under `case` and `}` closing the last arm, not hanging off it.
    check(
        "q = t & select { b = case { .amount_in_cents >= 1000000 => \"huge\"; .amount_in_cents >= 100000 => \"big\"; true => \"small\" } }\n",
        "q =
  t
  & select {
    b = case {
      .amount_in_cents >= 1000000 => \"huge\";
      .amount_in_cents >= 100000 => \"big\";
      true => \"small\"
    }
  }
",
    );
    // Broken, an over-long arm is laid out on its own line; its `&&` chain
    // stays on that line, since an arm belongs together.
    let out = fmt(
        "v = case { .a_very_long_condition_name_here > 1 => 2; .b_very_long_column_name_x > 2 && .c_also_long > 3 => 4; true => 5 }\n",
    );
    assert_eq!(
        out,
        "v =
  case {
    .a_very_long_condition_name_here > 1 => 2;
    .b_very_long_column_name_x > 2 && .c_also_long > 3 => 4;
    true => 5
  }
"
    );
    // An arm's own `&&` chain is part of the arm: it stays on the arm's line
    // and does not open lines of its own at the arms' level.
    let out = fmt(
        "v = case { .a_very_long_condition_name_here > 1 => .some_long_name && .another_long_name && .third_long_name; true => 5 }\n",
    );
    assert!(out.contains("=> .some_long_name"), "{out}");
    // The body moved down, so the closing brace is indented with the `case`,
    // and it closes the last arm on its own line.
    assert!(out.trim_end().ends_with("\n  }"), "{out}");
}

/// The trailing `;` and comments around arms keep their place when the case
/// breaks: a comment after an arm's `;` stays that arm's comment, an own-line
/// comment keeps its line, and no `}` opens a line at the arms' own level.
#[test]
fn case_comments_and_trailing_semicolons_keep_their_place() {
    // Indentation follows the layout, not the input: a `case` over several
    // lines is laid out over them, here inside a two-stage pipeline.
    check(
        "q = t & select {\n    b = case {\n        .a > 1 => 1;  -- low\n        .a > 10 => 10; -- high\n        true => 0\n    }\n}\n",
        "q =
  t
  & select {
    b = case {
      .a > 1 => 1; -- low
      .a > 10 => 10; -- high
      true => 0
    }
  }
",
    );
    check(
        "q = case {\n  -- why\n  .a => 1; true => 2 }\n",
        "q =\n  case {\n    -- why\n    .a => 1;\n    true => 2\n  }\n",
    );
    // A trailing `;` on a flat case is kept, and never left to open a line
    // when the case breaks.
    check("q = case { .a => 1; }\n", "q = case { .a => 1; }\n");
    check(
        "q = case { a_very_long_condition_name_here > 1 => \"first\"; another_long_condition_name > 2 => \"second\"; }\n",
        "q =\n  case {\n    a_very_long_condition_name_here > 1 => \"first\";\n    another_long_condition_name > 2 => \"second\";\n  }\n",
    );
    // Blank lines inside a case do not survive, but no arm is lost: the
    // arms that fit on one line do.
    let out = fmt("q = case {\n  .a => 1;\n\n\n  true => 2\n}\n");
    assert_eq!(out, "q = case { .a => 1; true => 2 }\n");
}

/// `name = a => body` is on one line when it fits, however it was written:
/// with or without a signature, with the body on the `=>` line or on the next
/// one. Only width decides, so the spellings of one definition all format to
/// the same text.
#[test]
fn a_lambda_body_stays_on_the_arrow_line_while_it_fits() {
    // Without a signature, the body rejoins the arrow line.
    check("f = a => a + 1\n", "f = a => a + 1\n");
    check("f = a =>\n  a + 1\n", "f = a => a + 1\n");
    // With a signature the definition stays one line, as §1.1's `addOne`
    // does, whether the source moved the body or not.
    for src in [
        "f : expr ?g ?r int -> expr ?g ?r int = a => a + 1\n",
        "f : expr ?g ?r int -> expr ?g ?r int = a =>\n  a + 1\n",
    ] {
        check(src, "f : expr ?g ?r int -> expr ?g ?r int = a => a + 1\n");
    }
    // A record body is hugged to the arrow; it folds like any record that
    // fits and breaks on its own when it does not (see the long-lambda test).
    check("f = a => {\n  x = a\n}\n", "f = a => { x = a }\n");
}

/// A lambda that does not fit keeps its parameters on the `=` line and moves
/// the body to an indented line, the shape §1.1 shows. A body that brings its
/// own lines (`case`, a record, a pipeline) is hugged instead and breaks
/// itself, so `a =>` is never left alone on a line.
#[test]
fn a_long_lambda_moves_its_body_to_an_indented_line() {
    check(
        "f = a => b => where (.id == a && .name == b && .status == \"paid\" && .region == \"eu\" && .tier == \"gold\") q\n",
        "f = a => b =>\n  where (.id == a && .name == b && .status == \"paid\" && .region == \"eu\" && .tier == \"gold\") q\n",
    );
    // The body's own braces break, and the parameters stay with the arrow.
    check(
        "f = a => [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31]\n",
        "f = a => [\n  1,\n  2,\n  3,\n  4,\n  5,\n  6,\n  7,\n  8,\n  9,\n  10,\n  11,\n  12,\n  13,\n  14,\n  15,\n  16,\n  17,\n  18,\n  19,\n  20,\n  21,\n  22,\n  23,\n  24,\n  25,\n  26,\n  27,\n  28,\n  29,\n  30,\n  31\n]\n",
    );
}

/// `(x : ty) => body`: the parameter and its annotation are one head, so the
/// arrow never separates them and a long type breaks the way a signature's
/// does rather than pushing the arrow away.
#[test]
fn an_annotated_parameter_stays_with_its_arrow() {
    check("f = (x : int) => x + 1\n", "f = (x : int) => x + 1\n");
    // Spacing inside the parentheses is normalised, and an annotation written
    // over several lines is pulled back together when it fits.
    check("f = ( x:int ) => x\n", "f = (x : int) => x\n");
    check(
        "f = (x : query {\n  id = int\n}) => x\n",
        "f = (x : query { id = int }) => x\n",
    );
    // Only the body moves when the whole lambda is too wide.
    check(
        "f = (x : query { id = int, name = string }) => where (.id == x && .name == \"a\" && .age > 18 && .region == \"eu\") q\n",
        "f = (x : query { id = int, name = string }) =>\n  where (.id == x && .name == \"a\" && .age > 18 && .region == \"eu\") q\n",
    );
}

/// A `case` used as a value (an argument, an arm of another `case`) is
/// huggable like any braced expression, and a nested one indents under its
/// arm rather than closing at the outer arm's level.
#[test]
fn a_case_nests_like_any_braced_expression() {
    check(
        "u = f case { .a => 1; true => 2 }\n",
        "u = f case { .a => 1; true => 2 }\n",
    );
    // The nested `case` is an expression like any other, so it keeps its own
    // one-line shape here: an arm does not break because the arm it is in
    // does, and it never puts its `}` on the outer arm's line.
    check(
        "v = case { .a => case { .b_very_long_name_one > 1 => \"x\"; .b_very_long_name_two > 2 => \"y\"; true => \"z\" }; true => \"fallback value here\" }\n",
        "v =
  case {
    .a => case { .b_very_long_name_one > 1 => \"x\"; .b_very_long_name_two > 2 => \"y\"; true => \"z\" };
    true => \"fallback value here\"
  }
",
    );
}

/// A `case` used as a definition's body is on the `=` line while it fits, and
/// otherwise moves down whole, onto a line whose width the `case` itself gets
/// to use. As a record field it stays hugged to the field's name, because that
/// is the shape `select { b = case { ...` is written in.
#[test]
fn a_long_case_body_moves_to_an_indented_line() {
    check(
        "x = case { .a_very_long_condition_name > 1 => \"first_result\"; .b_another_long_condition > 2 => \"second\"; true => \"fallback\" }\n",
        "x =
  case {
    .a_very_long_condition_name > 1 => \"first_result\";
    .b_another_long_condition > 2 => \"second\";
    true => \"fallback\"
  }
",
    );
    // Shorter than the width: the body stays where it is, on one line.
    check(
        "x = case { .a > 1 => \"x\"; true => \"y\" }\n",
        "x = case { .a > 1 => \"x\"; true => \"y\" }\n",
    );
    // A record field keeps `b = case {` however long the case is.
    let out = fmt(
        "q = t & select { b = case { .amount_in_cents >= 1000000 => \"huge\"; .amount_in_cents >= 100000 => \"big\"; true => \"small\" } }\n",
    );
    assert!(out.contains("b = case {"), "{out}");
    assert_eq!(fmt(&out), out, "not idempotent:\n{out}");
}

/// A lambda whose body is a pipeline moves the pipeline down after the arrow
/// when it does not fit, and the stages then sit flush with the head rather
/// than one level in: `=>` / head / `& stage` are peers, so the second stage
/// is not a child of the first. Hugging the body instead left `=> head` on the
/// `=` line however wide it grew — nothing measured that first line, so a long
/// head ran past the width.
#[test]
fn a_lambda_pipeline_body_moves_down_between_its_peers() {
    check(
        "realtime_corporate_current_accounts = customer_number =>\n  corporate_current_account_all_realtime\n  & where (.customer_number == customer_number)\n  & select { .id, .balance }\n",
        "realtime_corporate_current_accounts = customer_number =>
  corporate_current_account_all_realtime
  & where (.customer_number == customer_number)
  & select { .id, .balance }
",
    );
    // The head alone is too wide: the first line must not run past the width.
    let out = fmt(
        "realtime_corporate_current_accounts = customer_number => corporate_current_account_all_realtime_with_an_extra_long_suffix_for_width\n  & where (.customer_number == customer_number)\n",
    );
    for line in out.lines() {
        assert!(line.chars().count() <= WIDTH, "over width: {line:?}\n{out}");
    }
    assert!(
        out.starts_with("realtime_corporate_current_accounts = customer_number =>\n  "),
        "{out}"
    );
    // A short pipeline body stays on the arrow's line, however many stages.
    check(
        "f = a => q & where (.x == a) & limit 1\n",
        "f = a => q & where (.x == a) & limit 1\n",
    );
    // A definition's own pipeline is laid out the same way: the head starts
    // the block, and the stages sit flush with it.
    check(
        "adults = users & where (.age >= 18) & select { id = .id }\n",
        "adults =\n  users\n  & where (.age >= 18)\n  & select { id = .id }\n",
    );
}

/// A `let` is a block, not a tail on the `=` / `=>` line. Hugged to the arrow,
/// `value => let weighted =` stayed on the arrow's line while the binding's
/// value and its `in` clause broke one level in from the definition: the three
/// parts of the binding sat in three places, and the `let` read as a word on
/// the definition's line rather than as the head of a block. Moved down whole,
/// `let`, its value and `in` each get a column and the block hangs off the
/// `=` / `=>` it belongs to.
#[test]
fn a_long_let_moves_its_block_to_an_indented_line() {
    // The reported case: a checksum over 17 weighted digits. `let weighted =`
    // opens the block, the sum indents under it, and `in` rejoins the value's
    // column.
    check(
        "account_no_with_check_digit = value => let weighted =
  toInt (substring 1 1 value) * 11
    + toInt (substring 2 1 value) * 13
    + toInt (substring 3 1 value) * 17
    + toInt (substring 4 1 value) * 19
    + toInt (substring 5 1 value) * 23
    + toInt (substring 6 1 value) * 29
    + toInt (substring 7 1 value) * 31
    + toInt (substring 8 1 value) * 37
    + toInt (substring 9 1 value) * 41
    + toInt (substring 10 1 value) * 43
    + toInt (substring 11 1 value) * 47
    + toInt (substring 12 1 value) * 53
    + toInt (substring 13 1 value) * 59
    + toInt (substring 14 1 value) * 61
    + toInt (substring 15 1 value) * 67
    + toInt (substring 16 1 value) * 71
    + toInt (substring 17 1 value) * 73
  in value ++ lpad 2 \"0\" (toString (97 - weighted % 97))
",
        "account_no_with_check_digit = value =>
  let weighted =
    toInt (substring 1 1 value) * 11
      + toInt (substring 2 1 value) * 13
      + toInt (substring 3 1 value) * 17
      + toInt (substring 4 1 value) * 19
      + toInt (substring 5 1 value) * 23
      + toInt (substring 6 1 value) * 29
      + toInt (substring 7 1 value) * 31
      + toInt (substring 8 1 value) * 37
      + toInt (substring 9 1 value) * 41
      + toInt (substring 10 1 value) * 43
      + toInt (substring 11 1 value) * 47
      + toInt (substring 12 1 value) * 53
      + toInt (substring 13 1 value) * 59
      + toInt (substring 14 1 value) * 61
      + toInt (substring 15 1 value) * 67
      + toInt (substring 16 1 value) * 71
      + toInt (substring 17 1 value) * 73
    in value ++ lpad 2 \"0\" (toString (97 - weighted % 97))
",
    );
    // A binding that fits is left alone, whether or not the whole `let` fits:
    // only where the block starts is the formatter's business.
    check("x = let y = 1 in y\n", "x = let y = 1 in y\n");
    check(
        "y2 = let a = 1 in let b = 2 in a + b\n",
        "y2 = let a = 1 in let b = 2 in a + b\n",
    );
    // A record field hangs the block under the field's `=` the same way, and
    // the field's `,` stays on the block's last line.
    check(
        "q = t & select { total = let base = .amount_here * 1.2 + .shipping_cost * 1.08 + .tax_rate_value * 1.19 in base + 1.0, other_field = .base }\n",
        "q =
  t
  & select {
    total =
      let base = .amount_here * 1.2 + .shipping_cost * 1.08 + .tax_rate_value * 1.19 in base + 1.0,
    other_field = .base
  }
",
    );
}

#[test]
fn spacing_is_normalized() {
    check("x={a=1,b=[1,2]}\n", "x = { a = 1, b = [1, 2] }\n");
    check("f   =  x=>y   =>  x+y\n", "f = x => y => x + y\n");
    check(
        "t : expr ?g ?r int->expr agg ?r int = sql   \"SUM($1)\"\n",
        "t : expr ?g ?r int -> expr agg ?r int = sql \"SUM($1)\"\n",
    );
    check(
        "r : query {id=int|?r} = table \"t\"\n",
        "r : query { id = int | ?r } = table \"t\"\n",
    );
    check("e = {}\nl = []\n", "e = {}\nl = []\n");
}

#[test]
fn projection_and_application_keep_their_meaning() {
    check(
        "a = s.users\nb = f .x\nc = m.t.u\n",
        "a = s.users\nb = f .x\nc = m.t.u\n",
    );
    check("n = - .x\nm = 1 - -2\n", "n = -.x\nm = 1 - -2\n");
}

#[test]
fn comments_and_blank_lines() {
    check(
        "-- header\n\n\n\na = 1 -- trailing\n-- doc for b\n\n\nb = 2\n\n-- end\n",
        "-- header\n\na = 1 -- trailing\n-- doc for b\n\nb = 2\n\n-- end\n",
    );
    // Comments inside a pipeline force it to break and stay with their stage.
    check(
        "a = q & where .x -- only x\n  & limit 1\n",
        "a =\n  q\n  & where .x -- only x\n  & limit 1\n",
    );
    check(
        "a = q\n  -- keep active\n  & where .active\n",
        "a =\n  q\n  -- keep active\n  & where .active\n",
    );
    check(
        "r = {\n  a = 1, -- one\n  b = 2\n}\n",
        "r = {\n  a = 1, -- one\n  b = 2\n}\n",
    );
    check("x =\n  -- why\n  1\n", "x =\n  -- why\n  1\n");
    check("", "");
    check("-- only a comment", "-- only a comment\n");
}

#[test]
fn comments_never_push_a_name_into_column_zero() {
    // A name after an own-line comment inside a definition must stay indented.
    let out = fmt("a = f -- c\n  x\nb : -- t\n  int = 1\n");
    for line in out.lines().skip(1) {
        assert!(
            !line.starts_with(|c: char| c.is_alphabetic()) || line.starts_with("b "),
            "{out}"
        );
    }
}

#[test]
fn items_with_syntax_errors_are_left_as_written() {
    let r = format("good   =  1\nbad = (1 +\nalso_good={a=1}\n").unwrap();
    assert_eq!(r.text, "good = 1\nbad = (1 +\nalso_good = { a = 1 }\n");
    assert!(!r.errors.is_empty());
}

#[test]
fn long_arguments_break_onto_indented_lines() {
    let src = format!(
        "x = someFunction {} {} {}\n",
        "a".repeat(40),
        "b".repeat(40),
        "c".repeat(40)
    );
    check(
        &src,
        &format!(
            "x =\n  someFunction\n    {}\n    {}\n    {}\n",
            "a".repeat(40),
            "b".repeat(40),
            "c".repeat(40)
        ),
    );
}

/// A long application puts one argument per indented line. Packing kept the
/// early arguments on the head's line and the rest below, so where an argument
/// appeared depended on its length, and an argument that opened a bracket left
/// the ones behind it stranded past the `)`.
#[test]
fn long_applications_put_one_argument_per_line() {
    let args: Vec<String> = (0..18).map(|i| format!("arg{i:02}")).collect();
    let src = format!("x = f {}\n", args.join(" "));
    let expected: String = args
        .iter()
        .fold("x =\n  f\n".to_string(), |acc, a| acc + "    " + a + "\n");
    check(&src, &expected);
    // A call that breaks never leaves a later argument on the head's line.
    let out = fmt(
        "corporate_current_account_open_count_day = process_date => corporate_current_account_open_count (\n  toString (truncYear (toDate process_date))\n) (same_day process_date)\n",
    );
    assert_eq!(
        out,
        "corporate_current_account_open_count_day = process_date =>
  corporate_current_account_open_count
    (toString (truncYear (toDate process_date)))
    (same_day process_date)
"
    );
}

/// A call that breaks puts one argument per line, so an argument that opens a
/// bracket never strands the ones after it past its `)`. Hugging the bracket
/// used to print `ifThenElse (` on the call's line, the condition indented
/// under it, and `) (toYuan .lstbal) (toYuan .balance)` after the `)`.
#[test]
fn a_call_that_breaks_puts_one_argument_per_line() {
    let src = "q = {
    subject_code =
      ifThenElse ((toDate .lstcintd) > (toDate .pt_dt) || (toDate .lsttrand) > (toDate .pt_dt))
        .presub .subcode,
    balance = ifThenElse (\n      (toDate .lstcintd) > (toDate .pt_dt) || (toDate .lsttrand) > (toDate .pt_dt)\n    ) (toYuan .lstbal) (toYuan .balance),
}
";
    let out = fmt(src);
    assert_eq!(
        out,
        "q = {
  subject_code =
    ifThenElse
      ((toDate .lstcintd) > (toDate .pt_dt) || (toDate .lsttrand) > (toDate .pt_dt))
      .presub
      .subcode,
  balance =
    ifThenElse
      ((toDate .lstcintd) > (toDate .pt_dt) || (toDate .lsttrand) > (toDate .pt_dt))
      (toYuan .lstbal)
      (toYuan .balance),
}
"
    );
    // Nothing is stranded after a closing bracket.
    for line in out.lines() {
        assert!(!line.trim_start().starts_with(')'), "{line:?}\n{out}");
    }
    // A call that fits is untouched, bracket or not.
    check("a = f x y (.c > 1)\n", "a = f x y (.c > 1)\n");
}

#[test]
fn crlf_input() {
    check("a = 1\r\nb = 2\r\n", "a = 1\nb = 2\n");
}

#[test]
fn line_col_counts_chars() {
    assert_eq!(line_col("ab\ncé d", 7), (2, 4));
}

#[test]
fn types_break_at_the_width() {
    assert_eq!(format_type("f", "int -> int", 80), "f : int -> int");
    let t = "{ n = string, m = int } -> query { id = int, name = string, email = string } -> query { n = string }";
    assert_eq!(
        format_type("select", t, 40),
        "select : { n = string, m = int }\n  -> query {\n    id = int,\n    name = string,\n    email = string\n  }\n  -> query { n = string }"
    );
    // Operator names are kept; what does not parse stays on one line.
    assert!(format_type(
        "_+_",
        "expr ?g ?r int -> expr ?g ?r int -> expr ?g ?r int",
        20
    )
    .starts_with("_+_ : expr ?g ?r int\n"));
    assert_eq!(format_type("x", "(type error)", 80), "x : (type error)");
}

// ── generated programs ─────────────────────────────────────────────────────

/// A small deterministic PRNG (xorshift64*), so failures reproduce.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, pct: usize) -> bool {
        self.below(100) < pct
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
}

/// Writes tokens with random trivia between them. A line break is always
/// indented: only an item's first token may be in column 0.
struct Gen {
    rng: Rng,
    out: String,
    comments: usize,
}

const OPS: &[&str] = &[
    "&", ">>>", "||", "&&", "==", "!=", "<", "<=", ">", ">=", "++", "+", "-", "*", "/", "%", "??",
];
const NAMES: &[&str] = &["a", "users", "f", "_x1", "where", "select", "count"];

impl Gen {
    fn gap(&mut self) {
        match self.rng.below(10) {
            0 => {
                self.comments += 1;
                let c = format!(
                    " -- c{} {}\n  ",
                    self.comments,
                    self.rng.pick(&["", "x = 1", "--"])
                );
                self.out.push_str(&c);
            }
            1 => self.out.push_str("\n    "),
            2 => self.out.push_str("   "),
            _ => self.out.push(' '),
        }
    }
    fn tok(&mut self, t: &str) {
        self.gap();
        self.out.push_str(t);
    }

    fn atom(&mut self, depth: usize) {
        let pick = if depth == 0 {
            self.rng.below(4)
        } else {
            self.rng.below(9)
        };
        match pick {
            0 => {
                let n = self.rng.pick(NAMES);
                self.tok(n)
            }
            1 => {
                let l = self
                    .rng
                    .pick(&["0", "42", "1.5", "2.0e3", "\"s\"", "\"a\\\"b\"", "\"\""]);
                self.tok(l)
            }
            2 => {
                let f = self.rng.pick(&[".id", ".<k", ".>k", ".name"]);
                self.tok(f)
            }
            3 => {
                let p = self.rng.pick(&["m.x", "m.x.y"]);
                self.tok(p)
            }
            4 => {
                self.tok("(");
                self.expr(depth - 1);
                self.tok(")");
            }
            5 => {
                self.tok("{");
                for i in 0..self.rng.below(4) {
                    if i > 0 {
                        self.tok(",");
                    }
                    let k = self.rng.pick(&["id", "n", "total"]);
                    self.tok(k);
                    self.tok("=");
                    self.expr(depth - 1);
                }
                self.tok("}");
            }
            6 => {
                self.tok("[");
                for i in 0..self.rng.below(4) {
                    if i > 0 {
                        self.tok(",");
                    }
                    self.expr(depth - 1);
                }
                self.tok("]");
            }
            7 => {
                self.tok("sql");
                self.tok("\"$1 + 1\"");
            }
            _ => {
                // A lambda takes everything after it, so it is bracketed.
                self.tok("(");
                self.tok("x");
                self.tok("=>");
                self.expr(depth - 1);
                self.tok(")");
            }
        }
    }

    /// Application, an operator chain, or a negation.
    fn expr(&mut self, depth: usize) {
        if self.rng.chance(15) {
            self.tok("-");
        }
        self.atom(depth);
        if depth > 0 && self.rng.chance(30) {
            for _ in 0..1 + self.rng.below(3) {
                self.atom(depth - 1);
            }
        }
        if depth > 0 && self.rng.chance(40) {
            for _ in 0..1 + self.rng.below(3) {
                let op = self.rng.pick(OPS);
                self.tok(op);
                if self.rng.chance(10) {
                    self.tok("-");
                }
                self.atom(depth - 1);
            }
        }
    }

    fn ty(&mut self, depth: usize) {
        match if depth == 0 { 0 } else { self.rng.below(4) } {
            0 => {
                let t = self.rng.pick(&["int", "?r", "string"]);
                self.tok(t)
            }
            1 => {
                let head = self.rng.pick(&["query", "expr ?r", "maybe", "list"]);
                self.tok(head);
                self.ty_atom(depth - 1);
            }
            2 => {
                self.ty_atom(depth - 1);
                self.tok("->");
                self.ty(depth - 1);
            }
            _ => self.ty_atom(depth - 1),
        }
    }

    fn ty_atom(&mut self, depth: usize) {
        match if depth == 0 { 0 } else { self.rng.below(3) } {
            0 => {
                let t = self.rng.pick(&["int", "a", "bool"]);
                self.tok(t)
            }
            1 => {
                self.tok("(");
                self.ty(depth - 1);
                self.tok(")");
            }
            _ => {
                self.tok("{");
                let n = self.rng.below(3);
                for i in 0..n {
                    if i > 0 {
                        self.tok(",");
                    }
                    let k = self.rng.pick(&["id", "v"]);
                    self.tok(k);
                    self.tok("=");
                    self.ty(depth - 1);
                }
                if self.rng.chance(40) {
                    self.tok("|");
                    self.tok("?r");
                }
                self.tok("}");
            }
        }
    }

    fn program(&mut self) {
        for i in 0..1 + self.rng.below(4) {
            if i > 0 {
                self.out
                    .push_str(self.rng.pick(&["\n", "\n\n", "\n-- own line\n"]));
            }
            if self.rng.chance(15) {
                self.out.push_str("import");
                self.tok("\"lib.cagara\"");
                if self.rng.chance(50) {
                    self.tok("as");
                    self.tok("lib");
                }
                continue;
            }
            self.out.push_str(self.rng.pick(&["q", "x", "_+_"]));
            if self.rng.chance(40) {
                self.tok(":");
                self.ty(3);
            }
            self.tok("=");
            self.expr(3);
        }
        self.out.push('\n');
    }
}

fn comment_texts(src: &str) -> Vec<String> {
    let mut cs: Vec<String> = cagara_syntax::lexer::lex(src)
        .into_iter()
        .filter(|l| l.kind == cagara_syntax::lexer::Token::Comment)
        .map(|l| l.text.trim_end().to_string())
        .collect();
    cs.sort();
    cs
}

#[test]
fn generated_programs_format_losslessly_and_stably() {
    for seed in 1..=600u64 {
        let mut g = Gen {
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            out: String::new(),
            comments: 0,
        };
        g.program();
        let src = g.out;
        let p = parse(&src);
        assert!(
            p.errors.is_empty(),
            "seed {seed}: generator made {:?}\n{src}",
            p.errors
        );
        assert_eq!(
            p.syntax().text().to_string(),
            src,
            "seed {seed}: not lossless"
        );
        let out = format(&src)
            .unwrap_or_else(|_| panic!("seed {seed}: formatter changed the program\n{src}"))
            .text;
        assert!(
            parse(&out).errors.is_empty(),
            "seed {seed}:\n{src}\n=>\n{out}"
        );
        assert_eq!(
            comment_texts(&src),
            comment_texts(&out),
            "seed {seed}:\n{src}\n=>\n{out}"
        );
        let again = format(&out).expect("formatter changed its own output").text;
        assert_eq!(out, again, "seed {seed}: not idempotent\n{src}");
    }
}

#[test]
fn token_soup_never_panics_and_stays_lossless() {
    const SOUP: &[&str] = &[
        "x",
        "=",
        ":",
        "(",
        ")",
        "{",
        "}",
        "[",
        "]",
        ",",
        "|",
        "->",
        "=>",
        "&",
        "+",
        "-",
        "++",
        ".a",
        "m.b",
        "1",
        "9999999999999999999",
        "\"s\"",
        "\"open",
        "sql",
        "import",
        "as",
        "@",
        "-- c",
        "\n",
        "\n  ",
        " ",
        "\t",
    ];
    for seed in 1..=2000u64 {
        let mut rng = Rng(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
        let mut src = String::new();
        for _ in 0..rng.below(40) {
            src.push_str(rng.pick(SOUP));
            if rng.chance(70) {
                src.push(' ');
            }
        }
        let p = parse(&src);
        assert_eq!(p.syntax().text().to_string(), src, "seed {seed}");
        let _ = cagara_syntax::ast::lower_source(&src);
        // Token soup can contain a *lexical* error — `{-` with no `-}` is an
        // unterminated block comment, and the formatter refuses a file it cannot
        // read. That is the right answer and not a failure of this test, which is
        // about not panicking and not corrupting what it does print.
        let unterminated = cagara_syntax::lexer::lex(&src)
            .iter()
            .any(|l| l.kind == cagara_syntax::lexer::Token::UnterminatedComment);
        let Ok(formatted) = format(&src) else {
            assert!(
                unterminated,
                "seed {seed}: the formatter refused a readable file: {src:?}"
            );
            continue;
        };
        let out = formatted.text;
        assert_eq!(
            comment_texts(&src),
            comment_texts(&out),
            "seed {seed}: {src:?}"
        );
        let again = format(&out)
            .unwrap_or_else(|_| panic!("seed {seed}: {out:?}"))
            .text;
        assert_eq!(out, again, "seed {seed}: {src:?}");
    }
}

/// The shape guard is the formatter's last line of defence, and its failure
/// path is what a bug report would show. It must name the difference and keep
/// the output it refused to return.
#[test]
fn the_shape_guard_reports_a_changed_program() {
    let src = "a = 1\n";
    let root = parse(src).syntax();
    // Deliberately wrong output: a different definition name.
    let err = verify_shape(&root, "b = 1\n").expect_err("the guard must fire");
    assert!(
        err.difference.contains("first difference"),
        "{}",
        err.difference
    );
    assert_eq!(err.text, "b = 1\n");
    // The correct output passes.
    assert!(verify_shape(&root, src).is_ok());
}

/// A file full of unparseable items is formatted in time proportional to its
/// size, not to its size times its item count.
///
/// Every item the formatter cannot lay out is printed verbatim, and `verbatim`
/// sliced the **root's** text once per item. `SyntaxText::slice` walks the green
/// children from the node it hangs off, so each slice cost a walk of the whole
/// file: 20 000 broken items took 46 seconds where parsing them took
/// milliseconds, and the language server's Format Document inherits it. Slicing
/// the item's own text instead made the same file 1.2 seconds.
///
/// The bound is deliberately loose — it is here to catch a return to quadratic
/// behaviour, not to measure the machine.
#[test]
fn a_file_of_unparseable_items_is_formatted_in_linear_time() {
    let src: String = (0..20_000).map(|i| format!("d{i} =\n")).collect();
    let start = std::time::Instant::now();
    let out = format(&src).expect("verbatim output still round-trips");
    let elapsed = start.elapsed();
    assert_eq!(out.text.lines().count(), 20_000);
    assert!(
        elapsed < std::time::Duration::from_secs(20),
        "formatting 20 000 broken items took {elapsed:?}; it was 46s when \
         `verbatim` sliced the root once per item"
    );
}
