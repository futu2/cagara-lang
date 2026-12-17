//! Relational IR to a sqlglot SELECT. Each IR node either fuses into the
//! current stage or wraps it in a derived table when fusing would change
//! meaning (e.g. filtering after `LIMIT`, or a projection over a `DISTINCT`).
//! A filter after an aggregate is one of the *fusing* cases: it is that
//! aggregate's `HAVING`, because every column the predicate can name is a
//! grouping key or an aggregate value. `place_filter` is the one place that
//! decides among `WHERE`, `HAVING`, `QUALIFY` and a derived table, and it says
//! why each stage shape falls where it does; `docs/PLAN.md`, "Current
//! boundaries", states the rule a reader can act on.

use crate::stage::{and_all, col, ident_style, lower_expr, qualify, Fuse, Stage};
use cagara_hir::core::ScalarType;
use cagara_hir::ir::{Expr as IrExpr, GroupingShape, JoinKind, Lit as IrLit, Rel, SetKind, Side};
use sqlglot_rust::ast::{
    BinaryOperator, Expr, JoinClause, JoinType, OrderByItem, QuoteStyle, SelectItem,
    SelectStatement, SetOperationStatement, SetOperationType, Statement, TableRef, TableSource,
};
use sqlglot_rust::Dialect;
use std::collections::{HashMap, HashSet};

/// Has this stage grouped, with nothing after grouping pending?
///
/// The test a filter uses to decide `HAVING` (true) from `WHERE` (false). A
/// window, a `DISTINCT`, a limit or an offset all run *after* grouping, so a
/// filter must stay outside them; without one, the stage's own row is exactly
/// what `HAVING` reads.
fn grouped(st: &Stage) -> bool {
    st.has_agg && !st.has_win && !st.distinct && st.limit.is_none() && st.offset.is_none()
}

/// Deepest `Rel` nesting the lowerer will recurse through for stage kinds that
/// cannot be peeled iteratively. Plain filter chains are handled without this
/// recursion; the bound protects nested relational trees. The compiler runs
/// every lowering on a 32 MiB compilation stack, so 32 leaves headroom for
/// real report pipelines while still refusing runaway nesting.
pub(crate) const MAX_LOWER_DEPTH: usize = 32;

pub struct Lowerer {
    next: usize,
    next_cte: usize,
    counts: Vec<Use>,
    /// One CTE name per shared sub-pipeline, keyed by the same structural
    /// identity `count_rel` uses. The two must agree: a node counted as shared
    /// but not found here would be hoisted twice, and one found here but not
    /// counted would be wrapped as a CTE reference without a definition.
    cte_names: HashMap<Rel, String>,
    ctes: Vec<sqlglot_rust::ast::Cte>,
    /// Table names in the query: a generated CTE hides a same-named table
    /// for the whole statement, so its name must avoid all of them.
    tables: HashSet<String>,
    /// Current `rel_inner` nesting, bounded by `MAX_LOWER_DEPTH`.
    depth: usize,
    /// Whether the target has `QUALIFY` (`dialect::supports_qualify`). A filter
    /// over a window folds into the clause when it does, and into a derived table
    /// when it does not.
    has_qualify: bool,
    volatile_offset: bool,
    /// The target, for the few rules that are not a capability table entry.
    dialect: sqlglot_rust::Dialect,
    /// The `At` of the stage being lowered, innermost last.
    ///
    /// A lowering failure used to reach the user as `0:0`, because `Rel` is built
    /// bottom-up and only `Rel::At` remembers where a stage was written. The
    /// lowerer descends that wrapper on its way in, so it is the one place that
    /// knows the answer — and it keeps the *innermost* location on failure, which is
    /// the same rule the schema validator applies (`cagara_hir::schema`): a node
    /// without a location of its own is blamed on the nearest enclosing stage.
    loc: Option<cagara_hir::ir::Loc>,
}

impl Lowerer {
    pub fn for_rel(rel: &Rel, dialect: sqlglot_rust::Dialect) -> Self {
        let mut counts = Vec::new();
        count_rel(rel, &mut counts);
        let mut tables = HashSet::new();
        collect_tables(rel, &mut tables);
        Lowerer {
            next: 0,
            next_cte: 0,
            counts,
            cte_names: HashMap::new(),
            ctes: Vec::new(),
            tables,
            depth: 0,
            has_qualify: crate::dialect::supports_qualify(dialect),
            volatile_offset: crate::dialect::needs_volatile_offset(dialect),
            dialect,
            loc: None,
        }
    }

    pub fn take_ctes(self) -> Vec<sqlglot_rust::ast::Cte> {
        self.ctes
    }

    /// Where the lowering was when it failed, if it knew.
    ///
    /// Read after `rel` returns an error. The lowerer keeps the *innermost*
    /// location, so this names the stage the message is about rather than the whole
    /// query.
    pub fn failed_at(&self) -> Option<cagara_hir::ir::Loc> {
        self.loc
    }

    fn alias(&mut self) -> String {
        self.next += 1;
        format!("t{}", self.next)
    }

    /// Rename every output column of a stage, prepending or appending `affix`.
    ///
    /// This mirrors what the checker did with `keyMap (prefix s)` /
    /// `keyMap (suffix s)`: the affix is carried in the `Rel`, so the two agree
    /// by construction rather than by recomputing a rewrite twice.
    ///
    /// As in `select` and `omit`, the rename cannot fold into a preceding
    /// `distinct`, because deduping on the renamed columns is a different
    /// query from deduping on the input row — so wrap first.
    fn rename_all(&mut self, mut st: Stage, affix: &str, prefix: bool) -> Stage {
        if st.distinct {
            st = self.wrap(st);
        }
        let before = st.items.clone();
        st.items = st
            .items
            .into_iter()
            .map(|(name, e)| {
                let renamed = if prefix {
                    format!("{affix}{name}")
                } else {
                    format!("{name}{affix}")
                };
                (renamed, e)
            })
            .collect();
        // A sort key names an output column; renaming every column renames
        // that column too. Without this the key kept the pre-rename name and
        // either dangled or bound to a base column of the same name.
        self.retarget_order(&mut st, &before);
        st
    }

    /// Put a stage behind a derived table. Its order carries over to the
    /// outer query, since SQL does not keep the order of a derived table;
    /// the inner query keeps it only when a LIMIT / OFFSET needs it. A sort
    /// key that is not an output column is passed out as a hidden one.
    fn wrap(&mut self, mut st: Stage) -> Stage {
        let names = st.names();
        let paged = st.limit.is_some() || st.offset.is_some();
        let mut outer_order = Vec::new();
        for k in &st.order_by {
            let name = match st.sort_output_name(&k.expr) {
                Some(name) => name.to_owned(),
                None => {
                    let n = self.hidden(&st);
                    st.items.push((n.clone(), k.expr.clone()));
                    n
                }
            };
            outer_order.push(OrderByItem {
                expr: col(None, &name),
                ..k.clone()
            });
        }
        if !paged {
            st.order_by.clear();
        }
        let from = TableSource::Subquery {
            query: Box::new(sqlglot_rust::Statement::Select(st.into_statement())),
            alias: Some(self.alias()),
            alias_quote_style: QuoteStyle::None,
        };
        let mut out = Stage::new(
            from,
            names.iter().map(|n| (n.clone(), col(None, n))).collect(),
        );
        out.order_by = outer_order;
        out
    }

    /// Name of a hidden pass-through column that cannot collide with a stage's
    /// visible output columns. User schemas may contain names beginning with
    /// `__`, so the generated name must be checked rather than relying on that
    /// prefix being reserved.
    fn hidden(&mut self, st: &Stage) -> String {
        loop {
            self.next += 1;
            let name = format!("__k{}", self.next);
            if !st.items.iter().any(|(n, _)| n == &name) {
                return name;
            }
        }
    }

    /// Turn a stage into a join input. A projection / filter over a plain
    /// table (or over an earlier join) is inlined with qualified columns
    /// instead of becoming a derived table, as long as its filters may move
    /// (`can_place`: an inner join's inputs only — see the join case). A side
    /// the join may null-extend (`null_ext`) is only inlined when it projects
    /// bare columns: a computed column (`1`, `coalesce ..`) must be computed
    /// before the join, or it is not NULL on unmatched rows.
    fn join_input(&mut self, st: Stage, can_place: bool, null_ext: bool) -> JoinInput {
        // A side that may be null-extended may only be inlined when everything it
        // computes stays NULL for an unmatched row; see `null_propagating`.
        let keeps_nulls = st.items.iter().all(|(_, e)| null_propagating(e));
        let fusable = (st.wheres.is_empty() || can_place)
            && (keeps_nulls || !null_ext)
            && st.group_by.is_empty()
            && st.order_by.is_empty()
            && st.limit.is_none()
            && st.offset.is_none()
            && !st.distinct
            && !st.has_agg
            && !st.has_win
            && !st.has_generator;
        match st.from {
            TableSource::Table(mut t) if fusable && st.joins.is_empty() => {
                // A table that already carries an alias is one a previous stage
                // has already qualified against, so the alias is kept: renaming it
                // here would leave every item pointing at the old name, because
                // `qualify` only rewrites *unqualified* columns. That produced
                // `SELECT t1.id FROM users AS t3` for a semi join whose input was
                // another semi join — a dangling alias DuckDB refuses with
                // `Referenced table "t1" not found`.
                let alias = match &t.alias {
                    Some(existing) => existing.clone(),
                    None => self.alias(),
                };
                t.alias = Some(alias.clone());
                JoinInput {
                    from: TableSource::Table(t),
                    joins: vec![],
                    items: st
                        .items
                        .into_iter()
                        .map(|(n, e)| (n, qualify(e, &alias)))
                        .collect(),
                    wheres: st.wheres.into_iter().map(|w| qualify(w, &alias)).collect(),
                }
            }
            // An earlier join, or a leaf whose `FROM` is already a derived
            // table (a `values` source or a set operation): its columns are
            // already qualified, so the stage is the join input itself rather
            // than another derived table around it.
            from if fusable && !st.joins.is_empty() => JoinInput {
                from,
                joins: st.joins,
                items: st.items,
                wheres: st.wheres,
            },
            from @ TableSource::Subquery { .. }
                if fusable
                    && st.joins.is_empty()
                    && st
                        .items
                        .iter()
                        .all(|(_, e)| matches!(e, Expr::Column { table: Some(_), .. })) =>
            {
                JoinInput {
                    from,
                    joins: vec![],
                    items: st.items,
                    wheres: st.wheres,
                }
            }
            // A table function has the same shape: the items are already
            // qualified against its alias. This is the native `VALUES` marker
            // before `finalize` rewrites it, and an `UNNEST` stage that is not
            // a generator (Spark's clause sets `has_generator`, so it is
            // excluded above).
            from @ TableSource::TableFunction { .. }
                if fusable
                    && st.joins.is_empty()
                    && st
                        .items
                        .iter()
                        .all(|(_, e)| matches!(e, Expr::Column { table: Some(_), .. })) =>
            {
                JoinInput {
                    from,
                    joins: vec![],
                    items: st.items,
                    wheres: st.wheres,
                }
            }
            from => self.derived(Stage { from, ..st }),
        }
    }

