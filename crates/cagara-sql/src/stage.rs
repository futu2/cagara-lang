//! A mutable SELECT stage and IR-expression lowering. `sql` templates are
//! parsed by sqlglot with `$n` rewritten to placeholder columns, which are
//! then replaced by the (parenthesized) argument expressions.

use cagara_hir::ir::{self, Bound, Side};
use sqlglot_rust::ast::{
    BinaryOperator, Expr, FromClause, JoinClause, OrderByItem, QuoteStyle, SelectItem,
    SelectStatement, TableSource,
};
use std::cell::RefCell;

pub(crate) type Resolver<'a> = dyn Fn(Side, &str) -> Result<Expr, String> + 'a;

/// A mutable SELECT under construction.
///
/// The fields are crate-visible rather than public: `Lowerer` is the only thing
/// that builds one, and a caller outside the crate must not be able to leave a
/// stage in a state the lowering rules do not expect (an aggregate without
/// `has_agg`, a select list whose window flag was not set, …).
pub struct Stage {
    pub(crate) from: TableSource,
    pub(crate) joins: Vec<JoinClause>,
    pub(crate) wheres: Vec<Expr>,
    pub(crate) items: Vec<(String, Expr)>,
    pub(crate) group_by: Vec<Expr>,
    pub(crate) having: Option<Expr>,
    pub(crate) order_by: Vec<OrderByItem>,
    pub(crate) limit: Option<i64>,
    pub(crate) offset: Option<i64>,
    pub(crate) distinct: bool,
    /// A filter over this stage's window output, for a target that has
    /// `QUALIFY`. `None` everywhere else: the filter becomes a derived table
    /// instead, which is what every dialect can read.
    pub(crate) qualify: Option<Expr>,
    pub(crate) has_agg: bool,
    pub(crate) has_win: bool,
    /// This stage has a row-generating lateral view (`unnest` on Spark). A join
    /// cannot absorb it: the generator is a clause after the FROM items, and
    /// putting a later JOIN after it is not the grammar. `join_input` wraps it.
    pub(crate) has_generator: bool,
}

pub fn col(table: Option<&str>, name: &str) -> Expr {
    Expr::Column {
        table: table.map(str::to_string),
        name: name.to_string(),
        quote_style: ident_style(name),
        table_quote_style: QuoteStyle::None,
    }
}

/// Words that cannot be a bare identifier in some supported dialect. Quoting
/// one needlessly is harmless, so this errs on the side of too many.
const RESERVED: &[&str] = &[
    "add",
    "all",
    "alter",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "autoincrement",
    "authorization",
    "between",
    "binary",
    "both",
    "by",
    "case",
    "cast",
    "check",
    "collate",
    "collation",
    "column",
    "commit",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "cube",
    "current",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "database",
    "default",
    "deferrable",
    "delete",
    "desc",
    "describe",
    "distinct",
    "div",
    "do",
    "drop",
    "else",
    "end",
    "escape",
    "except",
    "exists",
    "false",
    "fetch",
    "filter",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "grant",
    "group",
    "grouping",
    "having",
    "if",
    "ilike",
    "in",
    "index",
    "initially",
    "inner",
    "insert",
    "intersect",
    "interval",
    "into",
    "is",
    "isnull",
    "join",
    "key",
    "keys",
    "lambda",
    "lateral",
    "leading",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "minus",
    "mod",
    "natural",
    "not",
    "nothing",
    "notnull",
    "null",
    "of",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "over",
    "overlaps",
    "partition",
    "pivot",
    "pivot_longer",
    "pivot_wider",
    "placing",
    "primary",
    "qualify",
    "raise",
    "range",
    "references",
    "regexp",
    "returning",
    "right",
    "rlike",
    "rollup",
    "row",
    "rows",
    "sample",
    "schema",
    "select",
    "session_user",
    "set",
    "show",
    "similar",
    "some",
    "summarize",
    "symmetric",
    "system_user",
    "table",
    "tablesample",
    "then",
    "to",
    "top",
    "trailing",
    "transaction",
    "true",
    "union",
    "unique",
    "unpivot",
    "update",
    "user",
    "using",
    "values",
    "variadic",
    "verbose",
    "view",
    "when",
    "where",
    "window",
    "with",
];

