//! Editor diagnostics: compiler diagnostics and SQL-lowering refusals, mapped to UTF-16 ranges
//! with stable machine-readable codes.

use super::positions::*;
use cagara_hir::check::check_reachable;
use cagara_hir::compile_diagnostics;
use cagara_hir::workspace::{DiagKind, Severity, Workspace};
use lsp_types::{Position, Range};
use std::collections::HashSet;

/// A diagnostic as the language server publishes it.
///
/// The `kind` is the diagnostic's machine-readable identity — what the client
/// sees as its `code` — and it travels with the message from where the
/// diagnostic was *produced*. It is deliberately not derived from the message:
/// the message is wording, and a client filtering on a code must not be
/// affected by rewording one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Report {
    pub range: Range,
    pub message: String,
    pub severity: Severity,
    pub kind: DiagKind,
}

/// Every diagnostic in the root file: loading (syntax, imports, overloads),
/// type errors, and compilation errors — lowered for `dialect`.
///
/// `dialect` is the document's configured target (`cagara.dialect`, from the
/// client's `initializationOptions` or `workspace/didChangeConfiguration`). It affects
/// exactly one thing: the refusals that `cagara-sql` makes *about a target* — a
/// `groups` window frame on MySQL, a `list` on a dialect with no array type. The
/// editor and `cagara --dialect` therefore agree about the same file, which they did
/// not when the server always asked ANSI: a file written for MySQL looked clean in the
/// editor and failed on the command line.
///
/// ANSI remains the fallback when no target is configured, and it is the right one for
/// a different reason than before: it is the most permissive target — `FULL JOIN`,
/// grouping sets, all three frame units, arrays, an exact decimal — so a document whose
/// target nobody stated gets refusals that are about the *program* rather than about a
/// target's spelling, and a reader is never shown a squiggle that is only true of a
/// target they did not choose.
///
/// The cost of lowering at all is about a tenth of a check: measured on 80 queries,
/// `check` took 68 ms and lowering all of them took 6.5 ms in a debug build.
pub fn diagnostics_with(ws: &Workspace, dialect: cagara_sql::Dialect) -> Vec<Report> {
    let compilation_diagnostics = compile_diagnostics(ws);
    let root_module = &ws.modules[ws.root];
    let root = root_module.path.display().to_string();
    // One index for every diagnostic below: a diagnostic carries only a line and
    // a byte column, and the byte→UTF-16 conversion is `Positions`' job.
    let p = Positions::new(&root_module.text);
    // The checker is not the last thing that can refuse. `cagara-sql` builds the
    // statement, and it refuses some programs the checker accepted — a `distinct`
    // after an `order` on an expression the projection dropped is one, and it is a
    // real error with a message telling the author what to write. Without this the
    // editor showed nothing for a file `cagara --only` rejects, so "it compiles in my
    // editor" was false in exactly the case the author needed to know about.
    let lowering = lowering_diagnostics(ws, dialect);
    // Deduped through a set, not `Vec::contains`: a file being typed has as
    // many diagnostics as it has errors, and comparing each against every one
    // already collected made publishing quadratic in them. The compiler's own
    // collector dedupes the same way (`compile::push_unique`).
    let mut out: Vec<Report> = Vec::new();
    let mut seen: HashSet<Report> = HashSet::new();
    for d in compilation_diagnostics.iter().filter(|d| d.path == root) {
        let item = Report {
            range: diag_range(&p, d),
            message: d.message.clone(),
            severity: d.severity,
            kind: d.kind,
        };
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    for item in lowering {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

/// What the SQL lowering refuses about the root file, positioned at the stage.
///
/// The dialect comes from the caller — the document's `cagara.dialect` setting, or ANSI
/// when none is configured. Which target is asked matters, and both answers are right
/// in their own case:
///
/// * **ANSI, the fallback,** is the permissive target: it has `FULL JOIN`, grouping
///   sets, all three frame units, arrays and an exact decimal, so what is left are the
///   refusals about the *relation* rather than about a target's spelling. A document
///   whose target nobody stated must not be painted with a refusal that is only true of
///   some other target — that is a squiggle about a choice the user never made.
/// * **The configured target,** once there is one, is the honest question: the editor
///   then reports exactly what `cagara --dialect <that>` reports, so a file that shows
///   clean in the editor no longer fails on the command line. Before the setting
///   existed, a MySQL-targeted file with a `groups` frame looked fine in the editor and
///   was refused by the compiler.
///
/// It costs about a tenth of a check: measured on 80 queries, `check` took 68 ms and
/// lowering all of them to SQL took 6.5 ms in a debug build.
///
/// Only the root module is reported, for the same reason `diagnostics` filters on the
/// root path: an imported file is its own document, and reporting its errors against
/// this one would put them in a file the user is not looking at.
pub(super) fn lowering_diagnostics(ws: &Workspace, dialect: cagara_sql::Dialect) -> Vec<Report> {
    let tc = check_reachable(ws);
    let md = &ws.modules[ws.root];
    let p = Positions::new(&md.text);
    let mut out = Vec::new();
    // Bind mode: the editor has no values to supply, and `param` uses are
    // typed by their ascription, so the relation lowers without one. Literal
    // mode would report every parameter as missing a value.
    for (name, result) in cagara_hir::root_queries_checked_with(ws, &tc, &[], true) {
        let Ok(rel) = result else {
            // The checker's own diagnostic is already reported above, in its own
            // words and at its own position.
            continue;
        };
        let Err((loc, message)) = cagara_sql::compile_located(
            &rel,
            cagara_sql::Options {
                dialect,
                pretty: false,
                optimize: false,
            },
        ) else {
            continue;
        };
        let range = match loc {
            // A `Loc` in another module is not this document; the definition's own
            // file reports it when it is open.
            Some(l) if l.module == ws.root => {
                root_range(&p, l.span.start as usize, l.span.end as usize)
            }
            Some(_) => continue,
            // Nothing in the relation carried a span. The refusal is still true, so it
            // is reported at the top of the file rather than dropped — a diagnostic in
            // the wrong place is worse than none, but a missing error is worse than a
            // coarse one.
            None => Range {
                start: Position {
                    line: 0,
                    character: 0,
                },
                end: Position {
                    line: 0,
                    character: 0,
                },
            },
        };
        out.push(Report {
            range,
            message: format!("error in `{name}`: {message}"),
            severity: Severity::Error,
            // A refusal of the SQL lowering. Today these are about the
            // *relation*, not the target (see this function's note on ANSI);
            // a target-specific refusal would carry the same kind, because what
            // it reports is the same thing — this construct cannot be written.
            kind: DiagKind::Lowering,
        });
    }
    out
}

/// A stable slug for a diagnostic, so a client can filter or link on it.
///
/// The *message* is the language's wording and is meant to change as the
/// wording improves; the code is the identity. So the code comes from
/// [`DiagKind`], which the producer set where it knew the category — never from
/// the text. Reading it off the message is what this used to do, and it made
/// rewording a message a silent change to machine-readable behaviour: the
/// `unknown-column` arm matched `"no column"`, so an improvement to that
/// sentence would have quietly reclassified every missing-column diagnostic as
/// the catch-all `error`.
///
/// The mapping is deliberately coarse — one code per kind of mistake, not per
/// sentence — because a code that changes whenever a message is reworded is
/// worse than none.
pub(crate) fn diagnostic_code(kind: DiagKind) -> &'static str {
    kind.code()
}