    /// A join input behind a derived table. A join does not keep the order
    /// of its inputs, so ORDER BY stays only where a LIMIT / OFFSET needs it
    /// (T-SQL rejects it otherwise).
    fn derived(&mut self, mut st: Stage) -> JoinInput {
        if st.limit.is_none() && st.offset.is_none() {
            st.order_by.clear();
        }
        let alias = self.alias();
        let names = st.names();
        JoinInput {
            from: TableSource::Subquery {
                query: Box::new(sqlglot_rust::Statement::Select(st.into_statement())),
                alias: Some(alias.clone()),
                alias_quote_style: QuoteStyle::None,
            },
            joins: vec![],
            items: names
                .iter()
                .map(|n| (n.clone(), col(Some(&alias), n)))
                .collect(),
            wheres: vec![],
        }
    }

    /// Lower one node.
    ///
    /// A relation used more than once is hoisted into a CTE so its work is
    /// shared. A parent that fuses into a child — a projection, a filter, an
    /// order, a join — doesn't stop that: the CTE is a complete relation, and
    /// the parent's stages apply on top of the CTE reference exactly as they
    /// would apply on top of the child's own stage. The earlier conservative
    /// rule that refused every fused child lost the sharing in every common
    /// shape (a shared base under two projections or a join) and let a chain
    /// of shared set operations expand exponentially inside one CTE body.
    ///
    /// Hoisting is refused for a node whose lowering carries a pending order:
    /// SQL does not promise that an `ORDER BY` inside a CTE survives the outer
    /// query, and the CTE reference has no way to carry the order back out.
    /// Such a node is lowered in place.
    ///
    /// Nested hoisting is allowed. The body is lowered before the outer CTE is
    /// pushed, so an inner CTE is emitted before the outer one that references
    /// it, which is the order SQL's `WITH` requires.
    pub fn query(&mut self, rel: &Rel) -> Result<Stage, String> {
        if self.is_cte_candidate(rel) && !has_order(rel) {
            if let Some(name) = self.cte_names.get(rel).cloned() {
                return self.cte_stage(&name, rel);
            }
            // Build the body first: any CTEs the body hoists are pushed
            // before the outer one, so they are defined before it in `WITH`.
            let body = self.rel_inner(rel)?;
            self.next_cte += 1;
            let mut name = format!("cagara_cte{}", self.next_cte);
            // Unquoted identifiers are case-folded by most engines, so
            // compare case-insensitively; skipping an extra number is free.
            while self.tables.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
                self.next_cte += 1;
                name = format!("cagara_cte{}", self.next_cte);
            }
            self.cte_names.insert(rel.clone(), name.clone());
            self.ctes.push(sqlglot_rust::ast::Cte {
                name: name.clone(),
                name_quote_style: QuoteStyle::None,
                columns: vec![],
                query: Box::new(Statement::Select(body.into_statement())),
                materialized: None,
                recursive: false,
            });
            return self.cte_stage(&name, rel);
        }
        self.rel_inner(rel)
    }

    fn rel(&mut self, rel: &Rel) -> Result<Stage, String> {
        let stage = self.query(rel)?;
        self.finish(stage, rel)
    }

    /// The post-passes every lowered stage gets, whether it came from the
    /// recursion (`rel`) or from the peel in `rel_peeled`.
    ///
    /// They live in one function so the two paths cannot disagree: the peel
    /// exists to spend one stack frame on a run of stages instead of one per
    /// stage, not to skip what the recursion did.
    fn finish(&mut self, mut stage: Stage, rel: &Rel) -> Result<Stage, String> {
        if projects_random(rel) {
            if self.volatile_offset {
                stage.offset.get_or_insert(0);
            }
            stage = self.wrap(stage);
        }
        Ok(stage)
    }

    fn rel_inner(&mut self, rel: &Rel) -> Result<Stage, String> {
        // `Rel::At` is a transparent location wrapper, not a stage: erasure
        // stamps one on every node, so charging it would count each stage
        // twice and halve the real budget. Look through the wrappers before
        // the depth is charged. A node is stamped at most once (`erase`'s
        // `at` leaves an already-located node alone), so this loop is short.
        let mut rel = rel;
        while let Rel::At(_, inner) = rel {
            rel = inner;
        }
        // The recursion below costs stack per `Rel` node. Common filter chains
        // are peeled before reaching this function, while parenthesized
        // relational expressions can still multiply the remaining depth, so
        // retain a defensive diagnostic for those trees.
        let depth = self.depth + 1;
        if depth > MAX_LOWER_DEPTH {
            // The advice used to be "split it with a named definition between
            // the parts", which cannot help: a definition is inlined, so the
            // counter never resets and the split query is exactly as deep. The
            // message now says what the limit is and what actually shortens the
            // spine — fewer stages folding into one another.
            return Err(format!(
                "this query folds more than {MAX_LOWER_DEPTH} stages into one SELECT; \
                 a stage that cannot fold (an aggregate, a window, a limit) starts a new one"
            ));
        }
        self.depth = depth;
        let out = self.rel_peeled(rel);
        self.depth = depth - 1;
        out
    }

    /// Lower a subtree that sits *beside* the current pipeline rather than
    /// continuing it, with the depth counter starting fresh.
    ///
    /// `depth` bounds the left spine of one pipeline: every stage that folds
    /// into the stage below it adds a level, and the bound is what keeps that
    /// recursion off the stack. A join's right operand and a set operation's
    /// two branches are not the continuation of the spine — they become their
    /// own `SELECT`, each with its own spine — so charging them against the
    /// caller's budget measured two unrelated things with one number. A
    /// ten-stage hierarchy on the right of a join and a two-stage union on the
    /// left tripped a bound of sixteen, and the diagnostic's advice ("split it
    /// with a named definition") cannot help, because a definition is inlined
    /// and the counter never resets.
    ///
    /// The recursion is still bounded: each subtree gets the same budget, so a
    /// tree of `n` sibling pipelines may use `n * MAX_LOWER_DEPTH` stack in
    /// total, which is what the stack actually costs, and no single spine may
    /// exceed the bound.
    fn rel_beside(&mut self, rel: &Rel) -> Result<Stage, String> {
        let outer = std::mem::replace(&mut self.depth, 0);
        let out = self.rel(rel);
        self.depth = outer;
        out
    }

    fn rel_peeled(&mut self, rel: &Rel) -> Result<Stage, String> {
        // Peel a run of filter/projection stages iteratively.
        //
        // Every arm below starts with `self.rel(r)`, so a pipeline (one node
        // per stage) used one stack frame per stage. On the main thread's
        // 8 MiB stack that survived ~48 stages, but the language server lowers
        // on a spawned thread whose default stack is 2 MiB, where a
        // fifteen-stage pipeline overflowed and took the server down. The
        // peeled stages are re-applied innermost-first, which is exactly the
        // order the recursion produced, so the result is unchanged.
        //
        // `where`, `update`, `select`, `omit` and the transparent `at` are
        // peeled here; the remaining kinds still recurse and are bounded by
        // `MAX_LOWER_DEPTH`. Each of these stages is a clause over its
        // input that needs no recursion of its own, so a run of them can be
        // collected and re-applied without a stack frame per stage. `update` is
        // the one that matters most in a report — a pipeline alternates
        // `where` and `update` constantly, and every `update` used to end a run
        // and cost a level of `MAX_LOWER_DEPTH`. One real query reached 17 for
        // no reason but that.
        if matches!(
            rel,
            Rel::Where(..) | Rel::Update(..) | Rel::Select(..) | Rel::Omit(..) | Rel::At(_, _)
        ) {
            // The stages below the root, outermost first.
            let mut stages: Vec<&Rel> = Vec::new();
            let mut base = rel;
            // The outermost `At` seen on the way down, which is the location of the
            // stage this run of stages belongs to. The peel is what makes a long
            // pipeline cost one stack frame instead of one per stage; it also means
            // `lower_at` is never reached for these nodes, so the location is
            // recorded here or not at all.
            let mut outer_loc: Option<cagara_hir::ir::Loc> = None;
            // Whether a stage has already been peeled off. The node this call
            // starts at was already offered to `query`, so its CTE decision is
            // made; every node *below* a peeled stage is reached here without
            // going through `query`, and a shared one must still get its CTE
            // instead of being folded into the outer pipeline and duplicated.
            let mut descended = false;
            loop {
                if descended && self.is_cte_candidate(base) && !has_order(base) {
                    break;
                }
                match base {
                    Rel::At(loc, inner) => {
                        outer_loc = outer_loc.or(Some(*loc));
                        base = inner;
                    }
                    Rel::Where(inner, _)
                    | Rel::Update(inner, _)
                    | Rel::Select(inner, _)
                    | Rel::Omit(inner, _) => {
                        stages.push(base);
                        base = inner;
                    }
                    _ => break,
                }
                descended = true;
            }
            let saved = self.loc;
            if let Some(loc) = outer_loc {
                self.loc = Some(loc);
            }
            // Keep the location on failure — it is what `compile` reports — and
            // restore it on success, so a later stage is not blamed on this one.
            let lowered = self.rel(base);
            if lowered.is_ok() {
                self.loc = saved;
            }
            let mut st = lowered?;
            // A filter on a stage that has already grouped is a `HAVING`: every
            // column it can name is a grouping key or an aggregate value, and
            // `resolve` turns each into the expression it stands for
            // (`revenue` → `SUM(amount)`), which is what `HAVING` may read. The
            // question is asked of the *stage* — has it grouped, and is nothing
            // that runs after grouping (a window, `DISTINCT`, a limit) waiting —
            // so the answer stays local, like every other fusion decision here.
            //
            // It is not only one derived table saved: `HAVING` is where a
            // grouped filter belongs, so the SQL now says what the pipeline
            // means instead of nesting it.
            for stage in stages.into_iter().rev() {
                // Every peeled stage skips the two post-passes `rel` performs, so
                // they are applied here in the same place the recursion applied
                // them: a projection of `CAGARA_RANDOM()` still needs its dedup
                // derived table, and a stage that qualifies as a CTE body still
                // has to be one. Missing the first is what made a projected random
                // sample change per row.
                let built = match stage {
                    Rel::Where(_, p) => self.place_filter(st, p)?,
                    Rel::Update(_, fs) => self.update_clause(st, fs)?,
                    Rel::Select(_, fs) => self.select_clause(st, fs)?,
                    Rel::Omit(_, key) => self.omit_clause(st, key)?,
                    _ => unreachable!("only the peeled kinds are pushed"),
                };
                st = self.finish(built, stage)?;
            }
            return Ok(st);
        }
        match rel {
            // `At` and `Where` are unreachable here: the peel above takes both
            // at the root of this call and returns. They are kept because the
            // match must still be exhaustive.
            Rel::At(loc, r) => self.lower_at(loc, r),
            Rel::Table {
                schema,
                name,
                columns,
            } => self.lower_table(schema, name, columns),
            Rel::Values { columns, rows } => self.lower_values(columns, rows),
            Rel::Where(r, p) => self.lower_where(r, p),
            Rel::Select(r, fs) => self.lower_select(r, fs),
            Rel::Update(r, fs) => self.lower_update(r, fs),
            Rel::Omit(r, key) => self.lower_omit(r, key),
            Rel::Prefix(r, affix) => self.lower_prefix(r, affix),
            Rel::Suffix(r, affix) => self.lower_suffix(r, affix),
            Rel::Agg(r, fs) => self.lower_agg(r, fs),
            Rel::Order(r, ks) => self.lower_order(r, ks),
            Rel::Limit(r, n) => self.lower_limit(r, n),
            Rel::Offset(r, n) => self.lower_offset(r, n),
            Rel::Distinct(r) => self.lower_distinct(r),
            Rel::Unnest(r, list) => self.lower_unnest(r, list),
            Rel::Join {
                kind,
                left,
                right,
                on,
            } => self.lower_join(kind, left, right, on),
            Rel::Set { kind, left, right } => self.lower_set(kind, left, right),
            Rel::MarkExists { input, right, on } => self.lower_mark_exists(input, right, on),
        }
    }

    /// `Rel::At` is a location wrapper, not a stage: it lowers to its input, and its
    /// only job here is to say *where* the input was written.
    ///
    /// The location is restored on success and kept on failure. Restoring it on
    /// failure would lose the deepest stage by the time `compile` asks; keeping it is
    /// the same rule `cagara_hir::schema` uses — the innermost stage that has a
    /// location is the one to blame.
    fn lower_at(&mut self, loc: &cagara_hir::ir::Loc, r: &Rel) -> Result<Stage, String> {
        let outer = self.loc;
        self.loc = Some(*loc);
        let out = self.rel(r);
        if out.is_ok() {
            self.loc = outer;
        }
        out
    }

    fn lower_table(
        &mut self,
        schema: &str,
        name: &str,
        columns: &Option<Vec<String>>,
    ) -> Result<Stage, String> {
        let cols = columns.as_ref().ok_or("internal: table without columns")?;
        let t = TableRef {
            catalog: None,
            schema: (!schema.is_empty()).then(|| schema.to_owned()),
            name: name.to_owned(),
            alias: None,
            temporal: None,
            name_quote_style: ident_style(name),
            alias_quote_style: QuoteStyle::None,
        };
        Ok(Stage::new(
            TableSource::Table(t),
            cols.iter().map(|c| (c.clone(), col(None, c))).collect(),
        ))
    }

    /// `values`: literal rows rendered as a table.
    ///
    /// SQL has no portable table literal: ANSI's `VALUES` is a statement-form
    /// table constructor only in a few dialects, and sqlglot's AST models it
    /// only as an `INSERT` source. One `SELECT` per row joined by `UNION ALL`
    /// is the spelling every target reads, and it is what a `VALUES` list
    /// means. An empty table needs a row to name its columns, so it becomes
    /// one all-NULL row with a never-true filter.
    fn lower_values(
        &mut self,
        columns: &[(String, ScalarType)],
        rows: &[Vec<IrExpr>],
    ) -> Result<Stage, String> {
        // A cast to an array type is not portable: sqlglot writes `ARRAY<T>`
        // for every non-PostgreSQL target, while DuckDB and Trino reject that
        // spelling. A `values` column whose rows are all NULL (including the
        // empty table) would need such a cast, so it is refused where the
        // reader can act. With one real list value the `UNION ALL` gives the
        // column its type, and the NULLs stay untyped.
        for (index, (name, ty)) in columns.iter().enumerate() {
            if !contains_list(ty) {
                continue;
            }
            let has_list = rows
                .iter()
                .any(|row| !matches!(row.get(index), Some(IrExpr::Lit(IrLit::Null))));
            if !has_list {
                return Err(format!(
                    "the `list` column `{name}` in this `values` table has no non-NULL row, \
                     so its SQL array type cannot be written portably; write one row with a \
                     list value, or keep the values as `json`"
                ));
            }
        }
        let alias = self.alias();
        let names: Vec<String> = columns.iter().map(|(n, _)| n.clone()).collect();
        let no_columns = |_side: Side, name: &str| -> Result<Expr, String> {
            Err(format!(
                "a `values` field cannot read column `{name}`; values are literal rows"
            ))
        };
        let row_cells = |row: &[IrExpr]| -> Result<Vec<Expr>, String> {
            let mut cells = Vec::with_capacity(columns.len());
            for (_, ty) in columns {
                let value = &row[cells.len()];
                let expr = lower_expr(value, &no_columns)?;
                cells.push(values_cast(expr, value, ty));
            }
            Ok(cells)
        };
        // Targets with a table-valued `VALUES` constructor get the native
        // spelling. The rows are lowered into a marker call because the sqlglot
        // AST has no `VALUES` table source; `dialect::finalize` turns the marker
        // into `(VALUES …) AS alias(cols)` after the target has rendered the
        // cells. Every other target gets the `UNION ALL` spelling below.
        if crate::dialect::native_values(self.dialect) && !rows.is_empty() {
            let mut args = Vec::with_capacity(rows.len() + 1);
            args.push(Expr::Function {
                name: "VALUES_COLUMNS".to_string(),
                args: columns
                    .iter()
                    .map(|(name, _)| Expr::StringLiteral(name.clone()))
                    .collect(),
                distinct: false,
                filter: None,
                over: None,
                order_by: vec![],
                within_group: false,
            });
            for row in rows {
                args.push(Expr::Tuple(row_cells(row)?));
            }
            return Ok(Stage::new(
                TableSource::TableFunction {
                    name: "CAGARA_VALUES".to_string(),
                    args,
                    alias: Some(alias.clone()),
                    alias_quote_style: QuoteStyle::None,
                },
                names
                    .iter()
                    .map(|n| (n.clone(), col(Some(&alias), n)))
                    .collect(),
            ));
        }
        let row_statement = |row: &[IrExpr]| -> Result<SelectStatement, String> {
            let items = row_cells(row)?
                .into_iter()
                .zip(columns.iter())
                .map(|(expr, (name, _))| SelectItem::Expr {
                    expr,
                    alias: Some(name.clone()),
                    alias_quote_style: ident_style(name),
                })
                .collect();
            Ok(literal_select(items, None))
        };
        let statement = if rows.is_empty() {
            let mut items = Vec::with_capacity(columns.len());
            for (name, ty) in columns {
                items.push(SelectItem::Expr {
                    expr: Expr::Cast {
                        expr: Box::new(Expr::Null),
                        data_type: sql_type(ty),
                    },
                    alias: Some(name.clone()),
                    alias_quote_style: ident_style(name),
                });
            }
            let never = Expr::BinaryOp {
                left: Box::new(Expr::Number("1".into())),
                op: sqlglot_rust::ast::BinaryOperator::Eq,
                right: Box::new(Expr::Number("0".into())),
            };
            Statement::Select(literal_select(items, Some(never)))
        } else {
            let mut iter = rows.iter();
            let first = iter
                .next()
                .expect("the empty case returned above")
                .as_slice();
            let mut statement = Statement::Select(row_statement(first)?);
            for row in iter {
                statement = Statement::SetOperation(SetOperationStatement {
                    comments: vec![],
                    op: SetOperationType::Union,
                    all: true,
                    left: Box::new(statement),
                    right: Box::new(Statement::Select(row_statement(row)?)),
                    order_by: vec![],
                    limit: None,
                    offset: None,
                    query_options: None,
                });
            }
            statement
        };
        Ok(Stage::new(
            TableSource::Subquery {
                query: Box::new(statement),
                alias: Some(alias.clone()),
                alias_quote_style: QuoteStyle::None,
            },
            names
                .iter()
                .map(|n| (n.clone(), col(Some(&alias), n)))
                .collect(),
        ))
    }

    /// Where a filter belongs on this stage: `HAVING` after a group, `QUALIFY`
    /// after a window on a target that has the clause, `WHERE` otherwise — and a
    /// derived table when it cannot fold at all.
    ///
    /// One function because there are two callers — the peeled filter chain, which
    /// is the path a pipeline actually takes, and the `Rel::Where` arm, which the
    /// match keeps for exhaustiveness — and they must not disagree. The peel used
    /// to carry its own copy of this decision, which is how the first version of
    /// the `QUALIFY` rule ended up in the arm that never runs.
    fn place_filter(&mut self, mut st: Stage, p: &IrExpr) -> Result<Stage, String> {
        // A filter over a window is `QUALIFY` on a target that has the clause: it
        // runs after the window functions, which is exactly where this filter
        // belongs, so the derived table the general rule would build is not needed.
        // An aggregate is excluded because its filter is `HAVING`, and a `distinct`
        // because a filter before a dedupe is not a filter after one.
        // Paging is excluded, and it is the one that bites: SQL runs `QUALIFY`
        // *before* `LIMIT`, so `select {r = …} & limit 2 & where (.r > 1)` would
        // filter the whole relation and then take two rows, where the pipeline
        // takes two and filters them. Measured on DuckDB before the fix: two rows
        // out where the answer is one.
        let paged = st.limit.is_some() || st.offset.is_some();
        if self.has_qualify && st.has_win && !st.has_agg && !st.distinct && !paged {
            // The predicate is resolved like any other, so a window column becomes
            // the window function itself: `QUALIFY ROW_NUMBER() OVER (…) > 2`. The
            // output *name* would be shorter, and it is wrong here — a projection
            // above this filter can replace the select list and drop the name, and
            // the engine then has nothing to bind it to. Measured: `& where (.r > 2)
            // & select {.id}` emitted `QUALIFY r > 2` against a select list without
            // `r`, and DuckDB refused the statement.
            let e = st.resolve(p)?;
            st.qualify = Some(match st.qualify.take() {
                Some(q) => and_all(vec![q, e]).expect("two conditions"),
                None => e,
            });
            return Ok(st);
        }
        // A filter over an aggregate is that aggregate's `HAVING`: every column
        // the predicate can name is either a grouping key or an aggregate
        // value, and `st.resolve` turns each into the expression it stands for
        // (`revenue` → `SUM(amount)`), which is exactly what `HAVING` may read.
        // Emitting it here keeps one query instead of a derived table.
        //
        // Not when the stage has a limit, an offset, a `DISTINCT` or a window:
        // those change which rows exist or are computed after grouping, and a
        // `HAVING` would filter before them.
        if grouped(&st) {
            let e = st.resolve(p)?;
            st.having = match st.having.take() {
                Some(h) => and_all(vec![h, e]),
                None => Some(e),
            };
            return Ok(st);
        }
        if st.needs_barrier(Fuse::Filter, false) {
            st = self.wrap(st);
        }
        let e = st.resolve(p)?;
        st.wheres.push(e);
        Ok(st)
    }

    fn lower_where(&mut self, r: &Rel, p: &IrExpr) -> Result<Stage, String> {
        let st = self.rel(r)?;
        self.place_filter(st, p)
    }

    /// `unnest xs` — a LATERAL join over the array, one row per element.
    ///
    /// The input is always wrapped first: the expression reads the list column,
    /// and the input's own projection may have dropped or renamed it. The join
    /// is a `CROSS JOIN LATERAL UNNEST(…)`, whose column Postgres and DuckDB
    /// both call `unnest`; the output row names it `value`, which is what the
    /// checker's `merge ?r { value = a }` promised.
    fn lower_unnest(&mut self, r: &Rel, list: &IrExpr) -> Result<Stage, String> {
        let mut st = self.rel(r)?;
        // The lateral reads the list column, so it has to be in scope of the
        // same `FROM`: an identity projection needs no derived table, and the
        // join is one clause cheaper. Anything that changes the rows *after*
        // the projection — a `DISTINCT`, paging, or a grouping whose result the
        // lateral would have to read — keeps the wrap, because the lateral then
        // has to run after it.
        let identity = st
            .items
            .iter()
            .all(|(_, e)| matches!(e, Expr::Column { .. }))
            && !st.distinct
            && !st.has_agg
            && !st.has_win
            && st.limit.is_none()
            && st.offset.is_none();
        if !identity {
            let inner = st;
            let names = inner.names();
            let input_alias = self.alias();
            st = Stage::new(
                TableSource::Subquery {
                    query: Box::new(Statement::Select(inner.into_statement())),
                    alias: Some(input_alias.clone()),
                    alias_quote_style: QuoteStyle::None,
                },
                names
                    .iter()
                    .map(|n| (n.clone(), col(Some(&input_alias), n)))
                    .collect(),
            );
        }
        let expr = st.resolve(list)?;
        let alias = self.alias();
        // Trino's `UNNEST` is already a lateral table function when it is the
        // right side of a CROSS JOIN: `CROSS JOIN UNNEST(xs) AS u(value)`. The
        // alias's column list is the one part sqlglot cannot build, so the
        // backend leaves a marked table function and `dialect::finalize` adds
        // the `(value)` once it can see the alias.
        if matches!(
            self.dialect,
            Dialect::Trino | Dialect::Presto | Dialect::Athena
        ) {
            st.joins.push(JoinClause {
                join_type: JoinType::Cross,
                table: TableSource::TableFunction {
                    name: "CAGARA_UNNEST".into(),
                    args: vec![expr],
                    alias: Some(alias.clone()),
                    alias_quote_style: QuoteStyle::None,
                },
                on: None,
                using: vec![],
            });
            st.items.push(("value".into(), col(Some(&alias), "value")));
            return Ok(st);
        }
        // BigQuery spells this `CROSS JOIN UNNEST(xs) AS value`, and the alias
        // names the element column directly, so no column list is needed.
        if matches!(self.dialect, Dialect::BigQuery) {
            st.joins.push(JoinClause {
                join_type: JoinType::Cross,
                table: TableSource::Unnest {
                    expr: Box::new(expr),
                    alias: Some("value".into()),
                    alias_quote_style: QuoteStyle::None,
                    with_offset: false,
                },
                on: None,
                using: vec![],
            });
            st.items.push(("value".into(), col(None, "value")));
            return Ok(st);
        }
        // Spark's generator is a `LATERAL VIEW`, a clause after the FROM items
        // rather than a join. The marker sits where a cross join would and
        // `finalize` turns it into the clause; `has_generator` keeps a later
        // join from putting its JOIN after the LATERAL VIEW.
        if matches!(self.dialect, Dialect::Spark | Dialect::Databricks) {
            st.joins.push(JoinClause {
                join_type: JoinType::Cross,
                table: TableSource::TableFunction {
                    name: "CAGARA_LATERAL_VIEW".into(),
                    args: vec![expr],
                    alias: Some(alias.clone()),
                    alias_quote_style: QuoteStyle::None,
                },
                on: None,
                using: vec![],
            });
            st.items.push(("value".into(), col(Some(&alias), "value")));
            st.has_generator = true;
            return Ok(st);
        }
        // ClickHouse spells this `ARRAY JOIN xs AS value`: a clause, not a
        // table source. The marker is a cross join while the AST is built and
        // `finalize` turns it into the clause; ClickHouse accepts an ARRAY JOIN
        // after the joins and before WHERE, which is where the marker sits.
        if matches!(self.dialect, Dialect::ClickHouse) {
            st.joins.push(JoinClause {
                join_type: JoinType::Cross,
                table: TableSource::TableFunction {
                    name: "CAGARA_ARRAY_JOIN".into(),
                    args: vec![expr],
                    alias: None,
                    alias_quote_style: QuoteStyle::None,
                },
                on: None,
                using: vec![],
            });
            st.items.push(("value".into(), col(None, "value")));
            return Ok(st);
        }
        // A lateral *subquery* rather than a lateral table function: the two
        // engines name a bare `UNNEST(…) AS t2`'s column differently (PostgreSQL
        // calls it `t2`, DuckDB `unnest`), and a projection inside names it once.
        let unnest = Stage::new(
            TableSource::Unnest {
                expr: Box::new(expr),
                alias: None,
                alias_quote_style: QuoteStyle::None,
                with_offset: false,
            },
            vec![("value".to_string(), col(None, "unnest"))],
        );
        let lateral = TableSource::Lateral {
            source: Box::new(TableSource::Subquery {
                query: Box::new(Statement::Select(unnest.into_statement())),
                alias: Some(alias.clone()),
                alias_quote_style: QuoteStyle::None,
            }),
        };
        st.joins.push(JoinClause {
            join_type: JoinType::Cross,
            table: lateral,
            on: None,
            using: vec![],
        });
        st.items
            .push(("value".to_string(), col(Some(&alias), "value")));
        Ok(st)
    }

    fn lower_select(&mut self, r: &Rel, fs: &[(String, IrExpr)]) -> Result<Stage, String> {
        let st = self.rel(r)?;
        self.select_clause(st, fs)
    }

    /// One `select` applied to a stage that is already lowered.
    ///
    /// Split out of `lower_select` for the peel in `rel_peeled`, which re-applies a
    /// run of clauses without going back through `rel` for each.
    fn select_clause(&mut self, mut st: Stage, fs: &[(String, IrExpr)]) -> Result<Stage, String> {
        let new_win = fs
            .iter()
            .any(|(_, e)| e.any(&|x| matches!(x, IrExpr::Win(..))));
        let barrier = self.shadows_a_sort_key(&st, fs)
            || (st.needs_barrier(Fuse::Project, new_win) && !st.keeps_every_column(fs));
        if barrier {
            st = self.wrap(st);
        }
        let items = fs
            .iter()
            .map(|(n, e)| Ok((n.clone(), st.resolve(e)?)))
            .collect::<Result<_, String>>()?;
        let before = st.items.clone();
        st.set_items(items, new_win);
        self.retarget_order(&mut st, &before);
        Ok(st)
    }

    /// Re-aim a sort key after the stage's items changed.
    ///
    /// A sort key is written as the *output* name it names, because SQL resolves a
    /// bare `ORDER BY name` to an output alias before a base column — that is what
    /// makes `select { id = .a, a = .id } & order [asc .id]` order by the output
    /// `id` rather than by the base `a`. But the name is only an output alias while
    /// the select list still has it, and a later stage can take it away or give it
    /// to a different column. Three outcomes, in this order:
    ///
    /// | after the change | the key becomes |
    /// |---|---|
    /// | the name still selects the same column | unchanged |
    /// | the name now selects something else, and the FROM has an alias | `alias.name` |
    /// | the name is gone, or there is no alias to qualify with | the expression the name had before |
    ///
    /// The third row is the one that is easy to miss: `prefix "x_" & order [asc
    /// .x_id] & select { a = .x_id }` emitted `ORDER BY x_id` against a FROM with no
    /// such column, because `x_id` was an output alias of the stage the order was
    /// written on and not of the one that printed it.
    fn retarget_order(&mut self, st: &mut Stage, before: &[(String, Expr)]) {
        let alias = match &st.from {
            sqlglot_rust::ast::TableSource::Subquery { alias, .. } => alias.clone(),
            _ => None,
        };
        for k in &mut st.order_by {
            let Expr::Column {
                name, table: None, ..
            } = &k.expr
            else {
                continue;
            };
            let original = before.iter().find(|(output, _)| output == name);
            if let Some((_, value)) = st.items.iter().find(|(output, _)| output == name) {
                if original.map_or(&k.expr, |(_, old)| old) == value {
                    continue;
                }
                if let Some(alias) = &alias {
                    k.expr = col(Some(alias), name);
                    continue;
                }
            }
            if let Some((_, old)) = original {
                k.expr = old.clone();
            }
        }
    }

    /// Would folding `fs` into `st` change what one of `st`'s sort keys means?
    ///
    /// A sort key was resolved to an expression over the stage's *input* columns,
    /// and a bare column key is written as that column's name. Once the projection
    /// shares the same `SELECT`, an `ORDER BY name` binds to the *output* `name`
    /// when there is one — so a projection that puts a different column under a
    /// name a sort key uses changes the ordering. `select { name = .id }` under
    /// `order [asc .name]` is exactly that. If the old alias is dropped, also
    /// check the source name that `retarget_order` would use in its place.
    fn shadows_a_sort_key(&self, st: &Stage, fs: &[(String, IrExpr)]) -> bool {
        st.order_by.iter().any(|k| {
            let Expr::Column {
                name, table: None, ..
            } = &k.expr
            else {
                return false;
            };
            let field = |output: &str| fs.iter().find(|(field, _)| field == output);
            let replacement = field(name).or_else(|| match st.item(name).ok()? {
                Expr::Column {
                    table: None,
                    name: source,
                    ..
                } => field(&source),
                _ => None,
            });
            replacement.is_some_and(
                |(_, value)| !matches!(value, IrExpr::Col(Side::Single, column) if column == name),
            )
        })
    }

    fn lower_update(&mut self, r: &Rel, fs: &[(String, IrExpr)]) -> Result<Stage, String> {
        let st = self.rel(r)?;
        self.update_clause(st, fs)
    }

    /// One `update` applied to a stage that is already lowered.
    ///
    /// Split out of `lower_update` so the peel in `rel_peeled` can re-apply a run
    /// of them without going back through `rel` for each — which is what made
    /// every `update` cost a stack frame and a level of `MAX_LOWER_DEPTH`.
    fn update_clause(&mut self, mut st: Stage, fs: &[(String, IrExpr)]) -> Result<Stage, String> {
        // Like `select`, but the input's columns are kept in place:
        // each updated name takes the new expression, and a name the
        // input does not have is appended. An unlisted column is
        // passed through as itself.
        let new_win = fs
            .iter()
            .any(|(_, e)| e.any(&|x| matches!(x, IrExpr::Win(..))));
        if st.needs_barrier(Fuse::Project, new_win) || self.shadows_a_sort_key(&st, fs) {
            st = self.wrap(st);
        }
        let input: Vec<(String, ())> = st.names().into_iter().map(|c| (c, ())).collect();
        let out = cagara_hir::schema::merge_columns(&input, fs)?;
        let mut items = Vec::with_capacity(out.len());
        for name in out {
            let e = match fs.iter().find(|(n, _)| *n == name) {
                Some((_, e)) => st.resolve(e)?,
                None => st.item(&name)?,
            };
            items.push((name, e));
        }
        let before = st.items.clone();
        st.set_items(items, new_win);
        self.retarget_order(&mut st, &before);
        Ok(st)
    }

    fn lower_omit(&mut self, r: &Rel, key: &str) -> Result<Stage, String> {
        let st = self.rel(r)?;
        self.omit_clause(st, key)
    }

    /// One `omit` applied to a stage that is already lowered.
    fn omit_clause(&mut self, mut st: Stage, key: &str) -> Result<Stage, String> {
        if st.needs_barrier(Fuse::Omit, false) {
            st = self.wrap(st);
        }
        let before = st.items.clone();
        st.items.retain(|(n, _)| n != key);
        // A sort key on the dropped output column must keep pointing at the
        // expression that column held, or at the source column it named.
        // Dropping the select item alone leaves a bare `ORDER BY name` that
        // either dangles or resolves to a different base column.
        self.retarget_order(&mut st, &before);
        Ok(st)
    }

    fn lower_prefix(&mut self, r: &Rel, affix: &str) -> Result<Stage, String> {
        let st = self.rel(r)?;
        Ok(self.rename_all(st, affix, true))
    }

    fn lower_suffix(&mut self, r: &Rel, affix: &str) -> Result<Stage, String> {
        let st = self.rel(r)?;
        Ok(self.rename_all(st, affix, false))
    }

    fn lower_agg(&mut self, r: &Rel, fs: &[(String, IrExpr)]) -> Result<Stage, String> {
        let mut st = self.rel(r)?;
        // `distinct` must dedupe the input rows before they are counted
        // or grouped, so it cannot fold into this stage.
        if st.needs_barrier(Fuse::Aggregate, false) {
            st = self.wrap(st);
        }
        st.order_by.clear();
        // Keys in discovery order, each marked with the subtotal shape it asks
        // for. `group` and `rollup` are the same clause with a different reach:
        // `GROUP BY ROLLUP(a, b)` is `{(a,b), (a), ()}`, so the shape belongs to
        // the stage's key list, not to the expression.
        let mut keys: Vec<(Option<GroupingShape>, &IrExpr)> = Vec::new();
        for (_, e) in fs {
            collect_groups(e, &mut keys);
        }
        let has_aggfn = fs
            .iter()
            .any(|(_, e)| e.any(&|x| matches!(x, IrExpr::Agg(..))));
        if keys.is_empty() && !has_aggfn {
            // Only constants: force exactly one output row.
            st.items = vec![(
                "cagara_n".into(),
                crate::stage::template("COUNT(*)", vec![])?,
            )];
            st.has_agg = true;
            st = self.wrap(st);
        } else {
            // Plain keys first, then one `ROLLUP`/`CUBE` per shape: a plain key
            // beside a rollup groups *within* it — `GROUP BY x, ROLLUP(a, b)` is
            // `{(x,a,b), (x,a), (x)}` — which is only the meaning if it comes
            // first in the clause.
            let mut plain: Vec<Expr> = Vec::new();
            let mut marked: Vec<(GroupingShape, Vec<Expr>)> = Vec::new();
            for (shape, k) in &keys {
                let e = st.resolve(k)?;
                match shape {
                    None => plain.push(e),
                    Some(shape) => match marked.iter_mut().find(|(s, _)| s == shape) {
                        Some((_, list)) => list.push(e),
                        None => marked.push((*shape, vec![e])),
                    },
                }
            }
            // A constant key does not split groups, and SQL reads
            // `GROUP BY 2` as a position (and rejects `GROUP BY 'x'`).
            // Dropping every key would turn "no rows in, no rows out"
            // into one row, which HAVING keeps.
            let mut group_by: Vec<Expr> = plain.into_iter().filter(|k| !is_literal(k)).collect();
            for (shape, keys) in marked {
                group_by.push(match shape {
                    GroupingShape::Rollup => Expr::Rollup { exprs: keys },
                    GroupingShape::Cube => Expr::Cube { exprs: keys },
                });
            }
            st.group_by = group_by;
            if st.group_by.is_empty() && !has_aggfn {
                // Only constant keys: any one input row represents the constant
                // group, and an empty input has no group, so `LIMIT 1` says both
                // without a `HAVING`. `HAVING COUNT(*) > 0` would say the same
                // rows but is rejected outright — "HAVING clause on a
                // non-aggregate query" — when the projection has no aggregate
                // function, which is exactly this case.
                st.limit = Some(1);
            } else {
                if st.group_by.is_empty() && !keys.is_empty() {
                    // Dropping the last key makes this a global aggregate.
                    // Suppress its result on empty input.
                    st.having = Some(crate::stage::template("COUNT(*) > 0", vec![])?);
                }
                st.has_agg = true;
            }
        }
        let items = fs
            .iter()
            .map(|(n, e)| Ok((n.clone(), st.resolve(e)?)))
            .collect::<Result<_, String>>()?;
        st.set_items(items, false);
        Ok(st)
    }

    /// `markExists q on` — the row plus an `exists` column.
    ///
    /// The `EXISTS` is `semiJoin`'s, only as a *value*: both sides are qualified
    /// the same way (which is what makes `.>x` readable inside the subquery) and
    /// the predicate becomes the subquery's `WHERE`. The input is passed through
    /// `join_input` because the outer reference has to be a *qualified* column —
    /// a bare `id` inside the subquery would resolve to the subquery's own table.
    fn lower_mark_exists(
        &mut self,
        input: &Rel,
        right: &Rel,
        on: &IrExpr,
    ) -> Result<Stage, String> {
        // ClickHouse resolves a subquery in its own scope: a reference to an
        // outer column is "only supported for constants and CTE", so the
        // `EXISTS` this lowers to is rejected at the server. There is no portable
        // rewrite for an arbitrary predicate (the exact one is a `JOIN`), so the
        // construct is refused rather than emitted.
        if self.dialect == sqlglot_rust::Dialect::ClickHouse {
            return Err(
                "ClickHouse has no correlated subqueries, which `markExists` (and so \
                 `semiJoin`/`antiJoin`) lowers to; write `innerJoin` and `distinct`, \
                 or `antiJoin` as a `leftJoin` filtered on the null-extended side"
                    .into(),
            );
        }
        let outer_stage = self.rel(input)?;
        let inner_stage = self.rel_beside(right)?;
        let outer = self.join_input(outer_stage, true, false);
        let inner = self.join_input(inner_stage, true, false);
        let predicate = lower_expr(on, &|side, n| match side {
            Side::Left => item(&outer.items, n),
            Side::Right => item(&inner.items, n),
            Side::Single => Err(format!("`markExists` needs `.<{n}` or `.>{n}`")),
        })?;
        let mut subquery = Stage::new(inner.from, inner.items);
        subquery.joins = inner.joins;
        subquery.wheres = inner.wheres;
        subquery.wheres.push(predicate);
        let exists = Expr::Exists {
            subquery: Box::new(sqlglot_rust::Statement::Select(subquery.into_statement())),
            negated: false,
        };
        // `join_input` wraps whatever it cannot inline, so the rebuilt stage is a
        // plain projection over an already-qualified source: nothing of the
        // input's own flags survives, and nothing should — a `limit`, a `distinct`
        // or an aggregate is inside the derived table it wrapped.
        let mut st = Stage::new(outer.from, outer.items);
        st.joins = outer.joins;
        st.wheres = outer.wheres;
        // The column *replaces* one of that name, which is what the row type says
        // (`RowType::with`) and what the prelude promises. Appending instead left
        // two items called `exists` and every later reader took the first — so
        // `& markExists u p & markExists u q & select { a = .exists }` answered
        // `p`'s question and threw `q`'s away, silently.
        match st.items.iter_mut().find(|(n, _)| n == "exists") {
            Some(slot) => slot.1 = exists,
            None => st.items.push(("exists".into(), exists)),
        }
        Ok(st)
    }

    fn lower_order(&mut self, r: &Rel, ks: &[(IrExpr, bool)]) -> Result<Stage, String> {
        let mut st = self.rel(r)?;
        // Sorting belongs outside the dedup: a DISTINCT query may
        // order only by its own select list, and an emulated NULLS
        // LAST key cannot appear there.
        if st.needs_barrier(Fuse::Sort, false) {
            st = self.wrap(st);
        }
        let mut order = Vec::new();
        for (k, asc) in ks {
            let expr = self.sort_key(&st, k)?;
            // A constant sorts nothing, and `ORDER BY 1` is a position.
            // NULLs sort last in either direction; `dialect` spells
            // that per target.
            if !is_literal(&expr) {
                order.push(OrderByItem {
                    expr,
                    ascending: *asc,
                    nulls_first: Some(false),
                });
            }
        }
        // A second `order` sorts rows that are already sorted, so its own keys
        // lead and the earlier ones become tiebreakers: `order [asc a] & order [asc b]`
        // is `ORDER BY b, a`. Replacing them instead made the first `order`
        // silently dead — the same shape as `limit` and `offset` disagreeing
        // about which one runs first.
        let mut merged = order;
        for key in st.order_by.drain(..) {
            if !merged.iter().any(|k| k.expr == key.expr) {
                merged.push(key);
            }
        }
        st.order_by = merged;
        Ok(st)
    }

    /// The expression a sort key is written as.
    ///
    /// A bare column names one of the stage's *output* columns, so it is written
    /// as that name. Resolving it to the item's expression instead is what the
    /// rest of the lowerer does, and it is wrong here: `select { id = .a, a = .id }`
    /// puts `a` in the select list as an alias for a different column, and a
    /// resolved `ORDER BY a` then binds to that alias — ordering by `id` where the
    /// key asked for `a`. Only the renaming case is rewritten; when the item is
    /// the column of the same name the two spellings are the same text.
    fn sort_key(&mut self, st: &Stage, k: &IrExpr) -> Result<Expr, String> {
        let expr = st.resolve(k)?;
        // A key that names one of this stage's **output** columns is written as
        // that name, whatever its expression is.
        //
        // Resolving it to the expression instead is what the rest of the lowerer
        // does, and it is wrong here for two reasons. The smaller one is the one
        // this used to handle: `select { id = .a, a = .id }` puts `a` in the select
        // list as an alias for a different column, so a resolved `ORDER BY a` binds
        // to that alias and orders by `id`.
        //
        // The larger one is that repeating an expression can *re-bind names inside
        // it*. `agg { k = group .k, n = countOf .n, m = count } & update { r =
        // toFloat .n / toFloat .m } & order [desc .r]` resolved the key to
        // `COUNT(n) / COUNT(*)`, and pasted it after a select list that aliases
        // `COUNT(n)` **as** `n`: on an engine that resolves `ORDER BY` against the
        // output names first — Trino/Hetu does — the `n` in `COUNT(n)` becomes that
        // alias, the query reads `COUNT(COUNT(n))`, and the engine rejects it with
        // a nested-aggregate error that names no Cagara line.
        //
        // Writing the name avoids both, and it is the standard reading: `ORDER BY`
        // on an output name is what every engine in the family implements.
        if let IrExpr::Col(Side::Single, name) = k {
            // A key naming a **constant** output is dropped by the caller, and
            // rewriting it to that name here would bring it back as a real key
            // (`ORDER BY b` where `b` is `1`), which is a different query.
            if let Some((_, value)) = st.items.iter().find(|(n, _)| n == name) {
                // The stored item may be a qualified column (`t2.name`). Replacing
                // it with the bare output name is right for the alias case this
                // rule is about and wrong for a join, where `name` alone is
                // ambiguous — so a qualified item is left as it is.
                if !is_literal(value) && !has_qualified_column(value) {
                    return Ok(col(None, name));
                }
            }
        }
        // A computed key whose expression *is* one of this stage's items is written
        // as that item's name too — but only when doing so cannot lose a table
        // qualifier. `t2.name` and `name` are the same column in a single-table
        // stage and different ones in a join, so a qualified column keeps its
        // qualification and the expression is left alone.
        if !is_literal(&expr) && !has_qualified_column(&expr) {
            if let Some(name) = st.sort_output_name(&expr) {
                return Ok(col(None, name));
            }
        }
        Ok(expr)
    }

    fn lower_limit(&mut self, r: &Rel, n: &i64) -> Result<Stage, String> {
        let mut st = self.rel(r)?;
        if st.needs_barrier(Fuse::Limit, false) {
            st = self.wrap(st);
        }
        st.limit = Some(*n);
        Ok(st)
    }

    fn lower_offset(&mut self, r: &Rel, n: &i64) -> Result<Stage, String> {
        let mut st = self.rel(r)?;
        if st.needs_barrier(Fuse::Offset, false) {
            st = self.wrap(st);
        }
        st.offset = Some(*n);
        Ok(st)
    }

    /// The innermost `At` of `r` itself, without descending into its inputs.
    ///
    /// A stage's own location is on the `At` that wraps *it*, and `rel` has already
    /// restored the outer one by the time a check inside a `lower_*` runs. This
    /// recovers it from the node the check is about.
    fn loc_of(r: &Rel) -> Option<cagara_hir::ir::Loc> {
        match r {
            Rel::At(loc, _) => Some(*loc),
            _ => None,
        }
    }

    fn lower_distinct(&mut self, r: &Rel) -> Result<Stage, String> {
        let mut st = self.rel(r)?;
        if st.needs_barrier(Fuse::Distinct, false) {
            st = self.wrap(st);
        }
        // A pending sort whose key the projection dropped cannot survive a
        // `DISTINCT`: SQL refuses `SELECT DISTINCT a … ORDER BY b`, and
        // carrying `b` into the select list would dedupe on `(a, b)` — a
        // different query whose answer keeps rows the user asked to merge.
        // Both readings are wrong, so the pair is refused rather than quietly
        // resolved one way.
        if st
            .order_by
            .iter()
            .any(|key| st.sort_output_name(&key.expr).is_none())
        {
            // The location is already set here: `rel` restored it on success, so
            // this stage's own `At` was consumed below. Re-enter it from the node
            // being lowered, which is where the reader wrote `distinct`.
            self.loc = Self::loc_of(r).or(self.loc);
            return Err(concat!(
                "`distinct` cannot follow an `order` on an expression the output row no ",
                "longer has: order the deduplicated result instead, or keep that expression ",
                "in the projection"
            )
            .to_string());
        }
        st.distinct = true;
        if !st.order_by.is_empty() {
            // `order` before `distinct`: dedupe inside the derived
            // table, sort outside it (see `Rel::Order`). This is not a
            // `Fuse` rule: the stage's own pending sort, not an incoming
            // clause, forces the wrap.
            st = self.wrap(st);
        }
        Ok(st)
    }

    fn lower_join(
        &mut self,
        kind: &JoinKind,
        left: &Rel,
        right: &Rel,
        on: &IrExpr,
    ) -> Result<Stage, String> {
        // `can_place` says a side's filters may leave its input and be
        // placed by the caller. Only an inner join may do that: a
        // filter there changes only which rows match, and both sides
        // are discarded equally, so it does not matter which side of
        // the join it sits on.
        //
        // Every other kind keeps each side's filters in that side's
        // derived table, because a join input is a *relation* and its
        // filter decides which rows it contributes. Hoisting is wrong
        // in both directions:
        //
        //   * into ON widens the input back to the unfiltered
        //     relation. `orders & rightJoin (users & where (.id > 1))`
        //     would regain user 1 as an unmatched right row, and
        //     `orders & fullJoin (users & where (.id > 2))` would
        //     regain users 1 and 2.
        //   * into WHERE drops the null-extended rows. For a right
        //     join, `WHERE t1.amount > 4.5` removes not only the left
        //     rows that fail it but also every row where the left side
        //     is NULL — that is, the unmatched right rows the join
        //     exists to keep.
        //
        //   kind   left_ok  right_ok
        //   inner  true     true
        //   left   false    false
        //   right  false    false
        //   full   false    false
        let (left_ok, right_ok) = match kind {
            JoinKind::Inner => (true, true),
            JoinKind::Left | JoinKind::Right | JoinKind::Full => (false, false),
        };
        // Sides whose unmatched rows are kept with NULLs for the other.
        let (left_null, right_null) = match kind {
            JoinKind::Inner => (false, false),
            JoinKind::Left => (false, true),
            JoinKind::Right => (true, false),
            JoinKind::Full => (true, true),
        };
        let l = self.rel(left)?;
        // The right input is lowered beside the left spine, not as part of it:
        // it becomes its own `SELECT` and has its own stage budget.
        let r = self.rel_beside(right)?;
        let l = self.join_input(l, left_ok, left_null);
        // The right input must be a single table or derived table.
        let r = match self.join_input(r, right_ok, right_null) {
            ji if ji.joins.is_empty() => ji,
            ji => self.rewrap(ji),
        };
        let pred = lower_expr(on, &|side, n| match side {
            Side::Left => item(&l.items, n),
            Side::Right => item(&r.items, n),
            Side::Single => Err(format!("join predicates need `.<{n}` or `.>{n}`")),
        })?;
        // The output is the left columns plus the right ones the left does not
        // already have. Reshaping a side before the join (`select`, `update`) is
        // what makes an overlapping name expressible; the join itself is not a
        // place to rename columns.
        let items = cagara_hir::rules::join_columns(&l.items, &r.items);
        let mut wheres = l.wheres;
        // Only an inner join can have extracted filters to place, and
        // there either side may go to WHERE. For every other kind both
        // sides keep their filters in a derived table, so `r.wheres`
        // is empty and the predicate stands alone.
        let on = match kind {
            JoinKind::Inner => {
                wheres.extend(r.wheres);
                pred
            }
            _ if r.wheres.is_empty() => pred,
            _ => and_all(std::iter::once(pred).chain(r.wheres)).expect("non-empty"),
        };
        let mut st = Stage::new(l.from, items);
        st.joins = l.joins;
        st.wheres = wheres;
        let join_type = match kind {
            JoinKind::Inner => JoinType::Inner,
            JoinKind::Left => JoinType::Left,
            JoinKind::Right => JoinType::Right,
            JoinKind::Full => JoinType::Full,
        };
        st.joins.push(JoinClause {
            join_type,
            table: r.from,
            on: Some(on),
            using: vec![],
        });
        Ok(st)
    }

    fn lower_set(&mut self, kind: &SetKind, left: &Rel, right: &Rel) -> Result<Stage, String> {
        // Both branches are siblings of the enclosing pipeline, not its
        // continuation: each becomes a `SELECT` on its own side of the set
        // operator, so each gets its own stage budget.
        let left = self.rel_beside(left)?;
        let right = self.rel_beside(right)?;
        let names = left.names();
        let op = match kind {
            SetKind::Union => SetOperationType::Union,
            SetKind::UnionAll => SetOperationType::Union,
            SetKind::Intersect => SetOperationType::Intersect,
            SetKind::Except => SetOperationType::Except,
        };
        let all = matches!(kind, SetKind::UnionAll);
        let stmt = Statement::SetOperation(SetOperationStatement {
            comments: vec![],
            op,
            all,
            left: Box::new(self.branch(left)),
            right: Box::new(self.branch(right)),
            order_by: vec![],
            limit: None,
            offset: None,
            query_options: None,
        });
        let alias = self.alias();
        Ok(Stage::new(
            TableSource::Subquery {
                query: Box::new(stmt),
                alias: Some(alias.clone()),
                alias_quote_style: QuoteStyle::None,
            },
            names
                .iter()
                .map(|n| (n.clone(), col(Some(&alias), n)))
                .collect(),
        ))
    }

    /// One branch of a set operation. A branch that carries its own LIMIT,
    /// OFFSET or ORDER BY cannot be written as a bare SELECT: the set operator's
    /// own tail would apply to the whole operation instead, and
    /// `SELECT ... LIMIT 3 UNION SELECT ... LIMIT 2` is rejected by every engine
    /// while `SELECT ... ORDER BY x UNION SELECT ...` is rejected by SQLite with
    /// "ORDER BY clause should come after UNION not before". Put such a branch
    /// behind a derived table, which is portable. A branch with none of the three
    /// is emitted as is, so the common case stays flat.
    fn branch(&mut self, st: Stage) -> Statement {
        if st.limit.is_none() && st.offset.is_none() && st.order_by.is_empty() {
            return Statement::Select(st.into_statement());
        }
        let alias = self.alias();
        let names = st.names();
        let inner = Statement::Select(st.into_statement());
        let outer = Stage::new(
            TableSource::Subquery {
                query: Box::new(inner),
                alias: Some(alias.clone()),
                alias_quote_style: QuoteStyle::None,
            },
            names
                .iter()
                .map(|n| (n.clone(), col(Some(&alias), n)))
                .collect(),
        );
        Statement::Select(outer.into_statement())
    }

    /// Is this node worth sharing as a CTE? A leaf table is not (the
    /// reference is as cheap as the CTE would be), and anything used away from
    /// its definition is. `query` adds the one correctness restriction: a node
    /// carrying a pending order stays inline.
    fn is_cte_candidate(&self, rel: &Rel) -> bool {
        if matches!(rel.bare(), Rel::Table { .. }) {
            return false;
        }
        self.counts.iter().any(|u| u.count > 1 && &u.rel == rel)
    }

    fn cte_stage(&self, name: &str, rel: &Rel) -> Result<Stage, String> {
        let columns = cagara_hir::schema::schema(rel)?;
        let table = TableRef {
            catalog: None,
            schema: None,
            name: name.to_string(),
            alias: None,
            temporal: None,
            name_quote_style: ident_style(name),
            alias_quote_style: QuoteStyle::None,
        };
        Ok(Stage::new(
            TableSource::Table(table),
            columns.iter().map(|n| (n.clone(), col(None, n))).collect(),
        ))
    }
}