/// Whether `name` must be quoted to be read back as the same identifier:
/// anything but a lowercase ASCII word that is not reserved. Quoting also
/// keeps case (`userId` would otherwise fold) and escapes the quote char.
pub fn needs_quotes(name: &str) -> bool {
    let mut cs = name.chars();
    let plain = matches!(cs.next(), Some('a'..='z' | '_'))
        && cs.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'));
    !plain || RESERVED.contains(&name)
}

/// Quote style for an identifier; the generator maps a quoted one to the
/// target dialect's quotes (`"x"`, `` `x` ``, `[x]`).
pub fn ident_style(name: &str) -> QuoteStyle {
    if needs_quotes(name) {
        QuoteStyle::DoubleQuote
    } else {
        QuoteStyle::None
    }
}

/// The clause a lowerer arm is about to fold into a [`Stage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fuse {
    /// `where`: appends to the stage's `WHERE`.
    Filter,
    /// `select` / `update`: replaces the select list.
    Project,
    /// `omit`: drops one name from the select list.
    Omit,
    /// `agg`: sets the grouping.
    Aggregate,
    /// `order`: sets the sort keys.
    Sort,
    Limit,
    Offset,
    Distinct,
}

impl Stage {
    fn global_aggregate(&self) -> bool {
        self.has_agg && self.group_by.is_empty()
    }

    /// The output carrying this sort key. A bare `ORDER BY` name binds to
    /// an output alias before it binds to a column of the same name in `FROM`.
    pub fn sort_output_name(&self, key: &Expr) -> Option<&str> {
        let named = self.items.iter().find(|(name, _)| {
            matches!(key, Expr::Column { table: None, name: alias, .. } if alias == name)
        });
        named
            .or_else(|| self.items.iter().find(|(_, value)| value == key))
            .map(|(name, _)| name.as_str())
    }

    /// May `kind`'s clause be folded into this stage, or must the stage be
    /// wrapped in a derived table first?
    ///
    /// Each clause is legal in the same `SELECT` as some others and not with
    /// the rest, and folding the wrong one changes *which rows* the query
    /// returns rather than producing invalid SQL — so the rule is stated once
    /// here instead of being retyped at each arm:
    ///
    /// | consumer | blocked by |
    /// |---|---|
    /// | filter | aggregate, window, limit, offset |
    /// | project / update | global aggregate, distinct, and (when adding a window) paging, aggregate or window |
    /// | omit | distinct or global aggregate |
    /// | aggregate | aggregate, window, distinct, limit, offset |
    /// | sort | limit, offset, distinct |
    /// | limit | limit |
    /// | offset | offset |
    /// | distinct | limit, offset |
    ///
    /// `new_window` is the "the projection adds a window" part of the project
    /// rule; the other consumers ignore it.
    pub fn needs_barrier(&self, kind: Fuse, new_window: bool) -> bool {
        let paged = self.limit.is_some() || self.offset.is_some();
        match kind {
            Fuse::Filter => paged || self.has_agg || self.has_win,
            Fuse::Project => {
                self.distinct
                    || self.global_aggregate()
                    || (new_window && (paged || self.has_agg || self.has_win))
            }
            Fuse::Omit => self.distinct || self.global_aggregate(),
            Fuse::Aggregate => paged || self.distinct || self.has_agg || self.has_win,
            Fuse::Sort => paged || self.distinct,
            Fuse::Limit => self.limit.is_some(),
            // An offset folds into a stage that already skips rows: skipping
            // more is the same clause.
            //
            // It must *not* fold into a stage that already has a limit, though:
            // `limit 5 & offset 2` keeps rows 3..=5, while `LIMIT 5 OFFSET 2`
            // keeps five rows starting at the third. The two are one clause only
            // in the order `offset` then `limit`, and `rewrite` turns the other
            // order into that one before lowering; this rule is what keeps the
            // answer right if a `Rel` ever reaches the lowerer unrewritten.
            Fuse::Offset => self.offset.is_some() || self.limit.is_some(),
            Fuse::Distinct => paged,
        }
    }

    /// Install a projection's select list.
    ///
    /// `new_window` records that the projection added a window function, which
    /// is what a *later* projection's [`Stage::needs_barrier`] consults. Setting
    /// `items` and forgetting the flag would let two windows fold into one
    /// stage, so the two are written together here.
    pub fn set_items(&mut self, items: Vec<(String, Expr)>, new_window: bool) {
        self.items = items;
        self.has_win |= new_window;
    }

