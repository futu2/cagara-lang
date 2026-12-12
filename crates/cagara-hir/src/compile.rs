//! The production boundary from checked source to the untyped relational IR.

use crate::check::TypeCheck;
use crate::core::{Error, Fault, Origin};
use crate::elaborate::{is_not_a_query, prepare_query_definition, record_definition};
use crate::ir::Rel;
use crate::workspace::{Binding, Diag, LoadedModule, Workspace};
use cagara_syntax::ast::Module;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Immutable compiler input borrowed from an existing workspace.
///
/// The workspace remains the owner of Salsa storage, overlays, and cache
/// identity. This view only bundles the cached source graph and its type-check
/// result for normalization and erasure.
/// The run-level inputs that are not source: the values a literal-mode compile
/// substitutes for `param` uses, and whether uses become bind placeholders.
///
/// One value for the whole run, borrowed by every compilation in it. It sits
/// behind a reference in [`CompilerInput`] so that input stays as small as the
/// workspace pair it replaced: the normalizer copies it into a frame per
/// definition, and the size of that copy is a cost on every nesting level.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunParams<'a> {
    pub values: &'a [(&'a str, &'a str)],
    pub bind: bool,
}

#[derive(Clone, Copy)]
pub struct CompilerInput<'a> {
    workspace: &'a Workspace,
    type_check: &'a TypeCheck,
    /// `None` when the run supplied no parameters: the common case, and the one
    /// whose copy is one word.
    params: Option<&'a RunParams<'a>>,
}

impl<'a> CompilerInput<'a> {
    pub fn new(workspace: &'a Workspace, type_check: &'a TypeCheck) -> Self {
        Self {
            workspace,
            type_check,
            params: None,
        }
    }

    /// Compile with the run's parameter values (or placeholders).
    pub fn with_params(mut self, params: &'a RunParams<'a>) -> Self {
        self.params = Some(params);
        self
    }

    /// The value supplied for `name`, when one was.
    pub(crate) fn value(&self, name: &str) -> Option<&'a str> {
        self.params.and_then(|params| {
            params
                .values
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, value)| *value)
        })
    }

    /// Whether this compile emits bind placeholders.
    pub(crate) fn bind(&self) -> bool {
        self.params.is_some_and(|params| params.bind)
    }

    pub fn type_check(&self) -> &'a TypeCheck {
        self.type_check
    }

    pub fn diagnostics(&self) -> &'a [Diag] {
        &self.workspace.diags
    }

    /// Whether `module` is the built-in prelude. By path, not by index: a
    /// workspace built with `-- no prelude` shifts every index.
    pub(crate) fn is_prelude(&self, module: usize) -> bool {
        self.module(module).path() == std::path::Path::new(crate::workspace::PRELUDE_PATH)
    }

    /// A diagnostic for a failure of the checked layer, at `origin`.
    ///
    /// The kind comes from the [`Error`] that produced it: the checked layer's
    /// errors are program errors (an unknown column, an aggregate in the wrong
    /// place) and carry the same kind the checker would have reported for the
    /// same program.
    pub fn diagnostic(&self, origin: Option<Origin>, error: &Error) -> Diag {
        let kind = error.kind;
        match origin {
            Some(origin) => {
                self.workspace
                    .diag_span(origin.module, origin.span, error.message.clone(), kind)
            }
            None => self
                .workspace
                .diag(self.workspace.root, 0, error.message.clone(), kind),
        }
    }

    pub fn root(&self) -> ModuleSnapshot<'a> {
        self.module(self.workspace.root)
    }

    pub fn module(&self, module: usize) -> ModuleSnapshot<'a> {
        ModuleSnapshot {
            workspace: self.workspace,
            module,
        }
    }
}

/// Read-only view of one loaded module in a [`CompilerInput`].
#[derive(Clone, Copy)]
pub struct ModuleSnapshot<'a> {
    workspace: &'a Workspace,
    module: usize,
}

impl<'a> ModuleSnapshot<'a> {
    pub fn index(&self) -> usize {
        self.module
    }

