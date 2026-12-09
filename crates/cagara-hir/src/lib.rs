/// The stack a compilation must run on.
///
/// Checking, normalization and lowering are recursive in the *program*, not in a
/// counter: the normalizer reduces nested definitions, and the SQL backend walks
/// the generated statement with `sqlglot`'s recursive `Expr::transform`. A
/// predicate composed from several stages is one deep `AND` tree however it was
/// written, so the depth is the query's, and the only budget that bounds it is
/// the stack it runs on.
///
/// **Measured, not guessed.** In a debug build a `where` of 40 `&&` terms is
/// already past the 2 MiB a default spawned thread gets; the deepest file of the
/// port in `res/icmidle` (23 hand-written modules beside 713 generated ones) needs
/// more than 2 MiB and less than 8 MiB.
/// A release build needs about a tenth of that. 32 MiB is four times the
/// measured worst case, which is the margin a generated query deserves: the
/// alternative to a documented budget is `fatal runtime error: stack overflow`,
/// which no caller can catch and no user can act on.
///
/// Every entry point that compiles therefore runs on a thread with this stack:
/// `cagara` wraps its whole command in one (`main`), `cagara check` gives each of
/// its parallel workers one, and the language server's analysis thread does the
/// same. A caller of this library that spawns its own compilation thread should
/// use this value rather than the platform default.
pub const COMPILATION_STACK: usize = 32 * 1024 * 1024;

pub mod check;
pub mod checked;
pub mod core;
pub mod db;
pub mod ir;
pub mod lower;
pub mod primitive;
pub mod resolve;
pub mod rules;
pub mod schema;
pub mod workspace;

mod elaborate;
mod normalize;
pub mod suggest;
pub use check::{check, check_reachable, probe_fields, TypeCheck};
pub use checked::CheckedExpr;
pub use compile::{
    compile, compile_checked, compile_checked_with, compile_diagnostics, compile_input,
    root_queries, root_queries_checked, root_queries_checked_with, root_verdicts, Compilation,
    CompiledQuery, CompilerInput, DefinitionId, ModuleSnapshot,
};
pub use core::{Error, Fault, Origin, RowType, ScalarType};
pub use db::{Database, SourceFile};
pub use workspace::{Diag, DiagKind, Workspace};

mod compile;
mod incremental;