    pub fn new(from: TableSource, items: Vec<(String, Expr)>) -> Self {
        Stage {
            from,
            joins: vec![],
            wheres: vec![],
            items,
            group_by: vec![],
            having: None,
            order_by: vec![],
            limit: None,
            offset: None,
            distinct: false,
            qualify: None,
            has_agg: false,
            has_win: false,
            has_generator: false,
        }
    }

    /// Is a projection a *permutation* of this stage's columns — every input
    /// column present exactly once, each one as itself, under any names and in
    /// any order?
    ///
    /// A permutation preserves both the row used by `DISTINCT` and the
    /// aggregate expressions that make a global aggregate return one row.
    /// The caller checks sort-key shadowing separately.
    pub fn keeps_every_column(&self, fs: &[(String, cagara_hir::ir::Expr)]) -> bool {
        use cagara_hir::ir::{Expr as IrExpr, Side};
        if fs.len() != self.items.len() {
            return false;
        }
        let names: Vec<&String> = self.items.iter().map(|(n, _)| n).collect();
        let mut seen: Vec<&String> = Vec::with_capacity(fs.len());
        for (_, e) in fs {
            let IrExpr::Col(Side::Single, src) = e else {
                return false;
            };
            if !names.contains(&src) || seen.contains(&src) {
                return false;
            }
            seen.push(src);
        }
        seen.len() == names.len()
    }

    pub fn names(&self) -> Vec<String> {
        self.items.iter().map(|(n, _)| n.clone()).collect()
    }

    pub fn item(&self, n: &str) -> Result<Expr, String> {
        self.items
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, e)| e.clone())
            .ok_or_else(|| format!("internal: stage has no column `{n}`"))
    }

    /// Lower an IR expression whose columns refer to this stage's outputs.
    pub fn resolve(&self, e: &ir::Expr) -> Result<Expr, String> {
        lower_expr(e, &|side, n| match side {
            Side::Single => self.item(n),
            _ => Err(format!(
                "`.<{n}` / `.>{n}` can only be used in a join predicate"
            )),
        })
    }

    pub fn into_statement(self) -> SelectStatement {
        let where_clause = and_all(self.wheres);
        let columns = self
            .items
            .into_iter()
            .map(|(n, e)| {
                let same = matches!(&e, Expr::Column { name, .. } if *name == n);
                SelectItem::Expr {
                    expr: e,
                    alias_quote_style: ident_style(&n),
                    alias: (!same).then_some(n),
                }
            })
            .collect();
        SelectStatement {
            comments: vec![],
            ctes: vec![],
            distinct: self.distinct,
            top: None,
            columns,
            from: Some(FromClause { source: self.from }),
            joins: self.joins,
            where_clause,
            group_by: self.group_by,
            having: self.having,
            order_by: self.order_by,
            limit: self.limit.map(|n| Expr::Number(n.to_string())),
            offset: self.offset.map(|n| Expr::Number(n.to_string())),
            fetch_first: None,
            qualify: self.qualify,
            window_definitions: vec![],
            query_options: None,
        }
    }
}

/// Conjunction of predicates (each parenthesized), or `None` if empty.
pub fn and_all(ps: impl IntoIterator<Item = Expr>) -> Option<Expr> {
    ps.into_iter().map(atomic).reduce(|a, b| Expr::BinaryOp {
        left: Box::new(a),
        op: BinaryOperator::And,
        right: Box::new(b),
    })
}

/// Qualify the unqualified columns of `e` with a table alias.
pub fn qualify(e: Expr, alias: &str) -> Expr {
    e.transform(&|e| match e {
        Expr::Column {
            table: None,
            name,
            quote_style,
            table_quote_style,
        } => Expr::Column {
            table: Some(alias.to_string()),
            name,
            quote_style,
            table_quote_style,
        },
        other => other,
    })
}

/// Parenthesize anything that is not already a single term, so a substituted
/// expression keeps the precedence of its slot. A negative number is not a
/// single term: `-$1` of `-5` must not become `--5`, which is a comment.
pub fn atomic(e: Expr) -> Expr {
    match e {
        Expr::Number(ref n) if n.starts_with('-') => Expr::Nested(Box::new(e)),
        Expr::Column { .. }
        | Expr::Number(_)
        | Expr::StringLiteral(_)
        | Expr::Boolean(_)
        | Expr::Null
        | Expr::Function { .. }
        | Expr::TypedFunction { .. }
        | Expr::Cast { .. }
        | Expr::Extract { .. }
        | Expr::Case { .. }
        // `EXISTS (SELECT …)` is a primary expression: `NOT $1` of it is
        // `NOT EXISTS (…)`, and parenthesizing it writes `NOT (EXISTS (…))` —
        // which is the same query spelled worse, and it is what an anti-join
        // lowered to once `antiJoin` became `where (not .exists)`.
        | Expr::Exists { .. }
        | Expr::Nested(_)
        // A list literal is a primary expression: `ARRAY[1, 2]` in a
        // projection needs no parentheses around it.
        | Expr::ArrayLiteral(_)
        | Expr::Star => e,
        other => Expr::Nested(Box::new(other)),
    }
}

