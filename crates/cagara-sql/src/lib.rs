//! SQL backend: validated relational IR to SQL text via sqlglot-rust.

pub mod dialect;
mod emulate;
pub mod intrinsics;
pub mod lower;
pub mod rewrite;
pub mod stage;
mod visit;

pub use sqlglot_rust::Dialect;

use cagara_hir::core::ScalarType;
use cagara_hir::ir::Rel;
use dialect::{support, Cap, Support};
use visit::{any_expr, any_rel, locate};

/// Look up a dialect by name (`ansi`, `postgres`, `duckdb`, ...).
///
/// Upstream recognizes 30 dialects but calls 12 of them *Community*; Cagara
/// exposes the 18 **Official** ones only. An alias still resolves to its listed
/// spelling (`postgresql` → `postgres`, `mssql` → `tsql`), while a Community
/// name (`doris`, `materialize`, `prql`, `tableau`, …) is refused like any other
/// unknown target. The surface stays one list a reader can hold in their head,
/// and a Community dialect cannot become a target by accident through a parser
/// that happens to know its spelling.
pub fn dialect(name: &str) -> Option<Dialect> {
    let d = Dialect::from_str(name)?;
    let canonical = dialect::name(d);
    DIALECT_NAMES.contains(&canonical).then_some(d)
}

/// Every dialect name [`dialect()`] accepts: the upstream **Official** dialects,
/// in the order the upstream enum lists them.
///
/// `sqlglot_rust::Dialect` has no iterator, so a caller that has to *list* the
/// targets — the `--dialect` usage error, the engine-verification table in
/// [`crates/cagara-sql/tests/engines.rs`](../tests/engines.rs) — needs one. This
/// is that one, and it is deliberately smaller than the enum: see [`dialect()`].
pub const DIALECT_NAMES: &[&str] = &[
    "ansi",
    "athena",
    "bigquery",
    "clickhouse",
    "databricks",
    "duckdb",
    "hive",
    "mysql",
    "oracle",
    "postgres",
    "presto",
    "redshift",
    "snowflake",
    "spark",
    "sqlite",
    "starrocks",
    "trino",
    "tsql",
];

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub dialect: Dialect,
    pub pretty: bool,
    /// Run sqlglot's optimizer. Off by default: it folds, simplifies and
    /// pushes predicates, so it is opt-in. The stage-boundary tests in
    /// `tests.rs` pin the cases Cagara relies on (window, LIMIT, aggregate).
    pub optimize: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            dialect: Dialect::Ansi,
            pretty: false,
            optimize: false,
        }
    }
}

/// One bind parameter of a compiled statement, in the order the host supplies
/// them.
///
/// `placeholder` is the target's own spelling (`$1`, `?1`, `@p1`, …); the name
/// and type are what the source declared, so a host can bind by type and a
/// build can report what the statement expects.
#[derive(Debug, Clone, PartialEq)]
pub struct BoundParam {
    pub name: String,
    pub ty: ScalarType,
    pub placeholder: String,
}

/// Compile `rel` for `opts.dialect`, with the message only.
///
/// A caller that has somewhere to put a position — `cagara check`, the CLI's error
/// report, the language server — should call [`compile_located`] instead: a lowering
/// refusal that names `0:0` points at the top of the file rather than at the stage
/// the reader has to change.
pub fn compile(rel: &Rel, opts: Options) -> Result<String, String> {
    compile_located(rel, opts).map_err(|(_, message)| message)
}

/// Compile `rel`, reporting **where** in the source the refusal came from.
///
/// The location is the innermost `Rel::At` the lowering had descended to when it
/// failed, or the node that a dialect check found. It is `None` when nothing in the
/// relation carries a span — an IR built by hand in a test, for instance — and a
/// caller has to say `0:0` then rather than inventing a line.
///
/// # The capability checks
///
/// Each check asks the internal capability table (`dialect::support`) what this target
/// can do with one construct, and the answer has three consequences:
///
/// * *native* or *unverified* — nothing to do; the lowerer writes the construct.
/// * *emulated* — the internal `emulate` pass rewrites it into equivalent SQL before
///   lowering, so the target is handed something it has and the query still means
///   what it says.
/// * *unsupported* — refuse, with a message that names the construct and what to
///   write instead.
///
/// `docs/SQL-DIALECTS.md` is the reader-facing version of that table.
///
/// Every check scans the **whole relation** through the internal `visit` walk, not just the stage
/// the construct happens to be written at. That is not a detail: the first version
/// of these checks inspected a `Select`'s or an `Agg`'s own expressions and stopped,
/// so `… & agg { k = rollup .k, n = count } & agg { total = count }` compiled for
/// SQLite and then failed at the server with `no such function: ROLLUP`. See
/// `visit`'s module documentation.
pub fn compile_located(
    rel: &Rel,
    opts: Options,
) -> Result<String, (Option<cagara_hir::ir::Loc>, String)> {
    compile_inner(rel, opts)
}