fn projects_random(rel: &Rel) -> bool {
    let fields = match rel.bare() {
        Rel::Select(_, fields) | Rel::Update(_, fields) | Rel::Agg(_, fields) => fields,
        _ => return false,
    };
    fields.iter().any(|(_, value)| value.any(&|expr| {
        matches!(expr, IrExpr::Tpl(sql, args) if args.is_empty() && sql.eq_ignore_ascii_case("CAGARA_RANDOM()"))
    }))
}

/// The expression of column `n` in a join input, or an internal error: a
/// join predicate may only name columns of the two sides.
fn item(items: &[(String, Expr)], n: &str) -> Result<Expr, String> {
    items
        .iter()
        .find(|(k, _)| k == n)
        .map(|(_, e)| e.clone())
        .ok_or_else(|| format!("internal: join input has no column `{n}`"))
}

/// A node counted for CTE sharing: its shape and how often it occurs.
struct Use {
    rel: Rel,
    count: usize,
}

/// Record every distinct `Rel` shape and how often it occurs.
///
/// Two separately written but identical sub-pipelines occur "twice" and may
/// share one CTE, so the key is [`Rel`]'s structural `PartialEq`. The CTE name
/// map in [`Lowerer`] is keyed by the same relation and the same derived
/// `Hash`/`Eq`, so the sharing decision and the cache cannot disagree.
///
/// An explicit walk, not recursion: the IR is a chain as deep as the program's
/// stage count, and nesting multiplies that past what the parser bounds, so a
/// recursive walk overflowed the stack before lowering could report anything.
fn count_rel(rel: &Rel, uses: &mut Vec<Use>) {
    let mut stack = vec![rel];
    while let Some(r) = stack.pop() {
        match uses.iter_mut().find(|u| &u.rel == r) {
            Some(u) => u.count += 1,
            None => uses.push(Use {
                rel: r.clone(),
                count: 1,
            }),
        }
        stack.extend(r.children());
    }
}