const ARG: &str = "cagara_arg_";

/// Attach a filter predicate to the aggregate's call.
///
/// The parser produces two shapes for a call: a bare `Function` and a
/// `TypedFunction` (the ones it knows, like `SUM`). Both carry a `filter`
/// field, and both reach the dialect pass as a `FILTER (WHERE …)` clause or the
/// portable spelling.
fn attach_filter(e: Expr, predicate: Expr) -> Result<Expr, String> {
    Ok(match e {
        Expr::Function {
            name,
            args,
            distinct,
            filter: None,
            over,
            order_by,
            within_group,
        } => Expr::Function {
            name,
            args,
            distinct,
            filter: Some(Box::new(predicate)),
            over,
            order_by,
            within_group,
        },
        Expr::TypedFunction {
            func,
            filter: None,
            over,
        } => Expr::TypedFunction {
            func,
            filter: Some(Box::new(predicate)),
            over,
        },
        other => {
            return Err(format!(
                "internal: the template `{other:?}` is not a call the filter can attach to"
            ))
        }
    })
}

/// Does this template consist of one function call and nothing else?
///
/// `SUM($1)` qualifies; `COALESCE(SUM($1), 0)` does not, and neither does a
/// template with arithmetic around the call. Only the former can carry a
/// `FILTER` clause.
fn is_plain_call(sql: &str) -> bool {
    let sql = sql.trim();
    let Some(open) = sql.find('(') else {
        return false;
    };
    let name = &sql[..open];
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
    {
        return false;
    }
    let mut depth = 0usize;
    for (i, c) in sql[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return open + i + c.len_utf8() == sql.len();
                }
            }
            _ => {}
        }
    }
    false
}

/// Fold a filter predicate into the aggregate's arguments, the portable way:
/// `SUM(x)` becomes `SUM(CASE WHEN p THEN x END)`.
///
/// Used when the template is not a plain call, and — for the dialects without
/// `FILTER` — as the fallback the dialect pass applies.
pub fn portable_filter(sql: &str, args: Vec<Expr>, predicate: Expr) -> Result<Expr, String> {
    // `COUNT(*)` has no argument to wrap, so the filter goes where the `*` is:
    // `COUNT(CASE WHEN p THEN 1 END)` counts the rows the predicate keeps.
    if args.is_empty() {
        if let (Some(open), Some(close)) = (sql.find('('), sql.rfind(')')) {
            let rewritten = format!(
                "{}(CASE WHEN $1 THEN 1 END){}",
                &sql[..open],
                &sql[close + 1..]
            );
            return template(&rewritten, vec![predicate]);
        }
    }
    let mut out = String::with_capacity(sql.len() + 24);
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let mut n = String::new();
        while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
            n.push(chars.next().expect("peeked a digit"));
        }
        match n.parse::<usize>() {
            Ok(k) if k >= 1 => {
                out.push_str(&format!("CASE WHEN $P THEN ${k} END"));
            }
            _ => {
                out.push('$');
                out.push_str(&n);
            }
        }
    }
    // The predicate takes the last placeholder, after the aggregate's own.
    let mut all = args;
    all.push(predicate);
    let rewritten = out.replace("$P", &format!("${}", all.len()));
    template(&rewritten, all)
}