/// Compile `rel` and report the bind parameters it declares.
///
/// `--bind` compiles a `(param "name" : t)` use to a placeholder rather than to
/// its value; the returned list is the host's side of that contract, in the
/// order the placeholders are numbered. A target whose placeholders are only
/// positional (`?`) refuses the query rather than renumbering it silently: the
/// index is carried by the placeholder, and a positional `?` could not state it.
pub fn compile_with_params(
    rel: &Rel,
    opts: Options,
) -> Result<(String, Vec<BoundParam>), (Option<cagara_hir::ir::Loc>, String)> {
    let params = collect_params(rel);
    // Bind parameters are numbered by the target's placeholder, so a target that
    // has no numbered (or named) spelling cannot express them. This belongs to
    // the bind output, not to lowering: `cagara check` lowers the relation to
    // validate it, and it is not answering for a target.
    if !params.is_empty() {
        if opts.optimize {
            return Err((
                None,
                "`--bind` cannot be combined with `--optimize`: the optimizer may remove or \
                 duplicate a placeholder, and the host supplies values by position"
                    .to_string(),
            ));
        }
        if dialect::placeholder(opts.dialect, 1).is_none() {
            return Err((None, dialect::bind_refusal(opts.dialect)));
        }
    }
    let sql = compile_inner(rel, opts)?;
    let bound = params
        .into_iter()
        .map(|(index, name, ty)| BoundParam {
            name,
            ty,
            placeholder: dialect::placeholder(opts.dialect, index)
                .expect("the target's placeholder was checked before lowering"),
        })
        .collect();
    Ok((sql, bound))
}

fn compile_inner(
    rel: &Rel,
    opts: Options,
) -> Result<String, (Option<cagara_hir::ir::Loc>, String)> {
    cagara_hir::schema::schema(rel).map_err(|m| (None, m))?;

    // The window-frame refusals come first: they are about a clause the target's
    // grammar does not have, and the reader has to change the `frame` record.
    refuse_frame(rel, opts.dialect, Cap::GroupsFrame)?;
    refuse_frame(rel, opts.dialect, Cap::RangeFrame)?;
    // `unnest` and `list` values are refused by the intrinsic pass, which is where
    // their wording lives; the relational half of `unnest` is checked here because
    // it is a node rather than an expression.
    if any_rel(rel, &|r| matches!(r, Rel::Unnest(..))) {
        if let Some(msg) = intrinsics::unnest_refusal(opts.dialect) {
            return Err((locate(rel, &|r| matches!(r, Rel::Unnest(..))), msg));
        }
    }

    // The two constructs a target may lack but can still mean: rewrite them into
    // SQL every target reads, rather than refusing or emitting what the engine
    // rejects. This runs after validation (so a diagnostic names the query as
    // written) and before `rewrite` (so the rules that remove a derived table see
    // the shapes emulation produced).
    let emulated = emulate::emulate(rel, opts.dialect);
    let rel = &emulated;

    // The `Rel -> Rel` pass. `rewrite` has no dialect in it; see its module doc.
    let rewritten = rewrite::rewrite(rel);
    let rel = &rewritten;
    let mut lowerer = lower::Lowerer::for_rel(rel, opts.dialect);
    let st = lowerer.query(rel).map_err(|m| (lowerer.failed_at(), m))?;
    let at = lowerer.failed_at();
    // The lowerer clears its "last failure" once it succeeds, so every refusal
    // after this point — the optimizer, the dialect rewrite, the statement
    // validation — starts with `None`. The dialect pass is where `list`,
    // `json`, `decimal` and `try*` are refused, and those refusals used to reach
    // the user as `0:0` even though the construct is written at a known stage.
    // Ask the relation again, but only on the failure path: the happy path pays
    // nothing for this.
    let locate_refusal = || {
        at.or_else(|| {
            visit::locate(rel, &|r| {
                visit::own_exprs(r).into_iter().any(|e| {
                    e.any(&|x| match x {
                        cagara_hir::ir::Expr::Tpl(name, _)
                        | cagara_hir::ir::Expr::Agg(name, ..)
                        | cagara_hir::ir::Expr::Win(name, ..) => {
                            intrinsics::refusal_for(name, opts.dialect).is_some()
                        }
                        _ => false,
                    })
                })
            })
        })
    };
    let mut select = st.into_statement();
    select.ctes = lowerer.take_ctes();
    let mut stmt = sqlglot_rust::Statement::Select(select);
    if opts.optimize {
        stmt = sqlglot_rust::optimizer::optimize(stmt)
            .map_err(|e| (locate_refusal(), format!("optimizer: {e}")))?;
    }
    let stmt = dialect::rewrite(stmt, opts.dialect).map_err(|e| (locate_refusal(), e))?;
    sqlglot_rust::validate_dialect_support(&stmt, opts.dialect)
        .map_err(|e| (locate_refusal(), format!("{e}")))?;
    let sql = if opts.pretty {
        sqlglot_rust::generate_pretty(&stmt, opts.dialect)
    } else {
        sqlglot_rust::generate(&stmt, opts.dialect)
    };
    // The one fixup that has to happen after generation: see `dialect::finalize`.
    Ok(dialect::finalize(sql, opts.dialect))
}