/// Does this relation carry a sort stage anywhere below it?
///
/// A sort inside a CTE body does not order the outer query: SQL guarantees no
/// order for a derived table or a CTE result. Until the CTE reference can
/// carry the order back out, a shared node with an order stays inline so every
/// caller continues to see the order its pipeline states.
fn has_order(rel: &Rel) -> bool {
    let mut stack = vec![rel];
    while let Some(r) = stack.pop() {
        if matches!(r.bare(), Rel::Order(..)) {
            return true;
        }
        stack.extend(r.children());
    }
    false
}

/// Every table named in the query, walked without recursion for the same
/// reason as [`count_rel`].
fn collect_tables(rel: &Rel, tables: &mut HashSet<String>) {
    let mut stack = vec![rel];
    while let Some(r) = stack.pop() {
        if let Rel::Table { name, .. } = r {
            tables.insert(name.clone());
        }
        stack.extend(r.children());
    }
}

/// A join input: its FROM source (plus joins when it is an earlier join),
/// output columns as qualified expressions, and filters still to place.
struct JoinInput {
    from: TableSource,
    joins: Vec<JoinClause>,
    items: Vec<(String, Expr)>,
    wheres: Vec<Expr>,
}

impl Lowerer {
    /// Put a multi-table join input behind a derived table.
    fn rewrap(&mut self, ji: JoinInput) -> JoinInput {
        let mut st = Stage::new(ji.from, ji.items);
        st.joins = ji.joins;
        st.wheres = ji.wheres;
        self.derived(st)
    }
}