pub fn template(sql: &str, args: Vec<Expr>) -> Result<Expr, String> {
    let b = sql.as_bytes();
    let mut text = String::new();
    let mut written = 0usize;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let j = (i + 1..b.len())
                .find(|&j| !b[j].is_ascii_digit())
                .unwrap_or(b.len());
            text.push_str(ARG);
            text.push_str(&sql[i + 1..j]);
            written += 1;
            i = j;
        } else {
            let c = sql[i..].chars().next().unwrap();
            text.push(c);
            i += c.len_utf8();
        }
    }
    // The parser silently ignores trailing tokens: `$1 +` parses as `$1`.
    // A template ending in an operator or a comma therefore means something
    // the author did not write, so refuse the shapes that cannot end an
    // expression instead of shipping the shorter one.
    let trimmed = text.trim_end();
    if let Some(last) = trimmed.chars().last() {
        if ",+-*/%=<>&|~^(".contains(last) {
            return Err(format!(
                "SQL template `{sql}` ends with `{last}`, which cannot end an expression; \
                 the SQL parser would silently drop it"
            ));
        }
    }
    let parsed = sqlglot_rust::parse_expr(&text)
        .ok_or_else(|| format!("cannot parse SQL template `{sql}`"))?;
    // Every placeholder must come back out of the parser as its own term.
    // Two ways it does not, both silent before this check: a placeholder in a
    // *type* position (`CAST(id AS $1)`) parses as a name and reaches the
    // database as `CAST(id AS CAGARA_ARG_1)`, and a placeholder the parser
    // discards (`$1 +`) disappears, so the template means something else.
    let survived = count_placeholder(&parsed);
    if survived != written {
        return Err(format!(
            "SQL template `{sql}`: only {survived} of its {written} `$n` placeholder(s) \
             survive parsing — each must stand alone as an expression, not inside a name, a \
             string, or a type position"
        ));
    }
    // Every placeholder must be a whole term naming an argument: `x$1` or
    // `'$1'` would be left in the SQL instead of substituted.
    let n = args.len();
    try_transform_deep(parsed.clone(), &|e| {
        let bad = match &e {
            Expr::Column {
                table: None, name, ..
            } if name.to_ascii_lowercase().contains(ARG) => {
                let k = name.to_ascii_lowercase()[..]
                    .strip_prefix(ARG)
                    .and_then(|k| k.parse::<usize>().ok());
                !k.is_some_and(|k| (1..=n).contains(&k))
            }
            Expr::Column { .. } | Expr::StringLiteral(_) => format!("{e:?}").contains(ARG),
            _ => false,
        };
        if bad {
            Err(format!(
                "SQL template `{sql}`: each `$n` must stand alone (not inside a name or string) \
                 and name one of its {n} argument(s)"
            ))
        } else {
            Ok(e)
        }
    })?;
    let args: Vec<Expr> = args.into_iter().map(atomic).collect();
    let out = subst(parsed, &args);
    let left = count_placeholder(&out);
    if left != 0 {
        return Err(format!(
            "SQL template `{sql}`: {left} `$n` placeholder(s) are not in an expression \
             position, so they would reach the database as text"
        ));
    }
    Ok(out)
}

/// How many placeholders the parsed tree still mentions.
///
/// The walk is over the tree's debug form because a placeholder can survive in
/// positions the expression visitor does not reach — a data type inside
/// `CAST(x AS $1)`, for one — and a placeholder that stayed behind is exactly
/// what this counts.
fn count_placeholder(e: &Expr) -> usize {
    format!("{e:?}").to_ascii_lowercase().matches(ARG).count()
}

/// Replace placeholder columns with arguments. `Expr::transform` does not
/// descend into a function's OVER clause, so window specs are handled here.
fn subst(e: Expr, args: &[Expr]) -> Expr {
    e.transform(&|e| subst_node(e, args))
}

/// `Expr::transform` (bottom-up) that also rewrites the expressions of
/// window specs, which `transform` skips.
pub fn transform_deep(e: Expr, f: &dyn Fn(Expr) -> Expr) -> Expr {
    let failed = RefCell::new(None);
    transform_inner(e, &|e| Ok(f(e)), &failed)
}

/// [`transform_deep`] with a step that can fail.
///
/// `Expr::transform` takes an infallible closure, so a fallible walk has to
/// stop some other way. That is kept inside this function: callers get a
/// `Result` and use `?`, instead of each one opening its own cell to smuggle
/// the message out and inventing a value for the failed node.
pub fn try_transform_deep(
    e: Expr,
    f: &dyn Fn(Expr) -> Result<Expr, String>,
) -> Result<Expr, String> {
    let failed = RefCell::new(None);
    let out = transform_inner(e, f, &failed);
    match failed.take() {
        Some(message) => Err(message),
        None => Ok(out),
    }
}