/// Every distinct bind parameter in `rel`, by index.
///
/// The unit is one parameter per `(param "name" : t)`, not one per occurrence:
/// the same name used twice is one placeholder, which is what makes the host
/// supply it once.
pub(crate) fn collect_params(rel: &Rel) -> Vec<(u32, String, ScalarType)> {
    fn expr(e: &cagara_hir::ir::Expr, out: &mut Vec<(u32, String, ScalarType)>) {
        if let cagara_hir::ir::Expr::Param { name, ty, index } = e {
            if !out.iter().any(|(i, _, _)| i == index) {
                out.push((*index, name.clone(), ty.clone()));
            }
        }
        for child in e.children() {
            expr(child, out);
        }
    }
    fn walk_rel(r: &Rel, out: &mut Vec<(u32, String, ScalarType)>) {
        for e in visit::own_exprs(r) {
            expr(e, out);
        }
        for child in r.children() {
            walk_rel(child, out);
        }
    }
    let mut out = Vec::new();
    walk_rel(rel, &mut out);
    out.sort_by_key(|(index, _, _)| *index);
    out
}

/// Refuse a window frame the target cannot read, naming the frame unit.
///
/// Both frame refusals are the same shape — "this target has no such unit" — and
/// both are about a *frame*, so the message is about what to write instead. A
/// frame has no equivalent spelling: `RANGE` answers the same as `GROUPS` only
/// when the order key has no peers within the offset, which is the case `groups`
/// exists to handle, and `ROWS` answers a different question in both.
fn refuse_frame(
    rel: &Rel,
    d: Dialect,
    cap: Cap,
) -> Result<(), (Option<cagara_hir::ir::Loc>, String)> {
    if support(cap, d).emits() {
        return Ok(());
    }
    let (unit, what) = match cap {
        Cap::GroupsFrame => (
            cagara_hir::ir::FrameUnit::Groups,
            "a `groups` window frame counts *peer groups*, and this target reads only \
             `ROWS` and `RANGE`. Use `rows` for a row count, or `range` when a distance \
             in the order key is what is meant",
        ),
        Cap::RangeFrame => (
            cagara_hir::ir::FrameUnit::Range,
            "a `range` window frame needs a single sort key, and this target's \
             `NULLS LAST` is emulated with a second one — MariaDB answers `RANGE-type \
             frame requires ORDER BY clause with single sort key`, and T-SQL's \
             equivalent refuses it too. Use `rows` for a row count, or `groups` on a \
             target that has it",
        ),
        _ => return Ok(()),
    };
    // A frame with no expression carrying it cannot be reported against a stage.
    if !any_expr(rel, &|e| frame_unit(e) == Some(unit)) {
        return Ok(());
    }
    // The location is the innermost stage the *frame* was written in — the node
    // whose own expressions carry it — rather than the root, which contains every
    // stage and so would match every time.
    let at = locate(rel, &|r| {
        visit::node_has_expr(r, &|e| frame_unit(e) == Some(unit))
    });
    Err((
        at,
        format!(
            "{what} — the target is `{}`, which {} this frame unit",
            dialect::name(d),
            if support(cap, d) == Support::Unsupported {
                "does not have"
            } else {
                "has not been checked for"
            }
        ),
    ))
}

/// The frame unit of a window expression, if it has a frame.
fn frame_unit(e: &cagara_hir::ir::Expr) -> Option<cagara_hir::ir::FrameUnit> {
    match e {
        cagara_hir::ir::Expr::Win(_, _, spec) => spec.frame.map(|f| f.unit),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