    pub fn path(&self) -> &'a Path {
        &self.loaded().path
    }

    pub fn text(&self) -> &'a str {
        &self.loaded().text
    }

    pub fn source(&self) -> &'a Module {
        &self.loaded().module
    }

    pub fn def(&self, def: usize) -> &'a cagara_syntax::ast::Def {
        &self.source().defs[def]
    }

    pub fn scope(&self) -> &'a HashMap<String, Binding> {
        &self.loaded().scope
    }

    fn loaded(&self) -> &'a LoadedModule {
        &self.workspace.modules[self.module]
    }
}

/// The numeric source location of a definition in a loaded module.
///
/// `def` is a source-order position, so inserting a definition changes the ids
/// of everything after it. Reuse does not key on it: the incremental shell
/// compares exact per-definition facts, so a definition that is the same
/// definition under a new index keeps its compiled result. The index is still
/// what names the definition in that comparison, which is why the shell checks
/// that the module's definition list is the same, by name, before it reuses
/// anything at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DefinitionId {
    pub module: usize,
    pub def: usize,
}

/// One root definition that was considered by compilation.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledQuery {
    pub id: DefinitionId,
    pub name: String,
    pub result: Result<Rel, Diag>,
    /// Who is at fault when `result` is an `Err`.
    ///
    /// The diagnostic text is for a human; this is the machine-readable half of
    /// the same verdict, so a caller can tell a *program* error from a
    /// *compiler capability gap* without matching on the message. The checked
    /// layer already distinguishes the two ([`Fault`]) and the distinctive
    /// "internal error in `x`" prefix exists only as a rendering choice, so
    /// classifying by substring would invert the dependency: tests would be
    /// pinned to user-facing wording.
    ///
    /// `None` when the definition compiled, and also for a definition that was
    /// never a query to begin with (`Fault::NotAQuery`): that is *no verdict*
    /// rather than a failure, and it produces no `result` entry at all.
    pub fault: Option<Fault>,
}

/// The complete result of checking and compiling a workspace's root module.
///
/// Both lists are reported rather than judged: `diagnostics` carries warnings as
/// well as errors, and `Diag::severity` is what tells them apart, so a caller
/// that needs "did this fail" asks for an error-severity diagnostic. There is
/// deliberately no `is_ok`: the only rule it could hold is the one
/// `cagara check` already applies (`Found::fails`), and a second copy of it here
/// was both unused outside this crate's tests and wrong — it asked for an empty
/// diagnostics list, which made a warning-only compilation look like a failure.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compilation {
    pub queries: Vec<CompiledQuery>,
    pub diagnostics: Vec<Diag>,
}

/// Check and compile every query in the root module.
pub fn compile(ws: &Workspace) -> Compilation {
    if let Some(cached) = ws.compilation_cache() {
        return cached;
    }
    let previous = ws.take_previous_compilation();
    let cached = crate::incremental::compile_current(ws, previous);
    let compilation = cached.compilation.clone();
    ws.set_compilation_cache(cached);
    compilation
}

/// Return diagnostics while avoiding a full clone of cached query trees.
pub fn compile_diagnostics(ws: &Workspace) -> Vec<Diag> {
    if let Some(diagnostics) = ws.compilation_diagnostics() {
        return diagnostics;
    }
    let previous = ws.take_previous_compilation();
    let cached = crate::incremental::compile_current(ws, previous);
    let diagnostics = cached.compilation.diagnostics.clone();
    ws.set_compilation_cache(cached);
    diagnostics
}

/// Compile a workspace using a type check the caller already computed.
pub fn compile_checked(ws: &Workspace, tc: &TypeCheck) -> Compilation {
    compile_input(CompilerInput::new(ws, tc))
}

/// Compile with the parameters a run supplies: the values a literal-mode
/// compile substitutes, and whether uses become bind placeholders.
pub fn compile_checked_with(
    ws: &Workspace,
    tc: &TypeCheck,
    values: &[(&str, &str)],
    bind: bool,
) -> Compilation {
    let params = RunParams { values, bind };
    compile_input(CompilerInput::new(ws, tc).with_params(&params))
}

/// Compile an immutable view over cached workspace data.
pub fn compile_input(input: CompilerInput<'_>) -> Compilation {
    compile_reusing(input, HashMap::new())
}