/// The shared walk. The first error is recorded in `failed`; the node it came
/// from becomes `NULL` (the walk cannot stop early) and the rest of the tree is
/// visited with the step short-circuited, so a caller that sees an error is
/// never handed the partial result.
fn transform_inner(
    e: Expr,
    f: &dyn Fn(Expr) -> Result<Expr, String>,
    failed: &RefCell<Option<String>>,
) -> Expr {
    // Closures rather than free functions so the window-spec descent reuses the
    // same step and error slot as the rest of the walk.
    let deep = |e: Expr| transform_inner(e, f, failed);
    let spec = move |mut s: sqlglot_rust::ast::WindowSpec| {
        s.partition_by = s.partition_by.into_iter().map(deep).collect();
        for o in &mut s.order_by {
            o.expr = deep(std::mem::replace(&mut o.expr, Expr::Null));
        }
        s
    };
    e.transform(&|e| {
        if failed.borrow().is_some() {
            return Expr::Null;
        }
        let e = match e {
            Expr::Function {
                name,
                args,
                distinct,
                filter,
                over: Some(s),
                order_by,
                within_group,
            } => Expr::Function {
                name,
                args,
                distinct,
                filter,
                over: Some(spec(s)),
                order_by,
                within_group,
            },
            Expr::TypedFunction {
                func,
                filter,
                over: Some(s),
            } => Expr::TypedFunction {
                func,
                filter,
                over: Some(spec(s)),
            },
            other => other,
        };
        match f(e) {
            Ok(e) => e,
            Err(message) => {
                let mut slot = failed.borrow_mut();
                if slot.is_none() {
                    *slot = Some(message);
                }
                Expr::Null
            }
        }
    })
}

fn subst_node(e: Expr, args: &[Expr]) -> Expr {
    match e {
        Expr::Column {
            table: None,
            ref name,
            ..
        } if name.to_ascii_lowercase().starts_with(ARG) => {
            match name[ARG.len()..]
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| args.get(n))
            {
                Some(a) => a.clone(),
                // `template` rejected every placeholder that is not a whole
                // term naming one of its arguments before this runs, so an
                // unresolvable index is unreachable. The check is compiled in,
                // not a `debug_assert!`: what it guards against is emitting
                // `cagara_arg_N` as SQL, and a release build is where that
                // would reach a user unnoticed. A panic here is a compiler bug
                // reported loudly, which is the better of the two failures.
                None => panic!("unvalidated placeholder `{name}`"),
            }
        }
        Expr::Function {
            name,
            args: fargs,
            distinct,
            filter,
            over: Some(spec),
            order_by,
            within_group,
        } => {
            let spec = subst_spec(spec, args);
            Expr::Function {
                name,
                args: fargs,
                distinct,
                filter,
                over: Some(spec),
                order_by,
                within_group,
            }
        }
        // Ranking functions such as ROW_NUMBER() parse as typed functions.
        Expr::TypedFunction {
            func,
            filter,
            over: Some(spec),
        } => Expr::TypedFunction {
            func,
            filter,
            over: Some(subst_spec(spec, args)),
        },
        other => other,
    }
}

fn subst_spec(
    mut spec: sqlglot_rust::ast::WindowSpec,
    args: &[Expr],
) -> sqlglot_rust::ast::WindowSpec {
    spec.partition_by = spec
        .partition_by
        .into_iter()
        .map(|p| subst(p, args))
        .collect();
    for o in &mut spec.order_by {
        o.expr = subst(std::mem::replace(&mut o.expr, Expr::Null), args);
    }
    spec
}

fn lit(l: &ir::Lit) -> Expr {
    match l {
        ir::Lit::Int(i) => Expr::Number(i.to_string()),
        ir::Lit::Float(f) => Expr::Number(f.clone()),
        ir::Lit::Str(s) => Expr::StringLiteral(s.clone()),
        ir::Lit::Bool(b) => Expr::Boolean(*b),
        ir::Lit::Null => Expr::Null,
    }
}