/// A bare `SELECT` with a fixed item list and an optional `WHERE`.
fn literal_select(items: Vec<SelectItem>, filter: Option<Expr>) -> SelectStatement {
    SelectStatement {
        comments: vec![],
        ctes: vec![],
        distinct: false,
        top: None,
        columns: items,
        from: None,
        joins: vec![],
        where_clause: filter,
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

/// The SQL a `values` column's declared type is cast to.
///
/// `maybe` is a nullability, not a SQL type, so a nullable column casts to its
/// element type. A list is an array of the element's type. The compiler
/// rejects a non-concrete column, so `Unknown` is unreachable here; it maps to
/// `TEXT` rather than inventing a type.
fn sql_type(ty: &ScalarType) -> sqlglot_rust::ast::DataType {
    use sqlglot_rust::ast::DataType;
    match ty {
        ScalarType::Int => DataType::BigInt,
        ScalarType::Float => DataType::Double,
        ScalarType::String => DataType::Varchar(None),
        ScalarType::Bool => DataType::Boolean,
        ScalarType::Date => DataType::Date,
        ScalarType::Timestamp => DataType::Timestamp {
            precision: None,
            with_tz: false,
        },
        ScalarType::Decimal { precision, scale } => DataType::Decimal {
            precision: Some(*precision),
            scale: Some(*scale),
        },
        ScalarType::Json => DataType::Json,
        ScalarType::Maybe(inner) => sql_type(inner),
        ScalarType::List(inner) => DataType::Array(Some(Box::new(sql_type(inner)))),
        ScalarType::Unknown => DataType::Text,
    }
}

/// Does `ty` contain a `list` anywhere (`list a`, `maybe (list a)`, …)?
fn contains_list(ty: &ScalarType) -> bool {
    match ty {
        ScalarType::List(_) => true,
        ScalarType::Maybe(inner) => contains_list(inner),
        _ => false,
    }
}

/// Cast one `values` field when its literal's natural type is not the
/// column's.
///
/// The checker already proved the value fits the column; this places the type
/// in the SQL. A `nothing` has no type at all, so it needs the cast. A string
/// the checker accepted as a `date` is still a string literal in SQL and is
/// cast too. A template (`toDate …`, `just …`) already carries its type and is
/// left as written.
fn values_cast(expr: Expr, value: &IrExpr, ty: &ScalarType) -> Expr {
    let natural = match value {
        IrExpr::Lit(IrLit::Int(_)) => Some(ScalarType::Int),
        IrExpr::Lit(IrLit::Float(_)) => Some(ScalarType::Float),
        IrExpr::Lit(IrLit::Str(_)) => Some(ScalarType::String),
        IrExpr::Lit(IrLit::Bool(_)) => Some(ScalarType::Bool),
        IrExpr::Lit(IrLit::Null) => None,
        _ => return expr,
    };
    let base = match ty {
        ScalarType::Maybe(inner) => inner.as_ref(),
        other => other,
    };
    if natural.as_ref() == Some(base) || matches!(base, ScalarType::List(_)) {
        return expr;
    }
    Expr::Cast {
        expr: Box::new(expr),
        data_type: sql_type(base),
    }
}

fn collect_groups<'a>(e: &'a IrExpr, out: &mut Vec<(Option<GroupingShape>, &'a IrExpr)>) {
    match e {
        IrExpr::Group(k) => {
            push_group(None, k, out);
            return;
        }
        IrExpr::Grouping(shape, k) => {
            push_group(Some(*shape), k, out);
            return;
        }
        _ => {}
    }
    for c in e.children() {
        collect_groups(c, out);
    }
}

/// Add a key once. A key repeated with a *different* shape keeps both: `rollup
/// .a` beside `group .a` is a mistake the checker's row equation catches, and
/// silently folding one into the other would hide it here.
fn push_group<'a>(
    shape: Option<GroupingShape>,
    k: &'a IrExpr,
    out: &mut Vec<(Option<GroupingShape>, &'a IrExpr)>,
) {
    if !out.iter().any(|(s, x)| *s == shape && *x == k) {
        out.push((shape, k));
    }
}

/// A bare literal, which SQL may read as a column position.
/// Is this expression NULL whenever the row it reads is absent?
///
/// A join input that may be null-extended can only be inlined when every column it
/// computes would be NULL on an unmatched row — otherwise the derived table is what
/// makes the computation happen *after* the null extension, and inlining it would
/// compute on NULLs and produce a value where the join promises NULL:
///
/// ```text
/// LEFT JOIN (SELECT user_id, amt * 2 AS x FROM orders)   -- inline-able: NULL * 2 is NULL
/// LEFT JOIN (SELECT user_id, coalesce 0 amt AS x …)      -- not: 0 is not NULL
/// ```
///
/// The property is decided structurally. A column is NULL when absent; a literal
/// never is; a binary operator that propagates NULL (arithmetic, comparison,
/// concatenation) is NULL when *either* side is; a function call is not assumed to
/// be, because `coalesce`, `ifnull` and their relatives exist and the template text
/// is all this layer sees.
fn null_propagating(e: &Expr) -> bool {
    match e {
        Expr::Column { .. } => true,
        Expr::Number(_) | Expr::StringLiteral(_) | Expr::Boolean(_) | Expr::Null => false,
        Expr::Nested(e) => null_propagating(e),
        Expr::Cast { expr, .. } | Expr::TryCast { expr, .. } => null_propagating(expr),
        Expr::BinaryOp { left, right, op } => {
            matches!(
                op,
                BinaryOperator::Plus
                    | BinaryOperator::Minus
                    | BinaryOperator::Multiply
                    | BinaryOperator::Divide
                    | BinaryOperator::Modulo
                    | BinaryOperator::Eq
                    | BinaryOperator::Neq
                    | BinaryOperator::Lt
                    | BinaryOperator::LtEq
                    | BinaryOperator::Gt
                    | BinaryOperator::GtEq
                    | BinaryOperator::Concat
            ) && (null_propagating(left) || null_propagating(right))
        }
        _ => false,
    }
}

/// Does `e` name a column through a table alias?
///
/// A qualified column is only equal to its unqualified spelling in a stage with one
/// input, so a rewrite that drops the qualifier is wrong as soon as a join is
/// involved.
fn has_qualified_column(e: &Expr) -> bool {
    let found = std::cell::Cell::new(false);
    let _ = e.clone().transform(&|x| {
        if matches!(&x, Expr::Column { table: Some(_), .. }) {
            found.set(true);
        }
        x
    });
    found.get()
}

fn is_literal(e: &Expr) -> bool {
    match e {
        Expr::Number(_) | Expr::StringLiteral(_) | Expr::Boolean(_) | Expr::Null => true,
        Expr::Nested(e) => is_literal(e),
        _ => false,
    }
}