/// The shell supplies only relations whose complete inputs are unchanged.
pub(crate) fn compile_reusing(
    input: CompilerInput<'_>,
    mut reuse: HashMap<DefinitionId, Result<Rel, Diag>>,
) -> Compilation {
    let tc = input.type_check();
    let root = input.root();
    let mut out = Compilation {
        queries: Vec::new(),
        diagnostics: input.diagnostics().to_vec(),
    };
    // Dedupe through a set, not `Vec::contains`: a file with many repeated
    // diagnostics would otherwise be quadratic in the number of diagnostics.
    let mut seen: HashSet<Diag> = out.diagnostics.iter().cloned().collect();
    for error in tc.errors() {
        push_unique(&mut out.diagnostics, &mut seen, error.diag.clone());
    }
    // Warnings travel with the errors: the editor and `cagara check` read this
    // list, and a warning that only the compiler saw would be invisible in both.
    // The severity on the `Diag` is what tells them apart.
    for warning in tc.warnings() {
        push_unique(&mut out.diagnostics, &mut seen, warning.diag.clone());
    }

    for (index, definition) in root.source().defs.iter().enumerate() {
        let name = definition.name.clone();
        let id = DefinitionId {
            module: root.index(),
            def: index,
        };
        let compiled = match reuse.remove(&id) {
            // A reused relation is a success by construction: only successful,
            // unaffected queries are ever stored for reuse.
            Some(result) => Some((result, None)),
            None => compile_definition(input, tc, root, index, definition, &name),
        };
        let Some((result, fault)) = compiled else {
            continue;
        };
        if let Err(diag) = &result {
            push_unique(&mut out.diagnostics, &mut seen, diag.clone());
        }
        out.queries.push(CompiledQuery {
            id,
            name,
            result,
            fault,
        });
    }
    out
}

/// Compile one root definition, reporting **who is at fault** alongside the
/// diagnostic.
///
/// `None` means the definition has no verdict: it is not a query, so there is
/// nothing to build and nothing to report. Every other outcome yields a result
/// and, when it is an `Err`, the [`Fault`] that produced it.
/// A failure's location, kept out of the prelude.
///
/// The normalizer re-attributes a failure raised while a prelude body is being
/// reduced (`Normalizer::rebase_prelude`), but a pass *after* it — schema
/// validation reads node origins — can still name the prelude, and those origins
/// are deliberately stable (they take part in a relation's identity). A reader
/// cannot edit the prelude, so fall back to this definition's body: the failure
/// is still theirs to act on, and the message says what it is.
fn outside_the_prelude(
    input: &CompilerInput<'_>,
    root: usize,
    origin: Option<Origin>,
    body: cagara_syntax::ast::Span,
) -> Option<Origin> {
    match origin {
        Some(origin) if input.is_prelude(origin.module) && !input.is_prelude(root) => {
            Some(Origin::new(root, body))
        }
        other => other,
    }
}

fn compile_definition(
    input: CompilerInput<'_>,
    tc: &TypeCheck,
    root: ModuleSnapshot<'_>,
    index: usize,
    definition: &cagara_syntax::ast::Def,
    name: &str,
) -> Option<(Result<Rel, Diag>, Option<Fault>)> {
    record_definition(root.index(), index);
    match prepare_query_definition(input, root.index(), index, definition) {
        Ok(()) => {}
        // Not a failure at all: a scalar definition, a stage, … has no query to
        // build. The checker's own diagnostic (if it produced one) is the only
        // thing worth reporting here, because normalization has no verdict.
        Err(error) if is_not_a_query(&error) => {
            let diag = tc.error_for(root.index(), index).cloned()?;
            return Some((Err(diag), Some(Fault::Program)));
        }
        Err(error) => {
            let fault = error.fault;
            let diag = match fault {
                // A limit is a diagnostic, not a confession: it renders without the
                // `internal error` prefix the compiler-gap arm earns.
                Fault::Program | Fault::Limit => input.diagnostic(
                    outside_the_prelude(&input, root.index(), error.origin, definition.body.span),
                    &error,
                ),
                Fault::Compiler => internal_error(input, name, &error),
                Fault::NotAQuery => unreachable!("handled above"),
            };
            return Some((Err(diag), Some(fault)));
        }
    }
    // Normalization, erasure, and schema validation follow the query-shape
    // check. A capability gap here is a *compiler* fault: the checker already
    // accepted the definition, so this phase could not build it. Reporting that
    // distinction is the whole point of carrying `Fault`.
    Some(
        match crate::normalize::route::lower(input, root.index(), index, &definition.body) {
            Ok(rel) => match crate::schema::schema_located(&rel) {
                Ok(_) => (Ok(rel), None),
                Err((location, message)) => {
                    let origin = location.map(|l| Origin::new(l.module, l.span));
                    (
                        Err(input.diagnostic(
                            outside_the_prelude(&input, root.index(), origin, definition.body.span),
                            &Error::new(message),
                        )),
                        Some(Fault::Compiler),
                    )
                }
            },
            Err(error) => {
                let fault = error.fault;
                let diag = match fault {
                    Fault::Program | Fault::Limit => input.diagnostic(
                        outside_the_prelude(
                            &input,
                            root.index(),
                            error.origin,
                            definition.body.span,
                        ),
                        &error,
                    ),
                    Fault::Compiler => internal_error(input, name, &error),
                    Fault::NotAQuery => unreachable!("the query shape was checked above"),
                };
                (Err(diag), Some(fault))
            }
        },
    )
}