/// Does a window's frame change its answer?
///
/// `SUM`/`AVG`/`COUNT`/`MIN`/`MAX` aggregate over the frame, so the default
/// frame decides whether `over { partition = […], order = […] } (sum .x)` is a
/// running total (one row at a time) or a partition total. SQL's own default
/// with an `ORDER BY` is `RANGE … CURRENT ROW`, which folds *peer* rows into
/// the same value: two rows with equal order keys share a total, so a running
/// sum is wrong per row. The lowerer therefore writes the `ROWS` frame out.
///
/// Ranking functions (`ROW_NUMBER`, `RANK`, `DENSE_RANK`, `NTILE`,
/// `PERCENT_RANK`, `CUME_DIST`) and `LAG`/`LEAD` ignore the frame, so they stay
/// frameless and their SQL stays short.
fn frame_sensitive(sql: &str) -> bool {
    let head = sql.trim_start().to_ascii_uppercase();
    [
        "SUM(",
        "AVG(",
        "CAGARA_EXACT_AVG(",
        "COUNT(",
        "MIN(",
        "MAX(",
    ]
    .iter()
    .any(|f| head.starts_with(f))
}

fn bound(b: Bound) -> String {
    match b {
        Bound::UnboundedPreceding => "UNBOUNDED PRECEDING".into(),
        Bound::Preceding(n) => format!("{n} PRECEDING"),
        Bound::CurrentRow => "CURRENT ROW".into(),
        Bound::Following(n) => format!("{n} FOLLOWING"),
        Bound::UnboundedFollowing => "UNBOUNDED FOLLOWING".into(),
    }
}

/// `x = NULL` is `x IS NULL`, and `x <> NULL` is `x IS NOT NULL`.
///
/// SQL has no value equality with NULL: `x = NULL` and `x <> NULL` are both
/// NULL for every row, so a predicate on either keeps **nothing** — the
/// opposite of what `where (.m != nothing)` reads as. The rewrite is done on
/// the parsed template, not on its text, so a template that spells the
/// comparison differently (`$1=$2`, `$1 != $2`) is rewritten too, and one that
/// does not spell an equality at all is left alone.
///
/// Exactly one side must be the `nothing` literal. `nothing == nothing` stays
/// `NULL = NULL` (i.e. unknown), which is honest: the type is `maybe bool`.
fn rewrite_null_comparison(expr: Expr) -> Expr {
    let Expr::BinaryOp { left, op, right } = &expr else {
        return expr;
    };
    let negated = match op {
        BinaryOperator::Eq => false,
        BinaryOperator::Neq => true,
        _ => return expr,
    };
    let other = match (is_null(left), is_null(right)) {
        (false, true) => (**left).clone(),
        (true, false) => (**right).clone(),
        // Both sides NULL, or neither: no rewrite. `NULL = NULL` stays unknown.
        _ => return expr,
    };
    Expr::IsNull {
        expr: Box::new(other),
        negated,
    }
}

fn is_null(e: &Expr) -> bool {
    matches!(e, Expr::Null)
}