/// Compile root definitions using a type check the caller already computed.
///
/// The checker supplies the facts consumed by the production normalizer.
pub fn root_queries_checked(ws: &Workspace, tc: &TypeCheck) -> Vec<(String, Result<Rel, Diag>)> {
    root_queries_checked_with(ws, tc, &[], false)
}

/// [`root_queries_checked`] with the run's parameters.
///
/// A caller that only wants the relations — the language server, `cagara check`
/// — passes `bind = true`: the relation is the same, and no values are needed.
pub fn root_queries_checked_with(
    ws: &Workspace,
    tc: &TypeCheck,
    values: &[(&str, &str)],
    bind: bool,
) -> Vec<(String, Result<Rel, Diag>)> {
    compile_checked_with(ws, tc, values, bind)
        .queries
        .into_iter()
        .map(|query| (query.name, query.result))
        .collect()
}

/// Check and compile every query in the root module.
pub fn root_queries(ws: &Workspace) -> Vec<(String, Result<Rel, Diag>)> {
    compile(ws)
        .queries
        .into_iter()
        .map(|query| (query.name, query.result))
        .collect()
}

/// One root definition's verdict, for a caller that needs to tell a *program*
/// error from a *compiler capability gap*.
///
/// [`root_queries_checked`] collapses both failures to `Err(Diag)`, which is
/// what a renderer wants and exactly what a totality check must not do: a
/// checker-accepted definition a later phase could not build is then
/// indistinguishable from one that was simply malformed. A definition that is
/// not a query at all (`Fault::NotAQuery`) never appears here — it has no
/// verdict, which is different from having a failing one.
pub fn root_verdicts(ws: &Workspace, tc: &TypeCheck) -> Vec<(String, Result<Rel, Diag>, Fault)> {
    compile_input(CompilerInput::new(ws, tc))
        .queries
        .into_iter()
        .filter_map(|query| {
            let fault = query.fault?;
            Some((query.name, query.result, fault))
        })
        .collect()
}

fn push_unique(diags: &mut Vec<Diag>, seen: &mut HashSet<Diag>, diag: Diag) {
    if seen.insert(diag.clone()) {
        diags.push(diag);
    }
}

fn internal_error(input: CompilerInput<'_>, name: &str, error: &Error) -> Diag {
    let detail = error.message.clone();
    let message = format!("internal error in `{name}`: {detail}");
    input.diagnostic(error.origin, &Error::new(message))
}

/// Whether a compilation failed: an error-severity diagnostic is what fails a
/// build, and warnings travel in the same list on purpose.
///
/// Test-only, and deliberately so. Nothing outside this crate's tests asks the
/// question — `cagara check` decides a run by `Found::fails`, which is the same
/// rule, and the language server publishes the diagnostics and lets the editor
/// draw them. A public verdict here was a second copy of that rule that no
/// caller wanted, and the copy was wrong: it asked for an empty diagnostics
/// list, so a warning-only compilation read as a failure.
#[cfg(test)]
fn has_errors(compilation: &Compilation) -> bool {
    compilation
        .diagnostics
        .iter()
        .any(|diag| diag.severity == crate::workspace::Severity::Error)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod benchmarks;