pub fn lower_expr(e: &ir::Expr, r: &Resolver) -> Result<Expr, String> {
    let all = |xs: &[ir::Expr]| {
        xs.iter()
            .map(|x| lower_expr(x, r))
            .collect::<Result<Vec<_>, _>>()
    };
    match e {
        ir::Expr::Col(side, n) => r(*side, n),
        ir::Expr::Lit(l) => Ok(lit(l)),
        // A parameter is emitted as a marker and turned into the target's
        // placeholder text after the statement is generated (`dialect::finalize`):
        // the spelling is a dialect rule, and the lowerer never chooses one.
        // The index makes the marker unique, so the final pass never has to
        // guess which parameter an occurrence is.
        ir::Expr::Param { index, .. } => Ok(Expr::Parameter(format!("CAGARA_PARAM_{index}"))),
        ir::Expr::In(value, list, negated) => {
            // SQL has no empty `IN ()`: PostgreSQL, MySQL and the standard
            // reject it. An empty compile-time list is a constant truth value,
            // so lower it as one rather than emitting invalid syntax. The
            // surface only builds non-negated `inList`, but the IR carries the
            // flag for completeness.
            if list.is_empty() {
                // `x IN ()` is false; `x NOT IN ()` is true.
                return Ok(Expr::Boolean(*negated));
            }
            Ok(Expr::InList {
                expr: Box::new(lower_expr(value, r)?),
                list: list
                    .iter()
                    .map(|item| lower_expr(item, r))
                    .collect::<Result<_, _>>()?,
                negated: *negated,
            })
        }
        // `x = NULL` would be NULL for every row, so a template that spells an
        // equality against the `nothing` literal becomes `IS NULL` — and `<>`
        // becomes `IS NOT NULL`. The rule lives here, in the backend, because
        // it is a fact about SQL's `=` rather than about the language: the
        // kernel has a `nothing` literal and an `==` template and emits both as
        // written.
        ir::Expr::Tpl(sql, args) => {
            let expr = template(sql, all(args)?)?;
            Ok(rewrite_null_comparison(expr))
        }
        ir::Expr::Agg(sql, args, filter, order) => {
            let args = all(args)?;
            let ordered = if order.is_empty() {
                None
            } else {
                // `ARRAY_AGG(x ORDER BY ts)`: the keys go inside the call's
                // parentheses, so they are lowered here rather than as a clause.
                Some(
                    order
                        .iter()
                        .map(|(k, asc)| {
                            Ok(OrderByItem {
                                expr: lower_expr(k, r)?,
                                ascending: *asc,
                                nulls_first: Some(false),
                            })
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                )
            };
            let attach_order = |e: Expr| -> Result<Expr, String> {
                let Some(keys) = ordered.clone() else {
                    return Ok(e);
                };
                match e {
                    Expr::Function {
                        name,
                        args,
                        distinct,
                        filter,
                        over,
                        order_by: _,
                        within_group,
                    } => Ok(Expr::Function {
                        name,
                        args,
                        distinct,
                        filter,
                        over,
                        order_by: keys,
                        within_group,
                    }),
                    other => Err(format!(
                        "internal: an ordered aggregate's template `{other:?}` is not a call"
                    )),
                }
            };
            match filter {
                Some(p) if is_plain_call(sql) => {
                    let e = template(sql, args)?;
                    let predicate = lower_expr(p, r)?;
                    attach_order(attach_filter(e, predicate)?)
                }
                Some(p) => attach_order(portable_filter(sql, args, lower_expr(p, r)?)?),
                None => attach_order(template(sql, args)?),
            }
        }
        // A grouping key resolves to its expression wherever it is read. The
        // subtotal rows are the *stage's* clause (`GROUP BY ROLLUP(…)`), not the
        // expression's, so the marker is consumed by `lower_agg` and this arm only
        // sees the key.
        ir::Expr::Group(k) | ir::Expr::Grouping(_, k) => lower_expr(k, r),
        ir::Expr::Win(sql, args, spec) => {
            let mut args = all(args)?;
            let place = |x: Expr, args: &mut Vec<Expr>| {
                args.push(x);
                format!("${}", args.len())
            };
            let mut over = Vec::new();
            if !spec.partition.is_empty() {
                let ps: Vec<String> = spec
                    .partition
                    .iter()
                    .map(|p| Ok(place(lower_expr(p, r)?, &mut args)))
                    .collect::<Result<_, String>>()?;
                over.push(format!("PARTITION BY {}", ps.join(", ")));
            }
            if !spec.order.is_empty() {
                let os: Vec<String> = spec
                    .order
                    .iter()
                    .map(|(k, asc)| {
                        Ok(format!(
                            "{} {}",
                            place(lower_expr(k, r)?, &mut args),
                            if *asc {
                                "ASC NULLS LAST"
                            } else {
                                "DESC NULLS LAST"
                            }
                        ))
                    })
                    .collect::<Result<_, String>>()?;
                over.push(format!("ORDER BY {}", os.join(", ")));
            }
            // An ordered aggregate window without an explicit frame gets the
            // running frame. Leaving it to SQL means `RANGE … CURRENT ROW`,
            // whose peer-inclusion makes a running total wrong whenever the
            // order key repeats.
            let frame = spec.frame.or_else(|| {
                (!spec.order.is_empty() && frame_sensitive(sql)).then_some(ir::Frame {
                    unit: ir::FrameUnit::Rows,
                    start: Bound::UnboundedPreceding,
                    end: Bound::CurrentRow,
                })
            });
            if let Some(f) = frame {
                // The unit is part of the clause: `ROWS` counts rows, `RANGE` counts
                // the order key's values, `GROUPS` counts peer groups. Writing `ROWS`
                // for all three would silently change what `1 PRECEDING` means.
                //
                let unit = match f.unit {
                    ir::FrameUnit::Rows => "ROWS",
                    ir::FrameUnit::Range => "RANGE",
                    ir::FrameUnit::Groups => "GROUPS",
                };
                over.push(format!(
                    "{unit} BETWEEN {} AND {}",
                    bound(f.start),
                    bound(f.end)
                ));
                return template(&format!("{sql} OVER ({})", over.join(" ")), args);
            }
            template(&format!("{sql} OVER ({})", over.join(" ")), args)
        }
    }
}
