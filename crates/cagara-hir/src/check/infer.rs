//! [`Checker`] inference, annotations, definitions, and constraint solving.
//!
//! Split out of the single `check.rs` for readability only: whole items and
//! whole `Checker` methods were moved, and no logic was changed.

use super::*;

use crate::rules::{self, Place};

/// Is this a key parameter — the position a stage reads its key from?
///
/// `omit` / `prefix` / `suffix` take a `symbol ?k`, which `conv` carries as a
/// `keyLabel` around a type variable; the call site binds that variable to the
/// literal's `Sym`.
fn is_key_parameter(p: &Ty) -> bool {
    matches!(p, Ty::Con("keyLabel" | "valueLabel" | "columnLabel", _))
}

/// How a key position reads its label from the surface syntax.
///
/// Two spellings, because two things are being named. A *literal* parameter
/// (`symbol ?k`, `valueLabel ?w`) takes `omit "a"`: the stage's witness is a
/// name written as data. A *column* parameter (`columnLabel ?k`) takes
/// `requirePresent .a`: the witness is the field reference itself, so the label
/// and the column the reader can see are the same syntax, and no string can
/// disagree with it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LabelForm {
    /// `symbol ?k` / `valueLabel ?w` — a string literal or a helper's parameter.
    Literal,
    /// `columnLabel ?k` — a direct, single-sided column reference.
    Column,
}

/// Which form a key parameter takes, if it is one.
fn label_form(p: &Ty) -> Option<LabelForm> {
    match p {
        Ty::Con("columnLabel", _) => Some(LabelForm::Column),
        Ty::Con("keyLabel" | "valueLabel", _) => Some(LabelForm::Literal),
        _ => None,
    }
}

/// The label a key parameter declares: the type variable inside `keyLabel`, or
/// the marker itself for a hand-written signature that uses one.
fn key_label(p: &Ty) -> Ty {
    match p {
        Ty::Con("keyLabel" | "valueLabel" | "columnLabel", args) if args.len() == 1 => {
            args[0].clone()
        }
        other => other.clone(),
    }
}

/// Can this argument name a column or a label fragment?
///
/// Two forms can: a literal (the use-site spelling, `prefix "u_"`) and a bare
/// name (a helper's own parameter, `addPrefix = p => q => q & prefix p`). A
/// computed string cannot name a column, so it is refused rather than deferred.
/// The type of a window frame: the record the prelude builds.
///
/// `rows start end` is `{ unit = "rows", start = start, end = end }`, and a
/// bound is `{ at = "preceding", offset = 2 }`. The two `string` fields are
/// deliberately *words* — the type system cannot make the word space closed —
/// so `normalize::scalar::frame_value` is the decoder that rejects an unknown
/// one, and this type is what makes a missing field or a bound where a unit
/// belongs a type error instead.
///
/// This is the whole of the checker's frame rule: the frame itself has no
/// constructor, no primitive, and no type constructor.
fn frame_record_type() -> Ty {
    // `record(..)` wraps a row schema as a *value* type (`row <schema>`), which
    // is what a record expression has; the winspec's fields are values, so the
    // frame is `record { unit : string, start : bound, end : bound }`.
    let bound = || {
        record(row(
            vec![
                ("at".to_string(), con("string")),
                ("offset".to_string(), con("int")),
            ],
            Ty::Empty,
        ))
    };
    record(row(
        vec![
            ("unit".to_string(), con("string")),
            ("start".to_string(), bound()),
            ("end".to_string(), bound()),
        ],
        Ty::Empty,
    ))
}

fn is_key_argument(arg: &ast::Expr) -> bool {
    matches!(
        arg.kind,
        ExprKind::Lit(ast::Lit::Str(_)) | ExprKind::Name(_)
    )
}

/// Is this argument a direct column reference — the form a `columnLabel`
/// parameter reads its label from?
///
/// A single-sided field is the only shape that names exactly one column of the
/// row being refined, so it is the only one that can be the witness. `.a` is
/// one; `.<a`, `.>a`, `upper .a`, and a bare name are not.
fn is_column_argument(arg: &ast::Expr) -> bool {
    matches!(arg.kind, ExprKind::Field(ast::Side::Single, _))
}

/// Why a key argument has to be a label, and what to write instead.
///
/// The message names the stage when the source does, because that is what the
/// reader is looking at; a helper whose parameter is a label gets the generic
/// wording, since the helper is not the stage that applies the mapping.
fn key_argument_message(f: &ast::Expr) -> String {
    match &f.kind {
        ExprKind::Name(n) if n == "omit" => {
            "`omit` needs a literal column name, such as `omit \"password_hash\"`: the \
             column must be known when the query is checked"
                .into()
        }
        ExprKind::Name(n) if n == "prefix" => {
            "`prefix` needs a literal string, such as `prefix \"user_\"`: the mapping is \
             part of the type, so it must be known when the query is checked"
                .into()
        }
        ExprKind::Name(n) if n == "suffix" => {
            "`suffix` needs a literal string, such as `suffix \"_v2\"`: the mapping is part \
             of the type, so it must be known when the query is checked"
                .into()
        }
        ExprKind::Name(n) if n == "rename" => {
            "`rename` needs two literal column names, such as `rename \"years\" \"age\"`".into()
        }
        ExprKind::Name(n) if n == "requirePresent" => {
            "`requirePresent` needs a direct nullable column, such as `requirePresent .email`"
                .into()
        }
        // A helper's own parameter: name the property, not a stage the helper may
        // have nothing to do with. Suggesting `prefix "user_"` for `rename 1 2`
        // was advice about a different function.
        _ => "this argument must be a literal string naming a column or an affix — the \
              mapping is part of the type, so it must be known when the query is checked"
            .into(),
    }
}

impl<'w> Checker<'w> {
    /// Record advice: the program is well typed, and the reader may want to know
    /// what it does not say.
    ///
    /// Reported against the definition being checked, so a warning travels the
    /// same route to the editor and the command line as an error does, and
    /// kept in its own list so nothing that asks "did this definition check"
    /// has to learn about severity.
    ///
    /// No diagnostic in the language uses this today: the one that did — a join
    /// keeping the left column of a shared name — is gone, because the column is
    /// renamed instead of dropped and there is nothing left to warn about. The
    /// channel stays (the command line and the editor both read it), and this is
    /// how a future warning reaches it.
    pub(crate) fn warn(&mut self, span: Span, kind: crate::workspace::DiagKind, message: String) {
        self.warnings.push((span, message, kind, Vec::new()));
    }

    // ── definitions and schemes ────────────────────────────────────────────

    pub(crate) fn def_scheme(&mut self, m: usize, i: usize) -> Option<Scheme> {
        if m != self.module {
            return self.env.schemes.get(&m)?.get(&(m, i)).cloned();
        }
        if let Some(s) = self.schemes.get(&(m, i)) {
            return Some(s.clone());
        }
        // A name defined *above* this definition is answered by its own
        // memoized check: that is what makes an edit to it invalidate the
        // definitions that read it rather than the whole file.
        //
        // A name defined *below* its use is judged the same way inside the
        // inline chain of `check_def` below — the cycle and depth rules there
        // decide what a forward reference sees, exactly as they did when a
        // module was one query. This branch only serves a caller outside such a
        // chain (an overload candidate asked for a definition it has not
        // reached), which has no cycle of its own to close. Rechecking it
        // inline would make a module of n definitions cost n checks of growing
        // prefixes — which is what checking the whole module in one query
        // already was, and what splitting it apart exists to avoid.
        //
        // A name defined *below* its use is deliberately not routed this way:
        // `check_def` below closes the cycle with `active` and reports it, and a
        // salsa query would make the same program a salsa cycle instead.
        if i < self.current {
            let checked = def_check(self.db, self.input, i);
            let scheme = checked.scheme.clone()?;
            if checked.failed {
                self.failed.insert((m, i));
            }
            self.schemes.insert((m, i), scheme.clone());
            return Some(scheme);
        }
        if self.active.contains(&(m, i)) {
            // A use of a definition that is still being checked is a cycle.
            // Returning a fresh type here used to let `q = q` check as `q : a`
            // and exit successfully with no SQL, because only the normalizer —
            // which runs for query definitions — noticed the recursion.
            // Report it where the cycle closes, then continue with a fresh
            // type so the rest of the definition still gets checked.
            if self.recursion_reported.insert((m, i)) {
                let name = &self.defs.get(i).name;
                self.errors.push(RawTypeError {
                    module: m,
                    def: i,
                    span: self.defs.get(i).span,
                    message: format!("`{name}` refers to itself; recursion is not supported"),
                    diag_kind: crate::workspace::DiagKind::Recursion,
                    kind: RawErrorKind::Def,
                    severity: crate::workspace::Severity::Error,
                    suggestions: Vec::new(),
                });
            }
            let v = self.fresh();
            return Some(self.generalize(&v, vec![]));
        }
        if self.depth >= MAX_DEF_DEPTH {
            // The chain of forward references is deeper than any real program
            // and would overflow the stack before a diagnostic could be
            // reported, so report it once, here, and let the rest of the
            // chain check against a fresh type instead of cascading.
            //
            // Reported at the definition being checked, not at the one the
            // walk happens to stop on: that is the definition whose own type is
            // unknown, and it is the one the reader is looking at. Each check
            // walks its own chain, so a chain of n definitions yields one
            // diagnostic per definition that lies on a chain of its own that is
            // too long — where checking a module in one query reported the
            // single place one shared walk gave up.
            if !self.depth_reported {
                self.depth_reported = true;
                let current = self.defs.get(self.current);
                self.errors.push(RawTypeError {
                    module: m,
                    def: self.current,
                    span: current.span,
                    message: format!(
                        "`{}` lies on a chain of more than {MAX_DEF_DEPTH} forward-referenced \
                         definitions; define a name before the definitions that use it",
                        current.name
                    ),
                    diag_kind: crate::workspace::DiagKind::Recursion,
                    kind: RawErrorKind::Chain,
                    severity: crate::workspace::Severity::Error,
                    suggestions: Vec::new(),
                });
            }
            let v = self.fresh();
            let scheme = self.generalize(&v, vec![]);
            self.schemes.insert((m, i), scheme.clone());
            return Some(scheme);
        }
        self.active.push((m, i));
        self.depth += 1;
        let saved = std::mem::take(&mut self.pending);
        let saved_uses = std::mem::take(&mut self.uses);
        let saved_instances = std::mem::take(&mut self.instances);
        let saved_stages = std::mem::take(&mut self.row_stages);
        let saved_combines = std::mem::take(&mut self.combines);
        let saved_combine_partials = std::mem::take(&mut self.combine_partials);
        let saved_filter_args = std::mem::take(&mut self.filter_args);
        // A forward-referenced definition checked inline here is checked again
        // as its own `def_check`, which is where its warnings are reported.
        // Keeping this copy would report each warning twice — once attributed
        // to the caller's definition and once to the inline target — so save
        // the caller's list and discard everything this inline check warned.
        // The root definition (`i == self.current`) keeps its own warnings.
        let saved_warnings = (i != self.current).then(|| std::mem::take(&mut self.warnings));
        let r = self.check_def(i);
        self.depth -= 1;
        // Use types as far as checking got, even if it failed later on. The
        // three maps below are the typed tree's inputs: the facts keyed by
        // `ExprId`, the printed form, and where each use was filed.
        let mut typed_facts: HashMap<u32, Ty> = HashMap::new();
        let mut shown_by_id: HashMap<u32, String> = HashMap::new();
        // The filing span, plus the position in the recording order the tree's
        // last-write tie-break needs. A node recorded twice keeps its last
        // entry, which is also the `shown` its `shown_by_id` entry holds.
        let mut recorded_by_id: HashMap<u32, (Span, usize)> = HashMap::new();
        for (write, (id, sp, t, lit)) in std::mem::replace(&mut self.uses, saved_uses)
            .into_iter()
            .enumerate()
        {
            let shown = match (lit, self.resolve(&t)) {
                (Some(l), Ty::Var(_)) => l.to_string(),
                _ => self.show(&t),
            };
            shown_by_id.insert(id, shown);
            recorded_by_id.insert(id, (sp, write));
            // The type as the node got it, which is what the tree stores. A
            // phase that walks the AST asks "what type did *this* node get?";
            // the printed form above cannot answer that — it is a string.
            //
            // **Deeply** resolved, not just at the top. `resolve` chases a
            // variable chain and stops, so `query ?r` came back with `r` still a
            // variable while the printed form showed `query { id = int }` — the
            // row was recorded and then unreachable, which is how a `table`'s
            // columns became something a consumer had to recover from the
            // definition's signature instead of reading off the node. `zonk`
            // resolves inside constructors, rows, and function arrows, so what
            // is stored here is the type the node actually got.
            typed_facts.insert(id, self.zonk(&t));
        }
        // Whatever the definition learned about the probe's row, even if it
        // failed later on. Only the definition that actually referenced the
        // probe may record it, and it must *not* consume the probe otherwise:
        // with more than one definition checked in a module, a plain `take()`
        // let a later definition steal the probe and either replace a known
        // row with its own empty one or discard the answer outright.
        if self.probe.as_ref().is_some_and(|(owner, _)| *owner == i) {
            let (_, p) = self.probe.take().expect("checked just above");
            let (mut fs, _) = self.flatten(&p);
            // A column read is a deferred requirement, so a probe with no
            // subject of its own (`.age >= 18 && .`) has an empty row here and
            // its columns live in the pending `Cons::Field`s instead. Add them
            // to the completion list; they are exactly the columns the open
            // predicate has already named.
            let probe_row = self.resolve(&p);
            for (c, _) in &self.pending {
                if let Cons::Field {
                    label, value, row, ..
                } = c
                {
                    if self.resolve(row) == probe_row && !fs.iter().any(|(name, _)| name == label) {
                        fs.push((label.clone(), value.clone()));
                    }
                }
            }
            self.probe_fields = Some(fs.iter().map(|(k, t)| (k.clone(), self.show(t))).collect());
        }
        let left = std::mem::replace(&mut self.pending, saved);
        self.active.pop();
        // The stage nodes this definition recorded: what each stage application
        // read and produced. They are closed here, once the definition's rows
        // are solved, and dropped for a definition that failed.
        let stages = self.finish_row_stages();
        let combines = self.finish_combines();
        let succeeded = r.is_ok();
        let mut gen_map = HashMap::new();
        let scheme = match r {
            Ok(t) => {
                // Constraints can bind the row after inference has built a
                // symbolic `keyMap` term. Normalize the completed type before
                // generalization so closed rows expose their mapped fields
                // instead of retaining a redundant wrapper around them.
                let t = self.zonk(&t);
                // Open overloads become holes, numbered in constraint order.
                let mut cons: Vec<(Cons, Span)> = left
                    .iter()
                    .map(|(c, sp)| (c.map(&mut |t| self.zonk(t)), *sp))
                    .collect();
                // Open overloads become holes. Their **number** must be stable
                // across an edit that leaves the set alone, because a caller
                // records the number it filled: `Hole(0)` means "the first open
                // overload of the definition I called", and a reordering inside
                // that definition silently changes which one that is.
                //
                // Numbering by position in the constraint list is exactly that
                // reordering hazard — the constraints come from a walk of the
                // body, so inserting one anywhere renests every later hole. The
                // fingerprint is content, not position: two definitions that
                // leave the same overloads open give them the same numbers no
                // matter where in the body they were written.
                let mut keys: Vec<(String, usize)> = cons
                    .iter()
                    .enumerate()
                    .filter(|(_, (c, _))| matches!(c, Cons::Overload { .. }))
                    .map(|(at, (c, _))| (self.overload_key(c), at))
                    .collect();
                keys.sort();
                for (k, (_, at)) in keys.iter().enumerate() {
                    let at = *at;
                    let Cons::Overload { origin, .. } = &mut cons[at].0 else {
                        continue;
                    };
                    let here = match origin {
                        Origin::Site(enc) => Some(*enc),
                        Origin::Hole(_) => None,
                    };
                    if let Some(enc) = here {
                        let (use_site, hk) = decode(enc);
                        self.record(
                            (m, i),
                            use_site,
                            hk,
                            Choice::Hole(k),
                            PendingInstance::default(),
                        );
                    }
                    *origin = Origin::Hole(k);
                }
                let k = keys.len();
                if k > 0 {
                    self.holes.insert((m, i), k);
                }
                let cons: Vec<Cons> = cons.into_iter().map(|(c, _)| c).collect();
                let mut scheme = self.generalize_with(&t, cons, &mut gen_map);
                scheme.stage = self.def_stage(i);
                scheme.combine = self.def_combine(i);
                scheme
            }
            Err(e) => {
                // `unnest .id` reads as a mismatch between two `expr`s whose
                // halves look swapped ("expected `int`, found `list a`"): the
                // column's value variable is bound to the parameter's element
                // before the table's row arrives, so the conflict surfaces in
                // the row rather than at the argument. The operation is what is
                // wrong, so it says so — the recorded argument span is what
                // tells this error apart from any other mismatch.
                let filter_phase_error = self
                    .filter_args
                    .iter()
                    .any(|sp| e.span.start <= sp.end && sp.start <= e.span.end)
                    && e.kind == crate::workspace::DiagKind::AggregatePlacement;
                let message = if filter_phase_error {
                    // The unifier recorded which phase the placement failure is
                    // about. Reading it from the message made the wording the
                    // classifier: rewording the sentence would have silently
                    // changed which advice a reader got.
                    match e.nested_phase {
                        Some(phase) => rules::place(Place::Where, phase)
                            .expect_err("aggregates and windows are not valid in where predicates"),
                        None => e.msg,
                    }
                } else if e.kind == crate::workspace::DiagKind::TypeMismatch
                    && self
                        .unnest_args
                        .iter()
                        // The error is re-spanned at the application, so the
                        // argument's span overlaps rather than contains it.
                        .any(|sp| e.span.start <= sp.end && sp.start <= e.span.end)
                {
                    "`unnest` needs a list, and this is not one; the element under `value` \
                     comes from a list"
                        .to_string()
                } else {
                    e.msg
                };
                self.errors.push(RawTypeError {
                    module: m,
                    def: i,
                    span: e.span,
                    message,
                    diag_kind: e.kind,
                    kind: RawErrorKind::Def,
                    severity: crate::workspace::Severity::Error,
                    suggestions: e.suggestions,
                });
                self.failed.insert((m, i));
                let v = self.fresh();
                Scheme {
                    failed: true,
                    ..self.generalize(&v, vec![])
                }
            }
        };
        // The tree is built *after* generalization: the open overloads
        // become holes there, and a tree built earlier would report a
        // definition with none.
        // The same facts as a tree over the body, which is what a consumer
        // walks: the maps above are read by `ExprId`, which is a question only
        // a consumer that already knows the id can ask.
        //
        // A definition that failed contributes no stage nodes, exactly as it
        // contributes none to the tree's stages: the chain is closed only when
        // the definition's rows are solved.
        let instances = std::mem::replace(&mut self.instances, saved_instances);
        if !typed_facts.is_empty() {
            let body = &self.defs.get(i).body;
            let holes = self.holes.get(&(m, i)).copied().unwrap_or(0);
            let mut by_site: HashMap<u32, Vec<OverloadUse>> = HashMap::new();
            for ((site, hole), (choice, instance)) in
                self.choices.remove(&(m, i)).unwrap_or_default()
            {
                by_site.entry(site).or_default().push(OverloadUse {
                    hole,
                    choice,
                    instance: instance.finish(self, &gen_map),
                });
            }
            for uses in by_site.values_mut() {
                uses.sort_by_key(|u| u.hole);
            }
            let instances: HashMap<_, _> = instances
                .into_iter()
                .map(|(id, inst)| (id, inst.finish(self, &gen_map)))
                .collect();
            let tree = crate::check::typed::build(
                body,
                holes,
                &crate::check::typed::NodeFacts {
                    stages: if succeeded { stages.as_slice() } else { &[] },
                    combines: if succeeded { combines.as_slice() } else { &[] },
                    view: &|id| typed_facts.get(&id).map(scheme_view),
                    shown: &|id| shown_by_id.get(&id).cloned(),
                    recorded: &|id| recorded_by_id.get(&id).copied(),
                    resolved: &|id| self.resolutions.get(&(m, id)).cloned(),
                    choices: &|id| by_site.get(&id).cloned().unwrap_or_default(),
                    instance: &|id| instances.get(&id).cloned().unwrap_or_default(),
                },
            );
            self.typed_bodies.insert((m, i), tree);
        }

        self.row_stages = saved_stages;
        self.combines = saved_combines;
        self.combine_partials = saved_combine_partials;
        self.filter_args = saved_filter_args;
        if let Some(warnings) = saved_warnings {
            self.warnings = warnings;
        }
        self.schemes.insert((m, i), scheme.clone());
        self.fit_cache.clear();
        Some(scheme)
    }

    /// A clearer message for the one signature mistake the unifier can only
    /// describe from its own point of view.
    ///
    /// When a body's row has a column its signature does not, the two rows
    /// unify one side at a time and the failure surfaces as `no column `x`;
    /// available: …` over the *signature's* columns — naming a column that does
    /// exist and listing the very set that is short. A reader takes that as a
    /// complaint about the query, which is the opposite of what is wrong. Only
    /// the signature comparison knows which side is the declaration, so the
    /// case is detected here instead.
    ///
    /// A signature that names a column the body has not is left to the
    /// unifier: there the ordinary wording is already right.
    ///
    /// A `keyMap` annotation is left to the unifier too. Its row is the *input*
    /// to the rename, so comparing it with the body's row here would report
    /// every renamed column as missing; `coerce` reduces the term first and
    /// then compares the rows that actually correspond.
    pub(crate) fn signature_missing_columns(&self, inferred: &Ty, ann: &Ty) -> Option<String> {
        let (Ty::Con("query", got), Ty::Con("query", want)) =
            (self.resolve(inferred), self.resolve(ann))
        else {
            return None;
        };
        let (got, want) = (got.first()?.clone(), want.first()?.clone());
        // Two shapes are left to the unifier.
        //
        // A `keyMap` signature names the *input* row of a rename, so comparing
        // it with the body's row here would call every renamed column missing;
        // `coerce` reduces the term and compares the rows that correspond.
        //
        // A body whose row still carries a `keyMap` term is itself still
        // constrainable — the signature may legitimately narrow it, and
        // `unify_rows` lets it: `q : query { u_id_v2 = int } = users & prefix
        // "u_" & suffix "_v2"` is well typed even though the pipeline alone
        // produces four columns. Only a body whose row is already fixed can a
        // signature be too narrow for.
        if matches!(self.resolve(&want), Ty::MapKey(..)) || self.keymap_on_spine(&got) {
            return None;
        }
        let (ifields, itail) = self.flatten(&got);
        let (afields, atail) = self.flatten(&want);
        // Only when both rows are fully known: an open one may still grow the
        // missing columns on its own.
        if itail != Ty::Empty || atail != Ty::Empty {
            return None;
        }
        let missing: Vec<&str> = ifields
            .iter()
            .map(|(n, _)| n.as_str())
            .filter(|n| !afields.iter().any(|(k, _)| k == n))
            .collect();
        if missing.is_empty() {
            return None;
        }
        Some(format!(
            "the signature is missing column `{}`; the query has: {}",
            missing.join("`, `"),
            names(&ifields)
        ))
    }

    /// The primitive a definition's body *is*, when the body is a bare
    /// reference to one: `join = innerJoin`, or a helper that is a stage under
    /// another name.
    ///
    /// Such a definition is the stage under another name, so it has to answer
    /// with the stage's own type — the one whose row constraint (`Cons::JoinOut`)
    /// computes the result from the inputs *at each use*. Giving it the
    /// annotation instead would be giving it a closed row term, and a closed term
    /// cannot bind the join's two sides; a later `.column` would then read a row
    /// nothing had finished computing.
    fn primitive_under_alias<'a>(
        &'a self,
        body: &'a ast::Expr,
    ) -> Option<(crate::primitive::Prim, Option<&'a str>)> {
        let ExprKind::Name(n) = &body.kind else {
            return None;
        };
        let Binding::Def(m, d) = self.env.scope.get(n)? else {
            return None;
        };
        // Only a definition in the module being checked: `defs` reads this
        // module's tree, and a name from another module is answered by that
        // module's own check.
        if *m != self.module {
            return None;
        }
        let ExprKind::Primitive(name) = &self.defs.get(*d).body.kind else {
            return None;
        };
        crate::primitive::prim_and_tag(name)
    }

    pub(crate) fn check_def(&mut self, i: usize) -> R<Ty> {
        let def = self.defs.get(i);
        let ann = match &def.ty {
            Some(t) => Some(self.annotation(t).map_err(at(def.span))?),
            None => None,
        };
        if let ExprKind::Sql(_) = def.body.kind {
            // A template's signature is its type: its arity and whether it is
            // a scalar, aggregate, or window function come from the arrows, so
            // there is nothing to infer.
            return match ann {
                Some(t) => Ok(t),
                None => Err(at(def.span)(format!(
                    "`{}` needs a type signature: a `sql` template takes its arity and phase \
                     from it, e.g. `{} : expr ?g ?r string -> expr ?g ?r string = sql \"UPPER($1)\"`",
                    def.name, def.name
                ))),
            };
        }
        // An alias of a join or a set operation is that stage: `join =
        // innerJoin`, `_?_ = innerJoin`, `_<?_ = leftJoin`. Taking the declared
        // row term here would close the join's row, and a closed term cannot bind
        // the stage's two inputs — so the row would stay a variable at every use
        // and `.right_id` would read `?a`. The contract's type is what the stage
        // answers with; the declaration is still checked against it below.
        if let Some((prim, tag)) = self.primitive_under_alias(&def.body) {
            // Own the tag: the borrow is from this module's tree, and the
            // contract's type-building below needs `self` mutably.
            let tag: Option<String> = tag.map(str::to_string);
            let tag = tag.as_deref();
            if prim.has_stage_contract() && matches!(prim, Prim::Join | Prim::Set) {
                let t = ann.ok_or_else(|| {
                    at(def.span)(format!(
                        "`{}` needs a type signature: it is a stage, and its type is what \
                         says which row it answers with",
                        def.name
                    ))
                })?;
                // The declaration is validated against a **throwaway** instance
                // and rolled back, then the stage's own type is rebuilt. Unifying
                // the declaration with the instance that survives would bind the
                // output row to the declaration's term in the *signature's*
                // variables; at a use site the `JoinOut` constraint would then be
                // talking about a row nothing had closed, and `.column` read from
                // it would answer `?a`.
                let (trail, nvars) = (self.trail.len(), self.vars.len());
                let saved = (self.pending.clone(), self.row_stages.clone());
                let check = self.prim_type(prim, tag, def.body.span);
                self.span = def.body.span;
                let verdict = self.coerce(&check, &t).map_err(|msg| {
                    msg.prefixed(&format!("`{}` does not match its signature: ", def.name))
                });
                while self.trail.len() > trail {
                    let (v, old) = self.trail.pop().expect("trail entry");
                    if (v as usize) < nvars {
                        self.vars[v as usize] = old;
                    }
                }
                self.vars.truncate(nvars);
                self.pending = saved.0;
                self.row_stages = saved.1;
                verdict.map_err(at(def.body.span))?;
                let internal = self.prim_type(prim, tag, def.body.span);
                self.span = def.body.span;
                return Ok(internal);
            }
        }
        if let ExprKind::Primitive(name) = &def.body.kind {
            let (prim, tag) = crate::primitive::resolve(name).map_err(at(def.body.span))?;
            let tag: Option<String> = tag.map(str::to_string);
            let tag = tag.as_deref();
            // A primitive's signature is its type: the type annotation is required
            // and describes the primitive's behavior.
            return match ann {
                Some(t) => {
                    // Compare declarations of compiler-typed stages with their
                    // contracts. In particular, `update` must return the merge
                    // of its input and its field values, not a fresh row.
                    if prim.has_stage_contract() {
                        if matches!(prim, Prim::Join | Prim::Set) {
                            // A join and a set operation are the two stages whose
                            // result row is a rule the *constraints* compute: the
                            // join's `Cons::JoinOut` also binds the predicate's two
                            // sides, and the set's `Cons::Set` requires both operands
                            // to expose one row while the answer is the left one.
                            // Neither can be replaced by the declared term without
                            // disconnecting those constraints, so the declaration is
                            // **checked** against a throwaway instance and rolled
                            // back, and the definition keeps the contract's type.
                            //
                            // Checking it is what makes the signature mean
                            // something: `join`/`crossJoin` used to promise `merge ?r
                            // ?s` while the SQL renamed colliding names, and nothing
                            // compared the two.
                            let (trail, nvars) = (self.trail.len(), self.vars.len());
                            let saved = (self.pending.clone(), self.row_stages.clone());
                            let check = self.prim_type(prim, tag, def.body.span);
                            self.span = def.body.span;
                            let verdict = self.coerce(&check, &t).map_err(|msg| {
                                msg.prefixed(&format!(
                                    "`{}` does not match its signature: ",
                                    def.name
                                ))
                            });
                            while self.trail.len() > trail {
                                let (v, old) = self.trail.pop().expect("trail entry");
                                if (v as usize) < nvars {
                                    self.vars[v as usize] = old;
                                }
                            }
                            self.vars.truncate(nvars);
                            self.pending = saved.0;
                            self.row_stages = saved.1;
                            verdict.map_err(at(def.body.span))?;
                            // The contract's type, not the declaration: the two
                            // agree (checked above), and the contract's carries the
                            // `JoinOut` constraint that computes the output row
                            // from the *inputs at each use*. A declaration is a
                            // closed term in the signature's variables, so a use
                            // that reads a column out of the result would see a row
                            // the constraint never finished computing.
                            let internal = self.prim_type(prim, tag, def.body.span);
                            self.span = def.body.span;
                            return Ok(internal);
                        }
                        // Every other contract primitive's declared type *is* its
                        // rule (`update` returns the merge of its input and its
                        // fields, `omit` the input minus one label, and so on), so
                        // the annotation is compared with the rule and is also what
                        // the definition answers with.
                        let internal = self.prim_type(prim, tag, def.body.span);
                        self.span = def.body.span;
                        self.coerce(&internal, &t)
                            .map_err(|msg| {
                                msg.prefixed(&format!(
                                    "`{}` does not match its signature: ",
                                    def.name
                                ))
                            })
                            .map_err(at(def.body.span))?;
                        return Ok(t);
                    }
                    Ok(t)
                }
                None => Err(at(def.span)(format!(
                    "`{}` needs a type signature: a `primitive` takes its type \
                     from it, e.g. `{} : query ?r -> query ?r' = primitive \"__prefix\"`",
                    def.name, def.name
                ))),
            };
        }
        // A record introduction may lift individual fields. Propagate its
        // expected schema through any enclosing lambdas, rather than comparing
        // the synthesized arrow (where those fields still have raw types).
        let mut introduction = &def.body.kind;
        while let ExprKind::Lambda(_, body) = introduction {
            introduction = &body.kind;
        }
        let t = match (&ann, introduction) {
            (Some(expected), ExprKind::Record(_)) => {
                self.check(&mut Vec::new(), &def.body, expected)?
            }
            _ => self.infer(&mut Vec::new(), &def.body)?,
        };
        if let Some(a) = &ann {
            self.span = def.body.span;
            if let Some(msg) = self.signature_missing_columns(&t, a) {
                return Err(at(def.body.span)(msg));
            }
            self.coerce(&t, a)
                .map_err(|msg| {
                    let mut msg =
                        msg.prefixed(&format!("`{}` does not match its signature: ", def.name));
                    // A signature may give a parameter a per-use index while the
                    // body's lambda leaves the parameter bare. The mismatch then
                    // reads as "this expression reads a row" at the whole body,
                    // which does not say that the two mentions of the parameter
                    // are the thing to annotate.
                    if let Some(hint) = self.rank_two_body_hint(a, &def.body) {
                        msg.message.push_str(&hint);
                    }
                    msg
                })
                .map_err(at(def.body.span))?;
            // A literal body keeps the default kind `infer` recorded for it.
            // `coerce` accepts `"x"` against `date` because a string literal
            // widens, but widening is not a *type* the literal was recorded
            // with, so
            //
            //     userInputDate : date = "2025-12-31"
            //
            // read the literal back as `string` -- the definition said `date`
            // and its own body disagreed. `check` re-records a literal at the
            // type its expectation demands (see the note there); a definition
            // body reaches its type by `coerce` instead, so it re-records the
            // same way here, against the signature.
            if let ast::ExprKind::Lit(l) = &def.body.kind {
                let lifted = match self.resolve(a) {
                    Ty::Con("expr", args) if args.len() == 3 => args[2].clone(),
                    other => other,
                };
                self.uses.retain(|(id, ..)| *id != def.body.id);
                self.uses
                    .push((def.body.id, def.body.span, lifted, lit_name(l)));
            }
        }
        self.solve()?;
        let t = ann.unwrap_or(t);
        // A member of an overload set is picked by its signature alone, so
        // no use can fill holes of its own: it resolves them like a query.
        let candidate = matches!(
            self.env.scope.get(&def.name),
            Some(Binding::Overloads(module, _)) if *module == self.module
        );
        if candidate || matches!(self.resolve(&t), Ty::Con("query", _)) {
            // A query is normalized, so its overloads must be resolved. Rank
            // them *before* leftover literals are defaulted: `coalesce 0
            // .amount` still has a polymorphic `0`, and defaulting it to `int`
            // can leave no candidate where the nullable signature fits.
            self.arbitrate_pending(false)?;
            self.solve()?;
            self.default_lits();
            self.solve()?;
            self.arbitrate_pending(true)?;
        } else {
            // A non-query definition is not normalized, so its overloads may
            // stay open for its users. One that no candidate can satisfy is an
            // error already, though: without this it stays hidden until
            // something uses the definition (`.a + "x"`). Leftover literals
            // stay polymorphic (`.age >= 18` keeps its type), so this only
            // reports, and never narrows, what the definition inferred.
            if let Some((
                Cons::Overload {
                    name,
                    module,
                    cands,
                    target,
                    ..
                },
                sp,
            )) = self.first_unsatisfiable()
            {
                let msg = self.no_overload_at(module, &name, &cands, &target, sp);
                return Err(TyErr {
                    nested_phase: msg.nested_phase,
                    span: sp,
                    kind: msg.kind,
                    msg: msg.message,
                    suggestions: Vec::new(),
                });
            }
            // What is still open is a choice the definition leaves to its
            // users. Ranking it now keeps the *signature* honest — `adult =
            // .age >= 18` is `expr { age = a | ?b } bool`, not a result type
            // nobody can name — while the argument types stay as open as they
            // were.
            for (c, sp) in self.pending.clone() {
                if let Cons::Overload {
                    name,
                    module,
                    cands,
                    target,
                    origin,
                } = c
                {
                    let fits = self.fitting(module, &cands, &target);
                    // A function's caller supplies its arguments: don't default
                    // an open one to non-null before the function is applied.
                    let function = matches!(self.resolve(&t), Ty::Fun(..));
                    let ranked = self.prefer(module, &fits, &target, function);
                    if ranked.len() == 1 {
                        self.choose(module, ranked[0], &target, &origin, &name, sp)
                            .map_err(|fail| TyErr {
                                nested_phase: fail.nested_phase,
                                span: sp,
                                kind: fail.kind,
                                msg: fail.message,
                                suggestions: Vec::new(),
                            })?;
                    }
                }
            }
        }
        // Let a supplied query fix field order and nullability first. Only at
        // generalization infer still-open input rows from their field requirements.
        self.solve_rows(Some(&t))?;
        Ok(t)
    }

    /// Choose the overloads that this definition can still resolve, ranking
    /// the survivors by the shape of their arguments.
    ///
    /// With `raise` false a tie is left pending — it may still be broken by a
    /// literal's default or by a later constraint. With `raise` true the
    /// definition cannot wait any more, and a tie is the `ambiguous use` error.
    /// A stable name for an open overload: what it is, not where it was written.
    ///
    /// Two constraints with the same name, candidate set and target describe the
    /// same choice, so a caller that filled one of them means the same thing
    /// afterwards. The printed type is the fingerprint: it is already canonical —
    /// the same types print the same way — and it costs nothing next to checking.
    fn overload_key(&mut self, c: &Cons) -> String {
        let Cons::Overload {
            name,
            module,
            cands,
            target,
            ..
        } = c
        else {
            return String::new();
        };
        format!("{module}:{name}:{cands:?}:{}", self.show(target))
    }

    fn arbitrate_pending(&mut self, raise: bool) -> Result<(), TyErr> {
        for (c, sp) in self.pending.clone() {
            let Cons::Overload {
                name,
                module,
                cands,
                target,
                origin,
            } = c
            else {
                continue;
            };
            let fits = self.fitting(module, &cands, &target);
            if fits.is_empty() {
                // Some literals may still be waiting for their default; the
                // arbitrary-arity message comes from the final pass.
                continue;
            }
            let ranked = self.prefer(module, &fits, &target, false);
            if let [winner] = ranked.as_slice() {
                self.choose(module, *winner, &target, &origin, &name, sp)
                    .map_err(|fail| TyErr {
                        nested_phase: fail.nested_phase,
                        span: sp,
                        kind: fail.kind,
                        msg: fail.message,
                        suggestions: Vec::new(),
                    })?;
                continue;
            }
            if !raise {
                continue;
            }
            let shown: Vec<String> = ranked.iter().map(|&i| self.cand_shown(module, i)).collect();
            let msg = format!(
                "ambiguous use of `{}` at type {}; candidates: {}",
                op_name(&name),
                self.show(&target),
                shown.join(", ")
            );
            return Err(TyErr {
                nested_phase: None,
                span: sp,
                kind: crate::workspace::DiagKind::Overload,
                msg,
                suggestions: Vec::new(),
            });
        }
        Ok(())
    }

    /// The first open overload with no candidates left once leftover
    /// literals are defaulted. A single trial covers every overload, so the
    /// cost stays linear in their number. Leaves the checker as it found it.
    pub(crate) fn first_unsatisfiable(&mut self) -> Option<(Cons, Span)> {
        let (trail, nvars) = (self.trail.len(), self.vars.len());
        let saved = self.pending.clone();
        self.default_lits();
        let _ = self.solve();
        let mut found = None;
        for (c, sp) in &saved {
            if let Cons::Overload {
                module,
                cands,
                target,
                ..
            } = c
            {
                if self.fitting(*module, cands, target).is_empty() {
                    found = Some((c.clone(), *sp));
                    break;
                }
            }
        }
        while self.trail.len() > trail {
            let (v, old) = self.trail.pop().expect("trail entry");
            if (v as usize) < nvars {
                self.vars[v as usize] = old;
            }
        }
        self.vars.truncate(nvars);
        self.pending = saved;
        found
    }

    pub(crate) fn default_lits(&mut self) {
        let lits: Vec<(&'static str, Ty)> = self
            .pending
            .iter()
            .filter_map(|(c, _)| match c {
                Cons::Lit { lit, target } => Some((*lit, target.clone())),
                _ => None,
            })
            .collect();
        for (lit, target) in lits {
            if let Ty::Var(_) = self.resolve(&target) {
                let _ = self.unify(&target, &con(lit));
            }
        }
    }

    pub(crate) fn annotation(&mut self, t: &TypeExpr) -> Result<Ty, Fail> {
        self.kinded(t, &mut HashMap::new(), Kind::Type)
    }

    fn kinded(
        &mut self,
        t: &TypeExpr,
        names: &mut HashMap<String, Ty>,
        kind: Kind,
    ) -> Result<Ty, Fail> {
        let ty = self.conv_with_kind(t, names, kind)?;
        if kind_of(&ty, &self.vars) != kind {
            return Err(Fail::from(format!(
                "expected {kind:?}, found {}",
                self.show(&ty)
            )));
        }
        Ok(ty)
    }

    pub(crate) fn conv_with_kind(
        &mut self,
        t: &TypeExpr,
        names: &mut HashMap<String, Ty>,
        expected_kind: Kind,
    ) -> Result<Ty, Fail> {
        // Mapper arguments use their own surface grammar (`id`, `prefix
        // "..."`, `suffix "..."`, `prependSym k`, `compose ...`), rather than
        // ordinary type constructors, so they are converted by their own
        // routine.
        if expected_kind == Kind::KeyMap {
            return self.conv_keymap(t, names);
        }
        match t {
            TypeExpr::Nat(..) => Err(Fail::from(
                "a number is not a type; `decimal p s` is the type that takes one",
            )),
            TypeExpr::App {
                head,
                args,
                var,
                poly,
                ..
            } => {
                if *poly {
                    if !args.is_empty() {
                        return Err(Fail::from(format!(
                            "`??{head}` is a row-polymorphic type variable and takes no arguments"
                        )));
                    }
                    // `??` marks a per-use index, and both index kinds have one:
                    // `??r` a row, `??g` a phase. Anything else has no notion of
                    // "each mention its own".
                    if !matches!(expected_kind, Kind::Row | Kind::Phase) {
                        return Err(poly_out_of_place(head));
                    }
                    let key = format!("??{head}");
                    if let Some(t) = names.get(&key) {
                        return Ok(t.clone());
                    }
                    let id = self.poly_next;
                    self.poly_next += 1;
                    let t = Ty::Poly(id, head.clone(), expected_kind);
                    names.insert(key, t.clone());
                    return Ok(t);
                }
                if *var {
                    if !args.is_empty() {
                        return Err(Fail::from(format!(
                            "`?{head}` is a type variable and takes no arguments"
                        )));
                    }
                    return Ok(self.rigid_with_kind(head, names, expected_kind));
                }
                let Some(&(name, arity)) = CONS.iter().find(|(n, _)| *n == head.as_str()) else {
                    if args.is_empty() {
                        // A bare name is a type *constructor*, and type names
                        // are closed. It is never a variable: variables are
                        // written `?a`. The old rule was "one lowercase letter",
                        // which made `amount = decimal` — and `x = m`, where `m`
                        // was a one-letter typo — a fresh variable per use, so
                        // one column was an `int` in one definition and a
                        // `string` in another. Checked, and wrong.
                        return Err(Fail::kinded(
                            crate::workspace::DiagKind::UnknownName,
                            unknown_type_name(head),
                        ));
                    }
                    return Err(Fail::from(format!("unknown type constructor `{head}`")));
                };
                if args.len() != arity {
                    return Err(Fail::from(format!(
                        "`{name}` takes {arity} type argument(s), got {}",
                        args.len()
                    )));
                }
                match name {
                    "decimal" => {
                        // Each parameter is a number, or a variable that a use
                        // site binds to one — `decimal p s` in a signature is
                        // the same type as `decimal 10 2` written out.
                        let mut params = Vec::new();
                        for arg in &args[..2] {
                            match arg {
                                TypeExpr::Nat(n, _) => params.push(Ty::Nat(*n)),
                                TypeExpr::App {
                                    head,
                                    args,
                                    var: true,
                                    ..
                                } if args.is_empty() => params.push(self.rigid(head, names)),
                                _ => {
                                    return Err(Fail::from(
                                        "`decimal` takes two numbers — `decimal 10 2` \
                                                is ten digits with two after the point; a \
                                                signature may also write `decimal p s` and let \
                                                the use site decide",
                                    ))
                                }
                            }
                        }
                        // A pair of literals is checked where it is written; a
                        // parameter is not, because its value comes from the use.
                        if let (Ty::Nat(p), Ty::Nat(s_)) = (&params[0], &params[1]) {
                            if s_ > p {
                                return Err(Fail::from(format!(
                                    "`decimal {p} {s_}` has more digits after the point than \
                                     it has digits; write `decimal {s_} {s_}` or widen the \
                                     precision"
                                )));
                            }
                            if *p == 0 || *p > 38 {
                                return Err(Fail::from(format!(
                                    "`decimal` precision must be between 1 and 38, and this is \
                                     {p}; 38 is what every engine in the portable family \
                                     supports"
                                )));
                            }
                        }
                        Ok(Ty::Con("decimal", params))
                    }
                    "row" => Ok(record(self.kinded(&args[0], names, Kind::Row)?)),
                    "expr" => {
                        let g = self.kinded(&args[0], names, Kind::Phase)?;
                        let r = self.conv_with_kind(&args[1], names, Kind::Row)?;
                        if kind_of(&r, &self.vars) != Kind::Row && !is_join(&r) {
                            return Err(Fail::from(
                                "expected an input row or a join context in `expr`",
                            ));
                        }
                        let a = self.kinded(&args[2], names, Kind::Type)?;
                        Ok(expr(g, r, a))
                    }
                    // `keyMap ?m ?r` is the row term for applying mapper `m` to
                    // row `r`. Both arguments are kinded: `m` is `KeyMap`, `r`
                    // is `Row`, and the result is a `Row`.
                    "keyMap" => {
                        let m = self.conv_keymap(&args[0], names)?;
                        if kind_of(&m, &self.vars) != Kind::KeyMap {
                            return Err(Fail::from(
                                "kind mismatch: `keyMap` expects a mapper of kind `KeyMap`",
                            ));
                        }
                        let r = self.kinded(&args[1], names, Kind::Row)?;
                        // R-KeyMap-Closed applies here too: a `keyMap` written
                        // in a signature with a known row reduces at once, so
                        // `keyMap (prefix "u_") { id = int }` reads as the
                        // renamed row rather than staying symbolic.
                        match reduce_mapkey(&m, &r) {
                            Some(reduced) => Ok(reduced),
                            None => Ok(Ty::MapKey(Box::new(m), Box::new(r))),
                        }
                    }
                    // `merge ?r ?s` — right wins on a name collision, and names
                    // only in `s` are appended.
                    "merge" => {
                        let l = self.kinded(&args[0], names, Kind::Row)?;
                        let r = self.kinded(&args[1], names, Kind::Row)?;
                        Ok(merge_rows(l, r))
                    }
                    // `joinOverlay ?l ?r` — the row a join produces: the left
                    // keeps its names, a right column whose name the left has is
                    // renamed. A different function from `merge`, which is why it
                    // has its own name rather than a flag.
                    "joinOverlay" => {
                        let l = self.kinded(&args[0], names, Kind::Row)?;
                        let r = self.kinded(&args[1], names, Kind::Row)?;
                        Ok(join_overlay(l, r))
                    }
                    // `removeKey ?k ?r` — drop the column named by the label `k`
                    // from row `r`. The label is a type (a `symbol ?k` variable
                    // or a `Sym` literal), so the signature links `k` to the
                    // result. It reduces at once when both are known.
                    "removeKey" => {
                        let k = self.kinded(&args[0], names, Kind::Type)?;
                        let r = self.kinded(&args[1], names, Kind::Row)?;
                        match reduce_removekey(&k, &r) {
                            Some(reduced) => Ok(reduced),
                            None => Ok(remove_key(k, r)),
                        }
                    }
                    // `present ?k ?r` — `r` with its nullable field `k` made
                    // non-null. Same shape as `removeKey`: the label is a type,
                    // so the signature links `k` to the result and the term
                    // reduces as soon as both are known.
                    "present" => {
                        let k = self.kinded(&args[0], names, Kind::Type)?;
                        let r = self.kinded(&args[1], names, Kind::Row)?;
                        Ok(present_field(k, r))
                    }
                    "mapValue" => {
                        let mapper = self.conv_value_mapper(&args[0], names)?;
                        let values = self.kinded(&args[1], names, Kind::Row)?;
                        // Keep the introduction form. A record argument can use it
                        // to infer the input and phase even before its values are known.
                        Ok(stuck(RowOp::MapValue, vec![mapper, values]))
                    }
                    // `keymapper m` introduces a `KeyMap`-kinded variable `m`,
                    // for a signature that takes a mapper as an argument:
                    //   keyMap : keymapper m -> query ?r -> query (keyMap ?m ?r)
                    "keymapper" | "valuemapper" => {
                        let TypeExpr::App { head, args, .. } = &args[0] else {
                            return Err(Fail::from(format!("`{name}` needs a type variable")));
                        };
                        if !args.is_empty() {
                            return Err(Fail::from(format!("`{name}` needs a bare type variable")));
                        }
                        let kind = if name == "keymapper" {
                            Kind::KeyMap
                        } else {
                            Kind::ValueMap
                        };
                        Ok(self.rigid_with_kind(head, names, kind))
                    }
                    // `symbol ?k` — a column label. It is carried as a `keyLabel`
                    // marker around a `Type` variable, so `infer_app` can
                    // recognise a key parameter and read the stage off the
                    // result. The call site binds the variable to the literal's
                    // `Sym`.
                    "symbol" => {
                        let TypeExpr::App { head, args, .. } = &args[0] else {
                            return Err(Fail::from("`symbol` needs a type variable"));
                        };
                        if !args.is_empty() {
                            return Err(Fail::from("`symbol` needs a bare type variable"));
                        }
                        let k = self.symbol_var(head, names)?;
                        Ok(Ty::Con("keyLabel", vec![k]))
                    }
                    _ => {
                        let expected_kinds = expected_arg_kinds(name);
                        let args = args
                            .iter()
                            .enumerate()
                            .map(|(i, a)| {
                                let kind = expected_kinds.get(i).copied().unwrap_or(Kind::Type);
                                self.kinded(a, names, kind)
                            })
                            .collect::<Result<_, _>>()?;
                        Ok(Ty::Con(name, args))
                    }
                }
            }
            TypeExpr::Record { fields, tail, .. } => {
                // A bare record denotes a schema in a row slot, a record value type in a value slot.
                let mut fs: Vec<(String, Ty)> = Vec::new();
                for f in fields {
                    let (k, v) = (&f.name, &f.ty);
                    if fs.iter().any(|(o, _)| o == k) {
                        return Err(Fail::from(format!(
                            "field `{k}` appears twice in a record type"
                        )));
                    }
                    let v = self.kinded(v, names, Kind::Type)?;
                    fs.push((k.clone(), v));
                }
                let tail = match tail {
                    Some(n) => {
                        let t = self.rigid_with_kind(n, names, Kind::Row);
                        if kind_of(&t, &self.vars) != Kind::Row {
                            return Err(Fail::from(format!("expected Row for tail `?{n}`")));
                        }
                        t
                    }
                    None => Ty::Empty,
                };
                let schema = row_or_tail(fs, tail);
                Ok(if expected_kind == Kind::Type {
                    record(schema)
                } else {
                    schema
                })
            }
            TypeExpr::Fun(a, b) => Ok(fun(
                self.kinded(a, names, Kind::Type)?,
                self.kinded(b, names, Kind::Type)?,
            )),
            // A string in type position is a `symbol`: the label a row former
            // records. `removeKey "a" ?r` is how `omit "a"` states its result, and
            // printing it any other way makes `--types` unwritable — the reader is
            // told the type of their definition in a notation no file can contain.
            //
            // A key mapper's affix is the same thing and is handled by
            // `conv_keymap`, which needs the literal for a different reason: the
            // mapping is part of the type, so it must be known at check time.
            TypeExpr::Str(s, _) => Ok(Ty::Sym(s.clone())),
            TypeExpr::Error(_) => Ok(self.fresh()),
        }
    }

    /// A value mapper is a constructor awaiting its value.
    fn conv_value_mapper(
        &mut self,
        t: &TypeExpr,
        names: &mut HashMap<String, Ty>,
    ) -> Result<Ty, Fail> {
        if let TypeExpr::App {
            head,
            args,
            var: false,
            ..
        } = t
        {
            if let Some((name, kinds)) = mapper_parameters(head, args.len()) {
                let indices = args
                    .iter()
                    .zip(kinds)
                    .map(|(arg, kind)| self.kinded(arg, names, *kind))
                    .collect::<Result<_, _>>()?;
                return Ok(Ty::Con(name, indices));
            }
        }
        match t {
            TypeExpr::App {
                head,
                args,
                var: true,
                poly: false,
                ..
            } if args.is_empty() => Ok(self.rigid(head, names)),
            TypeExpr::Str(name, _) if value_map_of(name).is_some() => Ok(Ty::Sym(name.clone())),
            TypeExpr::App {
                head,
                args,
                var: false,
                ..
            } if args.is_empty() => match head.as_str() {
                "AsNullable" => Ok(Ty::Sym("nullable".to_string())),
                "AsList" => Ok(Ty::Sym("list".to_string())),
                "Id" => Ok(Ty::Sym("id".to_string())),
                _ => Err(Fail::from(format!("unknown value mapper `{head}`"))),
            },
            _ => Err(Fail::from(
                "expected a value mapper, such as `list`, `(expr col ?r)` or a wrapper label",
            )),
        }
    }

    pub(crate) fn rigid(&mut self, name: &str, names: &mut HashMap<String, Ty>) -> Ty {
        self.rigid_with_kind(name, names, Kind::Type)
    }

    /// Convert a `KeyMap`-kinded type symbol: `(prefix "u_")`, `(suffix "s")`,
    /// `(compose f g)`, `id`, or a bare *variable* of kind `KeyMap`.
    ///
    /// The result is a `Ty`, not a closed `KeyMap`, because a signature may be
    /// polymorphic in the mapping: `keyMap ?m ?r` with `m` a variable is how a
    /// helper such as `addPrefix = p => q => q & prefix p` is typed. The term
    /// is retained with the variable in place and reduces once that variable is
    /// bound to a constructor.
    ///
    /// A concrete `prefix`/`suffix` mapper needs a **literal** affix: it decides the
    /// output row's labels, so there has to be something to apply. A variable
    /// is accepted precisely because it is deferred rather than applied.
    pub(crate) fn conv_keymap(
        &mut self,
        t: &TypeExpr,
        names: &mut HashMap<String, Ty>,
    ) -> Result<Ty, Fail> {
        let TypeExpr::App { head, args, .. } = t else {
            return Err(Fail::from(
                "expected a key mapper, such as `(prefix \"u_\")`",
            ));
        };
        match head.as_str() {
            "id" => {
                if !args.is_empty() {
                    return Err(Fail::from("`id` takes no type argument"));
                }
                Ok(KeyMap::Id.to_ty())
            }
            // `renameSym ?to ?from` — the rename mapper. Both labels are
            // `symbol` variables, so it stays open until the call site binds
            // them, exactly as `prependSym` does.
            "renameSym" => {
                let [to, from] = args.as_slice() else {
                    return Err(Fail::from("`renameSym` takes two symbol arguments"));
                };
                let mut bare = |t: &TypeExpr| -> Result<Ty, Fail> {
                    let TypeExpr::App { head, args, .. } = t else {
                        return Err(Fail::from("`renameSym` needs bare symbol variables"));
                    };
                    if !args.is_empty() {
                        return Err(Fail::from("`renameSym` needs bare symbol variables"));
                    }
                    self.symbol_var(head, names)
                };
                // `(from, to)`, the order `KeyMap::Rename` and `to_ty` use. The
                // two labels were briefly stored `(to, from)` here while the
                // decoder read `(from, to)`, which applied the rename backwards:
                // `rename "years" "age"` looked for a column called `years`, found
                // none, and left the row alone — with the right SQL, because the
                // normalizer reads the names from the value rather than the type.
                let (f, t) = (bare(from)?, bare(to)?);
                Ok(Ty::Con("labelRename", vec![f, t]))
            }
            "prefix" | "suffix" => {
                let [arg] = args.as_slice() else {
                    return Err(Fail::from(format!(
                        "`{head}` takes one type argument, the affix"
                    )));
                };
                // A variable affix cannot be a witness: the affix decides the
                // output labels, so it must be known here.
                let affix = string_literal_of(arg).ok_or_else(|| {
                    format!(
                        "`{head}` needs a string literal affix, such as `({head} \"u_\")`: \
                         the mapping is part of the type, so it must be known when the \
                         query is checked"
                    )
                })?;
                let km = if head == "prefix" {
                    KeyMap::Prefix(affix)
                } else {
                    KeyMap::Suffix(affix)
                };
                Ok(km.to_ty())
            }
            // `prependSym k` / `appendSym k` — a prefix or suffix mapper whose
            // label is a `symbol ?k` variable. It stays open until the call site
            // binds `k` to a literal, then `resolve_mapper` turns it into the
            // concrete `KeyAffix`. Unlike `prefix "x"`, no literal is needed.
            "prependSym" | "appendSym" => {
                let [label] = args.as_slice() else {
                    return Err(Fail::from(format!("`{head}` takes one symbol argument")));
                };
                let TypeExpr::App {
                    head: lh, args: la, ..
                } = label
                else {
                    return Err(Fail::from(format!("`{head}` needs a symbol variable")));
                };
                if !la.is_empty() {
                    return Err(Fail::from(format!("`{head}` needs a bare symbol variable")));
                }
                let k = self.symbol_var(lh, names)?;
                let tag = if head == "prependSym" {
                    "labelPrefix"
                } else {
                    "labelSuffix"
                };
                Ok(Ty::Con(tag, vec![k]))
            }
            "compose" => {
                let [f, g] = args.as_slice() else {
                    return Err(Fail::from("`compose` takes two key mappers"));
                };
                // Fusing two *concrete* mappers is sound and cheap; if either is
                // a variable the composition stays symbolic.
                let f = self.conv_keymap(f, names)?;
                let g = self.conv_keymap(g, names)?;
                match (KeyMap::of_ty(&f), KeyMap::of_ty(&g)) {
                    (Some(f), Some(g)) => Ok(KeyMap::Compose(Box::new(f), Box::new(g)).to_ty()),
                    _ => Ok(Ty::Con("KeyMapCompose", vec![f, g])),
                }
            }
            other => {
                // The mapper constructors are deliberately lowercase surface
                // forms. Keep the former capitalized spellings out of the
                // fallback for bare mapper variables, so they cannot quietly
                // act as aliases (especially `Id`, which has no arguments).
                if matches!(other, "Id" | "Prefix" | "Suffix" | "Compose") {
                    return Err(Fail::from(format!(
                        "unknown key mapper `{other}`; expected `id`, `(prefix \"s\")`, \
                         `(suffix \"s\")`, `(compose f g)`, or a mapper variable"
                    )));
                }
                if args.is_empty() {
                    // Known type/value constructors are not mapper variables.
                    // Rejecting them here keeps the four kinds disjoint even
                    // though both a mapper variable and a type variable are
                    // represented by a bare identifier in the syntax.
                    if CONS
                        .iter()
                        .any(|(name, arity)| *name == other && *arity == 0)
                        || matches!(other, "AsNullable" | "AsList")
                    {
                        return Err(Fail::from(format!(
                            "kind mismatch: `{other}` is not a key mapper"
                        )));
                    }
                    // A bare variable of kind KeyMap, bound by `keymapper` in a
                    // signature or inferred at a use. This is the deferred case:
                    // it carries no transformation yet.
                    return Ok(self.rigid_with_kind(other, names, Kind::KeyMap));
                }
                Err(Fail::from(format!(
                    "unknown key mapper `{other}`; expected `id`, `(prefix \"s\")`, \
                     `(suffix \"s\")`, `(compose f g)`, or a mapper variable"
                )))
            }
        }
    }

    /// A `symbol ?k` label variable. A signature may use the same name for a
    /// row and a label (`query ?k -> ... prependSym ?k`), and without this
    /// check the label silently borrows the row variable's binding; the
    /// resulting type is cyclic and used to overflow the stack later.
    fn symbol_var(&mut self, name: &str, names: &mut HashMap<String, Ty>) -> Result<Ty, Fail> {
        let t = self.rigid_with_kind(name, names, Kind::Type);
        let found = kind_of(&t, &self.vars);
        if found != Kind::Type {
            return Err(Fail::from(format!(
                "`?{name}` is used as a symbol label but has kind {found:?}; a column label is \
                 an ordinary type variable, so give the label its own `?` variable"
            )));
        }
        Ok(t)
    }

    pub(crate) fn rigid_with_kind(
        &mut self,
        name: &str,
        names: &mut HashMap<String, Ty>,
        kind: Kind,
    ) -> Ty {
        if let Some(t) = names.get(name) {
            return t.clone();
        }
        // A parameter's annotation names a type the argument has, not one the
        // definition promises to work at universally (see `Checker::par_ann`).
        let t = if self.par_ann {
            Ty::Var(self.fresh_with(false, true, kind))
        } else {
            Ty::Rigid(self.fresh_with(false, true, kind), name.to_string())
        };
        names.insert(name.to_string(), t.clone());
        t
    }

    /// Fresh copy of a scheme; its deferred constraints join the pending set.
    /// Its holes become overload uses at `site`. Fails when the definition
    /// leaves more open overloads than an encoded origin can hold.
    pub(crate) fn instantiate(
        &mut self,
        s: &Scheme,
        span: Span,
        site: Option<u32>,
    ) -> Result<(Ty, PendingInstance), Fail> {
        let mut map = HashMap::new();
        let t = self.inst(&s.ty, &mut map, &s.gens);
        for c in &s.cons {
            let mut c = c.map(&mut |t| self.inst(t, &mut map, &s.gens));
            if let (Cons::Overload { origin, .. }, Some(site)) = (&mut c, site) {
                if let Origin::Hole(k) = *origin {
                    // Resolved as hole `k` of the definition used at `site`.
                    // A limit of the *encoding* (8 bits of hole, 23 of site), not a
                    // mistake: the definition is well typed and this implementation
                    // cannot hold the origin. Tagged so it reads as the edge of what
                    // the compiler covers rather than as a wrong program.
                    let encoded = encode(site, k).ok_or_else(|| {
                        Fail::kinded(
                            crate::workspace::DiagKind::Limit,
                            "too many open overloads: this definition is used where it would need \
                             more than 256 unresolved overloaded names; give it a type signature",
                        )
                    })?;
                    *origin = Origin::Site(encoded);
                }
            }
            self.pending.push((c, span));
        }
        let mut result = &t;
        while let Ty::Fun(_, rest) = result {
            result = rest;
        }
        let result = match result {
            Ty::Con("expr", args) => args.last().cloned(),
            _ => None,
        };
        Ok((t, PendingInstance { args: map, result }))
    }

    /// Replace every `??` marker in `t` with a fresh variable of the marker's
    /// kind.
    ///
    /// This is what makes `??r`/`??g` mean "a different index at each mention".
    /// The substitution happens at each **mention**, so the uses never meet: a
    /// helper taking `expr col ??r string` can be used on both sides of a join,
    /// and each side's row is its own. Bindings are followed first, so a
    /// parameter whose variable was already bound to a marker-containing type by
    /// an earlier mention still gets a fresh index on the next one.
    ///
    /// Fresh variables are ordinary variables — not `Poly` — so an ordinary use
    /// is an ordinary expression once it is freshened, and nothing downstream has
    /// to know this marker exists. Whether such a variable may then be passed to
    /// another marker is decided in unification: only an uncommitted variable
    /// may adopt a marker (`Checker::poly_into_var`); a value that already
    /// carries its own row or phase is refused with the argument rule.
    pub(crate) fn freshen_poly(&mut self, t: &Ty) -> Ty {
        // Follow bindings *before* matching. A bare parameter's variable is bound
        // to the type of its first use, and when that use is a `??r` argument the
        // binding contains the marker itself:
        //
        //     two = (p : expr col ??r string) => x & where (.name == p)
        //     h   = q => two q          -- q := expr col ??r string
        //     w   = q => (two q) & leftJoin (h q) (…)
        //
        // Without this resolve, the second mention of `q` saw the *first*
        // marker instead of getting a fresh row, and two markers met as
        // “`??r` (written twice) cannot unify” — an error about text the
        // reader never wrote. Resolving first makes every mention of a
        // rank-2 parameter a mention, which is what its type says.
        let t = self.resolve(t);
        match &t {
            // The flags match what `rigid_with_kind` gives an ordinary `?r`: a row
            // variable is *not* `row_or_win` (that flag marks "may be a row or a
            // win", which is a different question) and it is non-null. Getting them
            // the wrong way round made the fresh variable refuse to stand where a
            // row belongs, and the failure surfaced as a phase error on the wrong
            // operand.
            // The fresh variable has the marker's own kind: `??r` becomes a row
            // variable and `??g` a phase variable. The flags match what
            // `rigid_with_kind` gives an ordinary `?r` — a row variable is *not*
            // `row_or_win` (that flag marks "may be a row or a win", a different
            // question) and it is non-null.
            Ty::Poly(_, _, kind) => Ty::Var(self.fresh_with(false, true, *kind)),
            Ty::Con(n, args) => Ty::Con(n, args.iter().map(|a| self.freshen_poly(a)).collect()),
            Ty::Fun(a, b) => fun(self.freshen_poly(a), self.freshen_poly(b)),
            Ty::Row(fs, tail) => {
                let fs = fs
                    .iter()
                    .map(|(k, v)| (k.clone(), self.freshen_poly(v)))
                    .collect();
                row(fs, self.freshen_poly(tail))
            }
            Ty::MapKey(km, r) => Ty::MapKey(
                Box::new(self.freshen_poly(km)),
                Box::new(self.freshen_poly(r)),
            ),
            Ty::Stuck(op, args) => {
                Ty::Stuck(*op, args.iter().map(|t| self.freshen_poly(t)).collect())
            }
            other => other.clone(),
        }
    }

    pub(crate) fn inst(&mut self, t: &Ty, map: &mut HashMap<u32, Ty>, gens: &[GenInfo]) -> Ty {
        match self.resolve(t) {
            Ty::Gen(k) => {
                if let Some(t) = map.get(&k) {
                    return t.clone();
                }
                let g = &gens[k as usize];
                let id = self.fresh_with(g.row_or_win, g.nonnull, g.kind);
                let n = Ty::Var(id);
                map.insert(k, n.clone());
                n
            }
            Ty::KeyAffix(n, s) => Ty::KeyAffix(n, s.clone()),
            Ty::Nat(n) => Ty::Nat(n),
            // `??r` is not a scheme variable: it is a *local* polymorphism marker,
            // and instantiation leaves it in place so that each use inside the body
            // freshens it independently (see `freshen_poly`).
            Ty::Poly(v, n, k) => Ty::Poly(v, n.clone(), k),
            Ty::Con(n, args) => Ty::Con(n, args.iter().map(|a| self.inst(a, map, gens)).collect()),
            Ty::Fun(a, b) => fun(self.inst(&a, map, gens), self.inst(&b, map, gens)),
            Ty::Row(fs, tail) => {
                let fs = fs
                    .iter()
                    .map(|(k, v)| (k.clone(), self.inst(v, map, gens)))
                    .collect();
                row(fs, self.inst(&tail, map, gens))
            }
            // The mapper is instantiated too: a use of a deferred `prefix p` gets
            // its own mapper variable, which the affix argument then binds.
            Ty::MapKey(km, row) => Ty::MapKey(
                Box::new(self.inst(&km, map, gens)),
                Box::new(self.inst(&row, map, gens)),
            ),
            Ty::Stuck(op, args) => {
                Ty::Stuck(op, args.iter().map(|a| self.inst(a, map, gens)).collect())
            }
            t @ (Ty::Var(_) | Ty::Rigid(..) | Ty::Empty | Ty::Sym(_)) => t,
        }
    }

    /// Close a type and its constraints into a self-contained scheme: every
    /// free variable becomes a `Gen` index carrying its flags, so the scheme
    /// no longer refers to this checker's variable arena.
    pub(crate) fn generalize(&self, ty: &Ty, cons: Vec<Cons>) -> Scheme {
        self.generalize_with(ty, cons, &mut HashMap::new())
    }

    fn generalize_with(&self, ty: &Ty, cons: Vec<Cons>, map: &mut HashMap<u32, u32>) -> Scheme {
        let mut gens = Vec::new();
        let ty = self.gen(ty, map, &mut gens);
        let mut out = Vec::new();
        for c in &cons {
            out.push(c.map(&mut |t| self.gen(t, map, &mut gens)));
        }
        Scheme {
            ty,
            cons: out,
            gens,
            stage: None,
            combine: None,
            failed: false,
        }
    }

    /// The stage a definition is, from its body. A `primitive` whose signature
    /// is a query stage owns that stage's row rule.
    pub(crate) fn def_stage(&self, i: usize) -> Option<RowStage> {
        match &self.defs.get(i).body.kind {
            ExprKind::Primitive(name) => {
                crate::primitive::prim_and_tag(name).and_then(|(prim, _)| prim.stage())
            }
            _ => None,
        }
    }

    pub(crate) fn def_combine(&self, i: usize) -> Option<CombineKind> {
        match &self.defs.get(i).body.kind {
            ExprKind::Primitive(name) => {
                let (prim, tag) = crate::primitive::resolve(name).ok()?;
                match prim {
                    crate::primitive::Prim::Join => {
                        let kind = crate::primitive::join_kind(tag?)?;
                        Some(CombineKind::Join(kind))
                    }
                    crate::primitive::Prim::Set => {
                        let kind = crate::primitive::set_kind(tag?)?;
                        Some(CombineKind::Set(kind))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(crate) fn gen(&self, t: &Ty, map: &mut HashMap<u32, u32>, gens: &mut Vec<GenInfo>) -> Ty {
        match self.resolve(t) {
            Ty::Nat(n) => Ty::Nat(n),
            r @ (Ty::Var(_) | Ty::Rigid(..)) => {
                let (v, name) = match r {
                    Ty::Var(v) => (v, None),
                    Ty::Rigid(v, n) => (v, Some(n)),
                    _ => unreachable!(),
                };
                let k = *map.entry(v).or_insert_with(|| {
                    let info = &self.vars[v as usize];
                    gens.push(GenInfo {
                        kind: info.kind,
                        row_or_win: info.row_or_win,
                        nonnull: info.nonnull,
                        name,
                    });
                    gens.len() as u32 - 1
                });
                Ty::Gen(k)
            }
            Ty::KeyAffix(n, s) => Ty::KeyAffix(n, s.clone()),
            Ty::Sym(s) => Ty::Sym(s),
            Ty::Poly(v, n, k) => Ty::Poly(v, n.clone(), k),
            Ty::Con(n, args) => Ty::Con(n, args.iter().map(|a| self.gen(a, map, gens)).collect()),
            Ty::Fun(a, b) => fun(self.gen(&a, map, gens), self.gen(&b, map, gens)),
            Ty::Row(fs, tail) => {
                let fs = fs
                    .iter()
                    .map(|(k, v)| (k.clone(), self.gen(v, map, gens)))
                    .collect();
                row(fs, self.gen(&tail, map, gens))
            }
            // The mapper is generalized too: it may be a variable (a deferred
            // `prefix p`), and quantifying it is what gives each use its own
            // fresh mapper that the affix argument can then bind.
            Ty::MapKey(km, row) => Ty::MapKey(
                Box::new(self.gen(&km, map, gens)),
                Box::new(self.gen(&row, map, gens)),
            ),
            Ty::Stuck(op, args) => {
                Ty::Stuck(op, args.iter().map(|a| self.gen(a, map, gens)).collect())
            }
            t @ (Ty::Gen(_) | Ty::Empty) => t,
        }
    }

    // ── inference ──────────────────────────────────────────────────────────

    pub(crate) fn infer(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        match &e.kind {
            // `(e : ty)`: the expression is checked *against* the type rather
            // than inferred and then unified, which is what makes the ascription
            // an escape hatch — a literal widens, and an open row is closed.
            ExprKind::Ascribe { expr, ty } => {
                let want = self.annotation(ty).map_err(at(e.span))?;
                let inner = self.infer(env, expr)?;
                // An ascription to a bare type **erases** the expression wrapper:
                // that is what makes `(x : int)` usable as a plain value, and it is
                // why the SQL of `(1 : int)` is `1`. The erasure is legitimate only
                // when the expression reads no row — the condition `coerce`'s
                // (Drop) arm applies (`EFFECT-SYSTEM.md` §5.3). Ascribing to
                // `expr ?g ?r t` erases nothing, so `(.a : int)` inside a `select` is
                // unaffected: there the row comes from the stage and the result
                // keeps the `expr` shape.
                //
                // Without the check, `(x : int)` where `x : expr { a = int } int`
                // gave a plain `int` to an expression whose SQL still reads `a`:
                // the type said `v = int` while the value depended on the row.
                if !matches!(self.resolve(&want), Ty::Con("expr", _)) {
                    if let Ty::Con("expr", args) = self.resolve(&inner) {
                        if args.len() == 3 && !self.is_row_free(&args) {
                            return Err(at(e.span)(Fail::from(
                                "an ascription to a bare type erases the expression, and this \
                                 one reads a row — its value depends on which row it is read \
                                 from. Ascribe it to `expr ?g ?r t` to keep that, or write it as \
                                 the field of a `select`",
                            )));
                        }
                    }
                }
                self.pending.push((
                    Cons::Ascribe {
                        inner,
                        want: want.clone(),
                    },
                    e.span,
                ));
                // The ascription node itself is an expression with a type: the
                // type it ascribes. Recording it keeps hover/elaboration from
                // finding the inner literal's type and nothing for the wrapper.
                self.uses.push((e.id, e.span, self.resolve(&want), None));
                Ok(want)
            }
            ExprKind::Name(..) => self.infer_name(env, e),
            ExprKind::Lit(..) => self.infer_lit(env, e),
            ExprKind::Field(..) => self.infer_field(env, e),
            ExprKind::Proj(..) => self.infer_proj(env, e),
            ExprKind::App(..) => self.infer_app(env, e),
            ExprKind::Lambda(..) => self.infer_lambda(env, e),
            ExprKind::Record(..) => self.infer_record(env, e),
            ExprKind::List(..) => self.infer_list(env, e),
            ExprKind::Sql(..) => self.infer_sql(env, e),
            ExprKind::Case(..) => self.infer_case(env, e),
            ExprKind::Primitive(..) => self.infer_primitive(env, e),
            ExprKind::Error => self.infer_error(env, e),
        }
    }

    /// Check `e` **against an expected type**, propagating that expectation
    /// downward instead of recovering it by unification after the fact.
    ///
    /// This is the checking half of bidirectional typing. [`Self::infer`]
    /// synthesizes a type bottom-up and the caller then unifies it with what it
    /// wanted ([`Self::coerce`]); `check` supplies the wanted type top-down, so
    /// a form that cannot be typed without knowing its result — a record
    /// literal whose field types come from an expected row, a lambda whose
    /// parameter type comes from an expected function — is typed directly
    /// rather than left open for the constraint solver to guess at.
    ///
    /// The default is to synthesize and then coerce, which is always sound.
    /// The forms that override it are the ones where the expectation carries
    /// information the expression cannot produce on its own.
    ///
    /// Each subexpression is visited **exactly once** on every path. That is
    /// load-bearing, not stylistic: the type of every expression is recorded
    /// under its `ExprId`, and the typed tree — which elaboration and the
    /// incremental facts both read — is built from those records. Synthesizing
    /// a node and *then* re-visiting its children to check them would record
    /// each child twice.
    pub(crate) fn check(
        &mut self,
        env: &mut Vec<(String, Ty)>,
        e: &ast::Expr,
        expected: &Ty,
    ) -> R<Ty> {
        match &e.kind {
            // `(e : ty)`: `e` is checked against the *ambient* expectation, so
            // its row and phase come from where it was written — a field
            // inferred with no expectation would invent a row of its own — and
            // the annotation is a second, deferred obligation on the value.
            ExprKind::Ascribe { expr, ty } => {
                let want = self.annotation(ty).map_err(at(e.span))?;
                let inner = self.check(env, expr, expected)?;
                self.pending.push((Cons::Ascribe { inner, want }, e.span));
                // The ascription node is checked in one pass over its child;
                // record its own type here, since it never goes through
                // `infer` to have it recorded there.
                self.uses.push((e.id, e.span, self.resolve(expected), None));
                Ok(expected.clone())
            }
            // A `columnLabel ?k ?a` position reads its label from the field
            // reference itself: `requirePresent .email` binds `k` to `"email"`
            // and requires the reference to be `maybe ?a`. The alternative — a
            // separate `symbol ?k` argument — is `omit`'s spelling, and it would
            // let the string and the column the reader can see disagree.
            //
            // The marker deliberately carries no row: the reference has a row of
            // its own (the column it reads, with an open tail), and unifying it
            // with the query's row would leave that row open for the next stage.
            ExprKind::Field(Side::Single, name)
                if matches!(
                    self.resolve(expected),
                    Ty::Con("columnLabel", ref a) if a.len() == 2
                ) =>
            {
                let Ty::Con(_, label) = self.resolve(expected) else {
                    unreachable!("matched a columnLabel expectation")
                };
                self.unify(&label[0], &Ty::Sym(name.clone()))
                    .map_err(at(e.span))?;
                let actual = self.infer(env, e)?;
                // Only the reference's *value* is constrained. Its row is the
                // column it reads plus an open tail — a singleton, not the query
                // row — so unifying the whole expression with an `expr col ?r _`
                // would bind the query's row to that singleton and leave it open.
                // That `?r` is a column of the row being refined is what
                // `Cons::Present` states, by reducing `present ?k ?r` over the
                // stage's actual input.
                let Ty::Con("expr", actual_args) = self.resolve(&actual) else {
                    return Err(at(e.span)("`requirePresent` needs a column reference"));
                };
                self.unify(&actual_args[2], &label[1]).map_err(at(e.span))?;
                Ok(actual)
            }
            // The same position given something that is not one column: the
            // label has no source, so the stage's own error is the honest one.
            _ if matches!(
                self.resolve(expected),
                Ty::Con("columnLabel", ref a) if a.len() == 2
            ) =>
            {
                Err(at(e.span)(
                    "`requirePresent` needs a direct nullable column, such as \
                     `requirePresent .email`",
                ))
            }
            ExprKind::Record(..) => self.check_record(env, e, expected),
            // A lambda's parameter type comes from the expected function type
            // when it has one.
            ExprKind::Lambda(..) => self.check_lambda(env, e, expected),
            // A list literal's element type comes from the expected `list t`.
            ExprKind::List(..) => self.check_list(env, e, expected),
            // A string literal checked against a `symbol ?k` label parameter
            // binds `k` to the literal's `Sym`. Only a `keyLabel` expectation
            // takes this path; every other string keeps its `string` type.
            ExprKind::Lit(ast::Lit::Str(s))
                if matches!(
                    self.resolve(expected),
                    Ty::Con("keyLabel", ref a) if a.len() == 1
                ) =>
            {
                let Ty::Con(_, inner) = self.resolve(expected) else {
                    unreachable!("matched a label expectation")
                };
                self.unify(&inner[0], &Ty::Sym(s.clone()))
                    .map_err(at(e.span))?;
                // A string in symbol position has the symbol type, not the
                // default string type an ordinary literal would record. Keep a
                // record for this node so the symbol is reachable by its span.
                self.uses
                    .push((e.id, e.span, Ty::Sym(s.clone()), Some("string")));
                Ok(Ty::Sym(s.clone()))
            }
            _ => {
                let actual = self.infer(env, e)?;
                self.coerce(&actual, expected).map_err(at(e.span))?;
                // A literal is **polymorphic**, closer to `fromInteger` and
                // `fromString` than to `int` and `string`: it takes whatever
                // numeric or string-like type its context demands, so `1` in a
                // float position *is* a float. `infer_lit` can only record the
                // literal's default kind, so a literal checked against a known
                // type has to be re-recorded at the type it was lifted to.
                //
                // Without this, `1` reads back as `int` in a `case` typed
                // `float`, and the `case` claims a type one of its own forks does
                // not have. Measured: the `1` fork recorded `Int` while the case
                // recorded `float`. The application path re-records a literal
                // argument for the same reason; this generalises it to every
                // checked position, which is where a `case` arm is.
                if let ExprKind::Lit(l) = &e.kind {
                    let lifted = match self.resolve(expected) {
                        Ty::Con("expr", a) if a.len() == 3 => a[2].clone(),
                        other => other,
                    };
                    self.uses.push((e.id, e.span, lifted, lit_name(l)));
                }
                Ok(self.resolve(expected))
            }
        }
    }

    /// Check `e` against `expected`, discarding the resulting type.
    ///
    /// The common case: a caller that knows what it wants and only needs to
    /// know whether it got it.
    pub(crate) fn expect(
        &mut self,
        env: &mut Vec<(String, Ty)>,
        e: &ast::Expr,
        expected: &Ty,
    ) -> R<()> {
        self.check(env, e, expected).map(|_| ())
    }

    /// A record literal checked against an expected row.
    ///
    /// Each field is checked against the type the expected row gives it. A
    /// field the expectation does not mention is checked against a fresh
    /// variable, so an over-long record is still reported by the constraint
    /// that compares the two rows rather than here.
    fn check_record(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr, expected: &Ty) -> R<Ty> {
        let ExprKind::Record(fields) = &e.kind else {
            unreachable!("dispatched on ExprKind::Record")
        };
        let want = self.resolve(expected);
        // Only the fields the expectation already names can type anything. An
        // open row may still grow, so it supplies nothing here; the remaining
        // fields fall back to fresh variables and the row comparison settles
        // them.
        let expected_fields = match &want {
            Ty::Con("row", slots) if expr_row_parts(&want).is_none() => self.flatten(&slots[0]).0,
            _ => vec![],
        };
        let mut typed: Vec<(String, Ty)> = Vec::new();
        for (name, value) in fields {
            // The duplicate-field rule is `infer_record`'s. This path visits
            // the fields itself, so it must apply the same rule: reporting it
            // in only one direction would make the diagnostic depend on which
            // way the type flowed.
            if typed.iter().any(|(n, _)| n == name) {
                return Err(TyErr {
                    nested_phase: None,
                    suggestions: Vec::new(),
                    span: e.span,
                    kind: crate::workspace::DiagKind::Other,
                    msg: format!("field `{name}` appears twice"),
                });
            }
            // The field's expectation comes from the expected row when it has
            // one. For an expression map the named types are results, not
            // expectations for the raw expressions. ExprRow infers those below.
            let field_ty = expected_fields
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, t)| t.clone())
                .unwrap_or_else(|| self.fresh());
            let outer = self.field_label.replace(name.clone());
            let checked = self.check(env, value, &field_ty);
            self.field_label = outer;
            checked?;
            typed.push((name.clone(), field_ty));
        }
        // Each field was visited exactly once, above. The record's own type is
        // assembled from those results rather than re-inferred, because
        // inferring the whole record would walk every field a second time.
        let actual = record(row_or_tail(typed, Ty::Empty));
        if expr_row_parts(&want).is_some() {
            self.field_spans.insert(
                (e.span.start, e.span.end),
                fields.iter().map(|(n, e)| (n.clone(), e.span)).collect(),
            );
        }
        self.span = e.span;
        self.coerce(&actual, expected).map_err(at(e.span))?;
        Ok(self.resolve(expected))
    }

    /// A lambda checked against an expected function type.
    ///
    /// The parameter type comes from the expectation instead of a fresh
    /// variable, so the body is inferred in an environment that already knows
    /// it. That direction is the point: `infer_lambda` binds each parameter to
    /// a fresh variable and lets the body's unifications decide, which is sound
    /// but loses the expectation — and is why annotating a helper's signature
    /// used to be the workaround for a deferred row.
    ///
    /// An annotation on the parameter (`(x : string) => ...`) wins over the
    /// expectation and is compared with it, because the reader wrote it to pin
    /// the type down: agreeing silently would let `(x : int) => x` pass where a
    /// `string -> string` is wanted, and would report the mismatch at the
    /// argument instead of at the annotation that caused it.
    ///
    /// The body is inferred exactly once and its type *is* the result type of
    /// the function type returned; inferring the whole lambda as well would
    /// visit every subexpression twice.
    fn check_lambda(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr, expected: &Ty) -> R<Ty> {
        let ExprKind::Lambda(param, body) = &e.kind else {
            unreachable!("dispatched on ExprKind::Lambda")
        };
        let annotated = self.param_ty(param).map_err(at(param.span))?;
        let want = self.resolve(expected);
        // Peel one arrow when the expectation has one. When it is not a
        // function there is nothing to draw the parameter type from, so
        // synthesis is the only option — or the annotation, when there is one.
        let from_expected = match &want {
            Ty::Fun(p, _) => Some((**p).clone()),
            _ => None,
        };
        let param_ty = match (annotated, from_expected) {
            (Some(ann), Some(expect)) => {
                self.coerce(&ann, &expect).map_err(at(param.span))?;
                ann
            }
            (Some(ann), None) => ann,
            (None, Some(expect)) => expect,
            (None, None) => {
                let actual = self.infer(env, e)?;
                self.coerce(&actual, expected).map_err(at(e.span))?;
                return Ok(self.resolve(expected));
            }
        };
        env.push((param.name.clone(), param_ty.clone()));
        let body_ty = match &want {
            Ty::Fun(_, result) => self.check(env, body, result),
            _ => self.infer(env, body),
        };
        env.pop();
        let actual = fun(param_ty, body_ty?);
        self.coerce(&actual, expected).map_err(at(e.span))?;
        Ok(self.resolve(expected))
    }

    /// A list literal checked against an expected `list t`.
    ///
    /// Each item is visited once, against the expected element type; the list's
    /// own type is assembled from that rather than re-inferred.
    fn check_list(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr, expected: &Ty) -> R<Ty> {
        let ExprKind::List(items) = &e.kind else {
            unreachable!("dispatched on ExprKind::List")
        };
        let want = self.resolve(expected);
        let element = match &want {
            Ty::Con(name, args) if *name == "list" && args.len() == 1 => Some(args[0].clone()),
            _ => None,
        };
        let Some(element) = element else {
            let actual = self.infer(env, e)?;
            self.coerce(&actual, expected).map_err(at(e.span))?;
            return Ok(self.resolve(expected));
        };
        for item in items {
            self.check(env, item, &element)?;
        }
        let actual = Ty::Con("list", vec![element]);
        self.coerce(&actual, expected).map_err(at(e.span))?;
        Ok(self.resolve(expected))
    }

    fn infer_name(&mut self, env: &mut [(String, Ty)], e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Name(n) = &e.kind else {
            unreachable!("dispatched on ExprKind::Name")
        };
        let t = match env.iter().rev().find(|(k, _)| k == n) {
            // A parameter annotated `??r` is polymorphic *locally*: each mention
            // gets its own row, which is the whole point of the marker.
            Some((_, t)) => self.freshen_poly(t),
            None => self.lookup(n, e.id, sp).map_err(at(sp))?,
        };
        self.uses.push((e.id, sp, t.clone(), None));
        Ok(t)
    }

    fn infer_lit(&mut self, _env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Lit(l) = &e.kind else {
            unreachable!("dispatched on ExprKind::Lit")
        };
        // `nothing` is the one literal whose type is not a scalar name: it is
        // the bottom of `maybe`, so its type is `maybe ?a` for a fresh `a`.
        // Every other literal starts as its plain value type and is lifted into
        // an expression at the position that wants one.
        let t = match lit_name(l) {
            Some(name) => con(name),
            // `nothing` is already an expression, unlike the other literals:
            // its value type is `maybe ?a`, and the phase and row are variables
            // because NULL reads no row and belongs to every phase. That is the
            // scheme the prelude used to declare for it.
            None => {
                let phase = Ty::Var(self.fresh_with(false, false, Kind::Phase));
                expr(phase, self.fresh_row(), maybe(self.fresh()))
            }
        };
        self.uses.push((e.id, sp, t.clone(), lit_name(l)));
        Ok(t)
    }

    fn infer_field(&mut self, _env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Field(side, n) = &e.kind else {
            unreachable!("dispatched on ExprKind::Field")
        };
        let phase = self.fresh_col_phase();
        let (row, a) = (self.fresh_row(), self.fresh());
        let r = if n == PROBE_FIELD {
            // Completion probe: adds no column, remembers the row and
            // which definition asked, so a later definition's empty
            // probe cannot overwrite this one.
            let owner = self.active.last().map(|(_, d)| *d).unwrap_or(usize::MAX);
            self.probe = Some((owner, row.clone()));
            row
        } else {
            // A column read is a **requirement** on the row, not an equation
            // that describes it. Building `{ n = a | tail }` here fixed the
            // column's position before the stage's subject was checked, which
            // is why `where (.age > 1)` printed `age` first. The closed row the
            // subject supplies decides the order; this constraint only asks
            // that `age` be in it.
            self.pending.push((
                Cons::Field {
                    label: n.clone(),
                    value: a.clone(),
                    row: row.clone(),
                    owner: self.field_label.clone(),
                },
                sp,
            ));
            row
        };
        // A field's value and its type in the row are one variable; record the
        // pair so `coerce` can tell whether a binding would redeclare the column.
        if n != PROBE_FIELD {
            self.field_values.push((a.clone(), r.clone()));
        }
        let input = match side {
            Side::Single => r,
            Side::Left => join(r, self.fresh_row()),
            Side::Right => join(self.fresh_row(), r),
        };
        // Hover shows the column's value type, not the whole row.
        self.uses.push((e.id, sp, a.clone(), None));
        if n != PROBE_FIELD {
            self.field_uses.push((n.clone(), sp));
        }
        Ok(expr(phase, input, a))
    }

    fn infer_proj(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Proj(base, f) = &e.kind else {
            unreachable!("dispatched on ExprKind::Proj")
        };
        if let ExprKind::Name(n) = &base.kind {
            let scope = self.env.scope;
            if !env.iter().any(|(k, _)| k == n) {
                if let Some(Binding::Module(t)) = scope.get(n) {
                    let binding = self.env.owns[t].get(f).cloned();
                    // Record **what this projection resolved to**, exactly as
                    // `lookup` does for a bare name. A module-scope name becomes
                    // a binding in two places, and leaving this one unrecorded
                    // is what made `lib.shout .name` a construct with no term
                    // rule: the fact the bridge reads was never written for a
                    // qualified name. One place records, so the two cannot
                    // disagree.
                    if let Some(resolved) = binding.as_ref().and_then(Resolved::of_binding) {
                        self.resolutions.insert((self.module, e.id), resolved);
                    }
                    let t = match binding {
                        Some(Binding::Def(dm, i)) => {
                            self.def_type(dm, i, e.id, sp).map_err(at(sp))?
                        }
                        Some(Binding::Overloads(om, is)) => {
                            self.overload_type(f, om, &is, e.id, sp)
                        }
                        _ => {
                            return Err(TyErr {
                                nested_phase: None,
                                span: sp,
                                kind: crate::workspace::DiagKind::Other,
                                msg: format!("module `{n}` has no definition `{f}`"),
                                suggestions: Vec::new(),
                            })
                        }
                    };
                    self.uses.push((e.id, sp, t.clone(), None));
                    return Ok(t);
                }
            }
        }
        let bt = self.infer(env, base)?;
        let (a, tail) = (self.fresh(), self.fresh());
        let want = record(row(vec![(f.clone(), a.clone())], tail));
        self.unify(&bt, &want)
            .map_err(|msg| format!("cannot take `.{f}`: {msg}"))
            .map_err(at(sp))?;
        Ok(a)
    }

    /// `toDecimal 10 2 x` — the two numbers are the parameters of the result
    /// type, so the checker reads them where they are written.
    ///
    /// This is not a coercion: the parameters of a `decimal` are part of its
    /// type, and they are literals because the SQL cast needs the width in the
    /// statement's syntax. A non-literal is refused by the backend (which needs
    /// `Expr::Number`), and here it simply leaves the parameters open, which the
    /// next use reports.
    /// The value of an integer literal argument, looking through a definition
    /// that is one.
    ///
    /// `toDecimal 10 2 x` is the usual spelling; `p = 10` followed by
    /// `toDecimal p 2 x` is the same program, and the normalizer inlines the
    /// constant for the SQL, so the type has to see it too rather than leaving
    /// the parameters open.
    fn int_literal(&mut self, e: &ast::Expr) -> Option<u32> {
        match &e.kind {
            ExprKind::Lit(ast::Lit::Int(n)) if *n >= 0 => Some(*n as u32),
            ExprKind::Name(_) => {
                let resolved = self.resolutions.get(&(self.module, e.id))?.clone();
                let Resolved::Def((m, i)) = resolved else {
                    return None;
                };
                if m != self.module {
                    return None;
                }
                let body = &self.defs.get(i).body;
                match &body.kind {
                    ExprKind::Lit(ast::Lit::Int(n)) if *n >= 0 => Some(*n as u32),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn decimal_params(&mut self, f: &ast::Expr, args: &[ast::Expr], result: &Ty) {
        let ExprKind::Name(name) = &f.kind else {
            return;
        };
        let expect = match name.as_str() {
            "toDecimal" | "tryDecimal" => 2,
            _ => return,
        };
        if args.len() < expect {
            return;
        }
        let mut nums = Vec::new();
        for arg in &args[..expect] {
            match self.int_literal(arg) {
                Some(n) => nums.push(n),
                None => return,
            }
        }
        // The result is `expr ?g ?r (decimal p s)` — or `expr ?g ?r (maybe (decimal p s))`
        // for `tryDecimal`, and a *function* when the cast is partially applied
        // (`lift (toDecimal 10 2) .d`): the parameters are inside the wrappers,
        // and behind however many arrows one argument left.
        let mut t = self.resolve(result);
        loop {
            t = self.resolve(&t);
            match &t {
                Ty::Con("expr", a) if a.len() == 3 => t = a[2].clone(),
                Ty::Con("maybe", a) if a.len() == 1 => t = a[0].clone(),
                Ty::Fun(_, r) => t = (**r).clone(),
                _ => break,
            }
        }
        if let Ty::Con("decimal", slots) = &t {
            for (slot, n) in slots.iter().zip(nums) {
                let _ = self.unify(slot, &Ty::Nat(n));
            }
        }
    }

    fn infer_app(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let ExprKind::App(f, args) = &e.kind else {
            unreachable!("dispatched on ExprKind::App")
        };
        let mut ft = self.infer(env, f)?;
        // `sum -1` inside a field: `-` applied to a *function*, which is the same slip
        // `& limit -1` is one level up. Checked here because at this point the callee is
        // still known to be `-`/`+` and its first argument is the reader's node — inside
        // the loop the failure has already been raised against a parameter type.
        if let Some(msg) = self.negative_operand(f, args) {
            return Err(at(e.span)(msg));
        }
        // `over spec (rowNumber)`: a window function wrapped in `over`, which wants an
        // aggregate. Reported here because the argument's own type is still available;
        // by the time the application's unification fails, the two `over` overloads have
        // been tried and the message only says `expected agg (…), found winspec ?a ->
        // win (…)` — true, but silent about the function never needing `over`.
        if let Some(msg) = self.over_applied_to_a_window(f, args) {
            return Err(at(e.span)(msg));
        }
        let combine_kind = self.callee_combine_kind(f);
        let mut combine_inputs = Vec::new();
        // `unnest .x` is recorded before the parameter type is pushed down: the
        // failure that needs the name is the one where the value slot is bound
        // too early, and that can happen before this block decides it is a
        // stage application.
        let callee_stage = self.callee_row_stage(f);
        for (index, arg) in args.iter().enumerate() {
            if callee_stage == Some(RowStage::Unnest) {
                self.unnest_args.push(arg.span);
            }
            // Where a join's parts are written, for the warning that offers a
            // rename. The signature's order is `query right -> pred -> query
            // left`, so the index names the part.
            if matches!(combine_kind, Some(CombineKind::Join(_))) {
                let slot = self
                    .join_args
                    .entry((f.span.start, f.span.end))
                    .or_default();
                match index {
                    0 => slot.right = Some(arg.span),
                    1 => slot.pred = Some(arg.span),
                    2 => slot.left = Some(arg.span),
                    _ => {}
                }
            }
            if let Ty::Fun(p, r) = self.resolve(&ft) {
                // A key argument (`omit "k"`, `prefix "p"`, `suffix "s"`) names
                // a column or supplies a label fragment, so its value has to be
                // known when the query is checked. The argument itself is
                // checked like any other one — a literal binds the signature's
                // label variable, and a helper's own parameter is a name — but a
                // *computed* key cannot name a column, so it is refused here,
                // where the syntax still is, rather than deferred.
                //
                // Nothing about the stage is recorded here. Its row rule
                // belongs to the stage's own definition (`prim_type`), and every
                // use instantiates that rule with fresh variables; rebuilding
                // the rule here, out of the callee's *result* type, is what made
                // a body with two key stages read the second stage's input as
                // the composed row. See docs/CORE.md.
                // The stage this callee *is*, when its definition owns a row
                // rule. A helper's scheme says nothing, so its use is not a
                // stage application: the stages it applies were recorded in its
                // own body, against its own parameter rows.
                let stage = self.callee_row_stage(f);
                if stage == Some(RowStage::Where) && index == 0 {
                    self.filter_args.push(arg.span);
                }
                if let Some(form) = label_form(&p) {
                    let ok = match form {
                        LabelForm::Literal => is_key_argument(arg),
                        LabelForm::Column => is_column_argument(arg),
                    };
                    if !ok {
                        return Err(TyErr {
                            nested_phase: None,
                            suggestions: Vec::new(),
                            span: arg.span,
                            kind: crate::workspace::DiagKind::Other,
                            msg: key_argument_message(f),
                        });
                    }
                }
                if let Some(kind) = stage {
                    // Row stages with a key parameter are recorded at that
                    // witness argument. Expression-bearing stages have no
                    // witness; their first argument leaves the stage with
                    // exactly `query input -> query output`, which is the
                    // same point at which its own row boundary is available.
                    let records_here = if is_key_parameter(&p) {
                        true
                    } else {
                        !matches!(kind, RowStage::Prefix | RowStage::Suffix | RowStage::Omit)
                            && matches!(
                                self.resolve(&r),
                                Ty::Fun(ref next, ref result)
                                    if matches!(self.resolve(next), Ty::Con("query", _))
                                        && matches!(self.resolve(result), Ty::Con("query", _))
                            )
                    };
                    if records_here {
                        let label = if is_key_parameter(&p) {
                            // The label the signature declared is the one this
                            // argument binds, so the stage's witness is the
                            // same variable its row term mentions.
                            key_label(&p)
                        } else {
                            // Expression stages have no label. The checked
                            // view intentionally turns this non-symbol into
                            // `None`; the value only supplies the stage's
                            // application boundary here.
                            (*p).clone()
                        };
                        self.record_row_stage(kind, e.id, f.span, label, &r);
                    }
                }
            }

            self.span = arg.span;
            // Resolve the callee's type *before* typing the argument, so a
            // known parameter type can be pushed down into the argument instead
            // of being recovered by unifying after the fact.
            //
            // This is the direction that matters most: an application is where
            // a lambda, a record literal, or a list is most often written, and
            // those are exactly the forms that cannot be synthesized without
            // knowing what they are being checked against. Typing the argument
            // first and coercing afterwards still works when the argument is
            // self-describing (`.age`, `1`, `upper`) — which is why this went
            // unnoticed — but leaves the expectation to unification when it is
            // not.
            let combine_param;
            ft = match self.resolve(&ft) {
                Ty::Fun(p, r) => {
                    let p = *p;
                    combine_param = Some(p.clone());
                    // `check` re-records a literal argument at the type it was
                    // lifted to (`18` in `.age >= 18` has the value type it was
                    // lifted to), so no special case is needed here.
                    // `& limit -1` reads as `& (limit - 1)`: `-` binds tighter than
                    // `&`, so the reader wrote a subtraction from a *function*.
                    //
                    // Reported **before** the argument is checked, not after.
                    // Checking it raises `expected expr ?a b, found expr ?a int ->
                    // query ?a -> query ?a` from a queued constraint inside `solve` — a
                    // failure one level below the `&` whose parameter is what the
                    // reader actually wrote — so rewriting that error here never sees
                    // it.
                    if let Some(msg) = self.negative_argument(arg) {
                        return Err(at(arg.span)(msg));
                    }
                    // `just` lifts a *present* value, so its argument is the
                    // value being made nullable — not an already-nullable one.
                    // The generic non-null message suggests `x ?? default`, which
                    // is the opposite direction (it removes nullability), so this
                    // one is named where the callee and the argument are both
                    // still in hand.
                    let checked = self.check(env, arg, &p)?;
                    // A `sortkey` result is what says this argument is a *key*:
                    // `asc` and `desc` are the only producers, and they take an
                    // `expr`, which an aggregate and a window also are. Their
                    // phase is the thing that disqualifies them, so it is
                    // checked here, where the result type still describes the
                    // position — the alternative, checking in `coerce`, cannot
                    // tell a key from any other `expr` expectation.
                    if matches!(self.resolve(&r), Ty::Con("sortkey", _)) {
                        let phase = self.value_phase(&checked);
                        self.key_phase(&phase).map_err(at(arg.span))?;
                    }
                    *r
                }
                Ty::Var(_) => {
                    let at_ = self.infer(env, arg)?;
                    combine_param = Some(at_.clone());
                    let r = self.fresh();
                    self.unify(&ft, &fun(at_, r.clone()))
                        .map_err(at(arg.span))?;
                    r
                }
                o => {
                    // The callee is neither a function nor a variable. Report
                    // that before typing the argument: the argument cannot
                    // change the verdict, and typing it first would add
                    // unrelated diagnostics for a call that was never
                    // well-formed.
                    //
                    // Unless the argument is the mistake. `true and false` is a
                    // reader writing the word for `&&`, and "cannot apply a value
                    // of type bool" is about the `true` they got right — it never
                    // mentions the name that is not a name. When the argument is a
                    // bare identifier this language does not have, that is the
                    // message.
                    if let ast::ExprKind::Name(unknown) = &arg.kind {
                        let known = self.env.scope.contains_key(unknown);
                        if !known {
                            if let Some(what) = crate::suggest::from_another_language(unknown) {
                                return Err(TyErr {
                                    nested_phase: None,
                                    suggestions: Vec::new(),
                                    span: arg.span,
                                    kind: crate::workspace::DiagKind::Other,
                                    msg: format!("`{unknown}` is not this language's name: {what}"),
                                });
                            }
                        }
                    }
                    let msg = format!(
                        "cannot apply a value of type {} to an argument",
                        self.show(&o)
                    );
                    return Err(TyErr {
                        nested_phase: None,
                        suggestions: Vec::new(),
                        span: arg.span,
                        kind: crate::workspace::DiagKind::Other,
                        msg,
                    });
                }
            };
            if (combine_kind.is_some() || !self.combine_partials.is_empty())
                && combine_param
                    .as_ref()
                    .is_some_and(|p| matches!(self.resolve(p), Ty::Con("query", _)))
            {
                combine_inputs.push(self.zonk(combine_param.as_ref().expect("checked above")));
            }
            self.solve()?;
        }
        // Record the **application's own** type after solving, not before.
        //
        // `ft` is only partly determined mid-loop: for `.age + 1` the type is
        // `expr ?g ?r a` with `a` still an unsolved variable, and it becomes `int`
        // only once `solve` has run the constraints the earlier arguments
        // queued. Recording the pre-solve form put a variable in the map, which
        // a reader sees as `Unknown` — a type that looks recorded and is not
        // usable, which is worse than recording nothing.
        self.solve()?;
        let actual_query_inputs: Vec<Ty> = args
            .iter()
            .filter_map(|arg| self.uses.iter().rev().find(|(id, _, _, _)| *id == arg.id))
            .map(|(_, _, ty, _)| self.zonk(ty))
            .filter(|ty| matches!(self.resolve(ty), Ty::Con("query", _)))
            .collect();
        if let Some(kind) = combine_kind {
            let expected = match kind {
                CombineKind::Join(_) => 3,

                CombineKind::Set(_) => 2,
            };
            if args.len() == expected && combine_inputs.len() == 2 {
                let mut combine_inputs = if actual_query_inputs.len() == 2 {
                    actual_query_inputs
                } else {
                    combine_inputs
                };
                if let Ty::Con("query", _) = self.resolve(&ft) {
                    if matches!(kind, CombineKind::Join(_)) {
                        combine_inputs.reverse();
                    }
                    self.record_combine(kind, e.id, f.span, combine_inputs, self.zonk(&ft));
                }
            } else if args.len() == expected - 1
                && combine_inputs.len() == 1
                && !matches!(f.kind, ast::ExprKind::App(..))
            {
                // The pipe operator applies the final query argument in a
                // separate application. Keep the first query boundary on the
                // partially applied primitive until that outer application is
                // checked.
                let first = actual_query_inputs
                    .into_iter()
                    .next()
                    .or_else(|| combine_inputs.pop())
                    .expect("combine query argument");
                self.combine_partials.insert(e.id, (kind, first));
            } else if args.len() == 1 {
                // A piped application whose callee is the partially applied
                // primitive completes the operation.
                if let ast::ExprKind::App(partial, _) = &f.kind {
                    if let Some((partial_kind, first)) = self.combine_partials.remove(&partial.id) {
                        if partial_kind == kind && combine_inputs.len() == 1 {
                            let mut inputs = vec![combine_inputs.remove(0), first];
                            if matches!(kind, CombineKind::Set(_)) {
                                inputs.swap(0, 1);
                            }
                            if let Ty::Con("query", _) = self.resolve(&ft) {
                                self.record_combine(kind, e.id, f.span, inputs, self.zonk(&ft));
                            }
                        }
                    }
                }
            }
        } else {
            // The pipeline combinator applies a partially applied join or set
            // primitive as its second argument. The primitive itself is not
            // the callee of this application, so recover its recorded first
            // boundary from that argument's identity.
            for arg in args {
                if let Some((kind, first)) = self.combine_partials.remove(&arg.id) {
                    let left = actual_query_inputs
                        .first()
                        .cloned()
                        .or_else(|| combine_inputs.first().cloned())
                        .or_else(|| {
                            self.uses.iter().rev().find_map(|(id, _, ty, _)| {
                                args.iter().any(|a| a.id == *id).then(|| self.zonk(ty))
                            })
                        });
                    if let Some(left) = left {
                        let inputs = vec![left, first];
                        if let Ty::Con("query", _) = self.resolve(&ft) {
                            self.record_combine(kind, arg.id, arg.span, inputs, self.zonk(&ft));
                        }
                    }
                    break;
                }
            }
        }
        self.decimal_params(f, args, &ft);
        self.uses.push((e.id, e.span, self.resolve(&ft), None));
        Ok(ft)
    }

    fn infer_lambda(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let ExprKind::Lambda(p, body) = &e.kind else {
            unreachable!("dispatched on ExprKind::Lambda")
        };
        // Nothing constrains a bare parameter, so it starts as a variable the
        // body settles. An annotated one is already fixed, which is the whole
        // point of writing it: the body is checked against the type the reader
        // meant, not against whatever its first use happens to imply.
        let pt = match self.param_ty(p).map_err(at(p.span))? {
            Some(t) => t,
            None => self.fresh(),
        };
        // Remember the parameter's variable under the name the reader wrote.
        // This changes no inference — a bare parameter is still one variable
        // that its first use settles — it is only what lets a later diagnostic
        // say which parameter a projection's "no column" is really about.
        let tracked = match &pt {
            Ty::Var(id) => {
                self.lambda_params.push((*id, p.name.clone()));
                true
            }
            _ => false,
        };
        env.push((p.name.clone(), pt.clone()));
        let bt = self.infer(env, body);
        env.pop();
        if tracked {
            self.lambda_params.pop();
        }
        Ok(fun(pt, bt?))
    }

    /// The type a lambda's parameter is annotated with, if it has one.
    ///
    /// The conversion is a signature's, so `(q : query { id = int }) => ...`
    /// means here exactly what the same text means after a definition's `:`.
    /// Its type variables differ: they are unknowns the argument settles rather
    /// than universals the lambda must work for (see `Checker::par_ann`), since
    /// a parameter is monomorphic and its annotation describes the one argument
    /// it received.
    fn param_ty(&mut self, p: &ast::LambdaParam) -> Result<Option<Ty>, Fail> {
        let Some(t) = p.ty.as_deref() else {
            return Ok(None);
        };
        let outer = std::mem::replace(&mut self.par_ann, true);
        let ty = self.annotation(t);
        self.par_ann = outer;
        ty.map(Some)
    }

    fn infer_record(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Record(fs) = &e.kind else {
            unreachable!("dispatched on ExprKind::Record")
        };
        let mut out: Vec<(String, Ty)> = Vec::new();
        for (k, v) in fs {
            if out.iter().any(|(o, _)| o == k) {
                return Err(TyErr {
                    nested_phase: None,
                    suggestions: Vec::new(),
                    span: sp,
                    kind: crate::workspace::DiagKind::Other,
                    msg: format!("field `{k}` appears twice"),
                });
            }
            let outer = self.field_label.replace(k.clone());
            let t = self.infer(env, v);
            self.field_label = outer;
            out.push((k.clone(), t?));
        }
        Ok(record(row_or_tail(out, Ty::Empty)))
    }

    fn infer_list(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let ExprKind::List(xs) = &e.kind else {
            unreachable!("dispatched on ExprKind::List")
        };
        let mut ts = Vec::new();
        for x in xs {
            ts.push((self.infer(env, x)?, x.span));
        }
        let Some((first, _)) = ts.first() else {
            // An empty list has no element to go on; it fits any.
            return Ok(list(self.fresh()));
        };
        // A list of column expressions keeps the form its first element has:
        // `[.a]` is a list of expressions and `[asc .a]` is a list of sort
        // keys. It used to be "a list of keys" whenever the elements were
        // column expressions, which is what made a bare key mean ascending —
        // in *every* position, including a partition, where direction is not a
        // thing. Now the position decides: `order` wants keys and reports a
        // missing `asc`, `partition` wants expressions and takes either.
        let elem = match self.resolve(first) {
            Ty::Con("expr" | "sortkey", _) => self.resolve(first),
            _ => first.clone(),
        };
        for (t, s) in &ts {
            // A direction marker inside a list whose first element was bare is
            // ignored: `partition = [.a, desc .b]` is a partition either way,
            // because a partition has no direction. Only a list *position*
            // does this — `asc (desc .x)` stays an error, which is why the rule
            // is here and not in `coerce`.
            if let (Ty::Con("expr", none), Ty::Con("sortkey", ka)) =
                (self.resolve(&elem), self.resolve(t))
            {
                self.unify(&ka[0], &none[1]).map_err(at(*s))?;
                self.key_phase(&none[0]).map_err(at(*s))?;
                continue;
            }
            self.coerce(t, &elem).map_err(at(*s))?;
        }
        Ok(list(elem))
    }

    fn infer_sql(&mut self, _env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Sql(_) = &e.kind else {
            unreachable!("dispatched on ExprKind::Sql")
        };
        Err(TyErr {
            nested_phase: None,
            span: sp,
            kind: crate::workspace::DiagKind::Other,
            msg: "`sql \"...\"` must be the whole body of a definition with a type signature"
                .into(),
            suggestions: Vec::new(),
        })
    }

    /// `case { cond -> value; ... }`.
    ///
    /// One shared result type and one row, exactly like `ifThenElse`, whose
    /// type is `expr ?g ?r bool -> expr ?g ?r a -> expr ?g ?r a -> expr ?g ?r a`: every
    /// condition is a boolean expression over the same row, every value is an
    /// expression over that row, and all the values have one type. The phase
    /// is left free, because an expression type carries its own phase — a case
    /// whose arms are aggregates is an aggregate, the same way
    /// `ifThenElse c (sum .x) 0` is.
    fn infer_case(&mut self, env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Case(arms) = &e.kind else {
            unreachable!("dispatched on ExprKind::Case")
        };
        // An armless `case` has no value to take a type from, so it is refused
        // rather than given a made-up one. Reported here instead of in the
        // parser because `case { }` is well-formed syntax whose problem is
        // that it cannot be typed.
        if arms.is_empty() {
            return Err(TyErr {
                nested_phase: None,
                span: sp,
                kind: crate::workspace::DiagKind::Other,
                msg: "`case` needs at least one arm: write `cond -> value`, and end with \
                      `true -> ...` for a default"
                    .into(),
                suggestions: Vec::new(),
            });
        }
        // The last arm must be unconditional, so the `case` always produces a
        // value. Without it SQL's `CASE` yields NULL for an unmatched row while
        // the arms present would type the result as non-null — the expression
        // would claim a value it can fail to produce. `ifThenElse` has no such
        // hole because its else is a required argument, and `true -> ...` is
        // how the n-ary form writes the same thing.
        match arms.last() {
            Some((cond, _)) if matches!(cond.kind, ExprKind::Lit(ast::Lit::Bool(true))) => {}
            _ => {
                return Err(TyErr {
                    nested_phase: None,
                    span: sp,
                    kind: crate::workspace::DiagKind::Other,
                    msg: "a `case` must end with a default arm, written `true -> value`, so \
                          that it always produces a value"
                        .into(),
                    suggestions: Vec::new(),
                })
            }
        }
        // The phase is a plain unconstrained variable, *not*
        // `fresh_col_phase()`: a `case` is phase-polymorphic like
        // `ifThenElse`, whose signature declares `expr ?g ?r a -> expr ?g ?r a` with
        // `r` free. `fresh_col_phase` marks the variable row-or-win, and `bind`
        // refuses to let such a variable become `agg` — which is the rule that
        // keeps a bare column out of an aggregate. Using it here made every
        // aggregate arm fail with "aggregates cannot mix with ungrouped
        // columns", even though `ifThenElse (…) (sum .amount) 0.0` is legal.
        let (phase, row) = (self.fresh(), self.fresh_row());
        let result = self.fresh();
        for (cond, value) in arms {
            // Both positions have a type the language fixes in advance — the
            // condition is a boolean expression, the value an expression of the
            // `case`'s own result type — so both are *checked* against it
            // rather than synthesized and unified afterwards.
            self.span = cond.span;
            self.expect(env, cond, &expr(phase.clone(), row.clone(), con("bool")))?;
            self.span = value.span;
            self.expect(
                env,
                value,
                &expr(phase.clone(), row.clone(), result.clone()),
            )?;
        }
        self.uses.push((e.id, sp, result.clone(), None));
        Ok(expr(phase, row, result))
    }

    fn infer_primitive(&mut self, _env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let sp = e.span;
        let ExprKind::Primitive(_) = &e.kind else {
            unreachable!("dispatched on ExprKind::Primitive")
        };
        Err(TyErr {
            nested_phase: None,
            span: sp,
            kind: crate::workspace::DiagKind::Other,
            msg: "`primitive \"...\"` must be the whole body of a definition with a type signature"
                .into(),
            suggestions: Vec::new(),
        })
    }

    fn infer_error(&mut self, _env: &mut Vec<(String, Ty)>, e: &ast::Expr) -> R<Ty> {
        let ExprKind::Error = &e.kind else {
            unreachable!("dispatched on ExprKind::Error")
        };
        Ok(self.fresh())
    }

    pub(crate) fn lookup(&mut self, n: &str, site: u32, sp: Span) -> Result<Ty, Fail> {
        let binding = self.env.scope.get(n).cloned();
        // Record **what this occurrence resolved to**, keyed by its `ExprId`.
        //
        // This is the fact a consumer working from the tree needs and cannot
        // reconstruct: `use_ty` says what type an expression has, but not which
        // definition a name referred to. Without it, any phase that wants to
        // expand a call has to look the name up again in the scope — and a
        // second lookup is a second answer waiting to disagree with the first.
        // That is the shape of the bugs this project kept producing: an alias
        // followed in checking but not in elaboration, a call the checker took
        // and the elaborator refused.
        //
        // Recorded here because this is the single place a module-scope name
        // becomes a binding; a resolution recorded anywhere else could fall out
        // of step with the one actually used.
        if let Some(resolved) = binding.as_ref().and_then(Resolved::of_binding) {
            self.resolutions.insert((self.module, site), resolved);
        }
        match binding {
            Some(Binding::Def(dm, di)) => self.def_type(dm, di, site, sp),
            Some(Binding::Overloads(om, is)) => Ok(self.overload_type(n, om, &is, site, sp)),
            Some(Binding::Module(_)) => Err(Fail::kinded(
                crate::workspace::DiagKind::UnknownName,
                format!("`{n}` is a module; refer to a definition as `{n}.name`"),
            )),
            None => {
                // A name from another language first: it is the common case for a
                // reader arriving from SQL, and the edit-distance hint actively
                // misleads there — `null` is six edits from `nothing`, and three
                // from `fullJoin`, so the near-miss would name something unrelated.
                if let Some(what) = crate::suggest::from_another_language(n) {
                    return Err(Fail::kinded(
                        crate::workspace::DiagKind::UnknownName,
                        format!("`{n}` is not this language's name: {what}"),
                    ));
                }
                let hint =
                    crate::suggest::did_you_mean(n, self.env.scope.keys().map(String::as_str));
                Err(Fail::kinded(
                    crate::workspace::DiagKind::UnknownName,
                    format!("unknown name `{n}`{hint}"),
                ))
            }
        }
    }

    pub(crate) fn def_type(&mut self, m: usize, i: usize, site: u32, sp: Span) -> Result<Ty, Fail> {
        match self.def_scheme(m, i) {
            Some(s) if s.failed => Err(self.failed_use(m, i)),
            Some(s) => {
                let (ty, instance) = self.instantiate(&s, sp, Some(site))?;
                self.instances.insert(site, instance);
                Ok(ty)
            }
            None => Ok(self.fresh()),
        }
    }

    pub(crate) fn failed_use(&self, m: usize, i: usize) -> Fail {
        let name = if m == self.module {
            Some(self.defs.get(i).name.as_str())
        } else {
            self.env.owns.get(&m).and_then(|own| {
                own.iter().find_map(|(n, b)| match b {
                    Binding::Def(dm, di) if (*dm, *di) == (m, i) => Some(n.as_str()),
                    Binding::Overloads(dm, is) if *dm == m && is.contains(&i) => Some(n.as_str()),
                    _ => None,
                })
            })
        };
        match name {
            Some(n) => Fail::from(format!(
                "`{}` has a type error, so this use cannot be checked",
                op_name(n)
            )),
            None => Fail::from("this name has a type error, so this use cannot be checked"),
        }
    }

    // ── coercions at expectations ──────────────────────────────────────────

    /// Unify `actual` with `expected`, allowing constant lifting into `expr`,
    /// int → float and string → date / timestamp widening, expressions as sort keys, and
    /// records as window specs (also inside lists).
    /// Is `actual` usable where `expected` is wanted?
    ///
    /// The arms are grouped by **what kind of rule they are**, because that is the
    /// distinction a reader needs and the one the old flat list of eleven hid
    /// (`docs/research/EFFECT-SYSTEM.md` §5). Only two groups are type theory:
    ///
    /// * **A — `Expr` is a functor over values.** `Expr g r` maps over its value
    ///   index, preserving the grade; `list` and `maybe` map the same way.
    /// * **B — unit and subeffecting.** A value is an `Expr const r` value, and a
    ///   lower grade may stand where a higher one is wanted.
    /// * **C — the SQL three-valued-logic bridge.** The one rule where the type
    ///   system is *looser* than the value discipline, and a theorem rather than a
    ///   choice: SQL says `NULL = anything` is never true.
    /// * **D — implementation machinery.** Record slots, sort-key entry, window
    ///   specs. These are how the checker realises A–C, not rules of the
    ///   calculus; a different implementation would not need them.
    ///
    /// `EFFECT-SYSTEM.md` §9 asks for a regrouping that makes D visibly separate.
    /// This is that regrouping: every arm is labelled with its group.
    ///
    /// The arms are **not** reordered into A, B, C, D. Match priority is part of
    /// the rule here — the record-slot arms in D have to come before the value
    /// rules or a record literal would be coerced by the wrong one — so the order
    /// is the one that is correct, and the labels are what a reader follows. The
    /// labels therefore interleave; that is the honest picture, not a neat one.
    pub(crate) fn coerce(&mut self, actual: &Ty, expected: &Ty) -> U {
        // `whnf` rather than `resolve`: a row operation that has fields to
        // compute should be computed before the two sides are compared, or a
        // `merge` that could reduce is compared as an opaque term and the
        // coercion misses. `whnf` reduces what it can and returns a stuck term
        // unchanged, so this is a refinement of `resolve`, not a replacement for
        // it.
        let (a, e) = (self.whnf(actual), self.whnf(expected));
        // Four groups, called in a fixed order. **The order is the rule**: the
        // record-slot arms must precede the value rules, or a record literal would
        // be coerced by the wrong one. Each group answers `None` when it does not
        // apply, so the next is tried — a chain of guards instead of one flat
        // match, which keeps the priority explicit rather than living in arm
        // order.
        //
        // The grouping is `EFFECT-SYSTEM.md` §5: `record_slot` and `stage_entry`
        // are D, `value` is A and B, `sql_bridge` is C.
        if self.coerce_record_slot(&a, &e)?.is_some() {
            return Ok(());
        }
        if self.coerce_value(&a, &e)?.is_some() {
            return Ok(());
        }
        if self.coerce_sql_bridge(&a, &e)?.is_some() {
            return Ok(());
        }
        if self.coerce_stage_entry(&a, &e)?.is_some() {
            return Ok(());
        }
        // Advice for a later diagnostic, never a change to inference: if this
        // use pins a bare lambda parameter to an expression, remember the row it
        // was pinned to. The fallback below still binds the parameter to the
        // whole expression (that is what lets a caller pass a column), but a
        // second use at another row will fail — and `step_field` can then say
        // *which parameter* to annotate instead of only which column is missing.
        if let (Ty::Var(id), Ty::Con("expr", ea)) = (&a, &e) {
            if ea.len() == 3 {
                if let Some((_, name)) = self.lambda_params.iter().rev().find(|(v, _)| v == id) {
                    self.param_rows.push((name.clone(), ea[1].clone()));
                }
            }
        }
        // ── (D) the fallback ──────────────────────────────────────────────────
        //
        // Structural unification, preceded by a nullability check that exists
        // because a column's value type is *shared* with the row it came from.
        //
        // A column reference's value type is the type it has *in its row*. Binding
        // that variable from the outside — `length .s` wants a non-null `string` —
        // would redeclare a `maybe string` column instead of disagreeing with it,
        // and the disagreement then surfaced somewhere else entirely: at whichever
        // argument of the enclosing call was checked last. Consulting the row first
        // turns that into an error at the reference, which is the place to change.
        if let Some(m) = self.field_nullability_clash(&a, &e) {
            return Err(Fail::from(m).located(Some(self.span)));
        }
        self.subsume(&a, &e)
    }

    /// A record checks against an expression map pointwise, independently of what
    /// function consumes it. Its result types aren't the raw field types.
    fn coerce_record_slot(&mut self, a: &Ty, e: &Ty) -> Result<Option<()>, Fail> {
        if let (Ty::Con("row", args), Some((grade, input, values))) = (a, expr_row_parts(e)) {
            // A neutral map over an unknown value-row compares structurally;
            // a known record can instead synthesize that row pointwise.
            if expr_map(a).is_some() {
                return Ok(None);
            }
            self.pending.push((
                Cons::ExprRow {
                    fields: args[0].clone(),
                    grade,
                    input,
                    output: values,
                },
                self.span,
            ));
            return Ok(Some(()));
        }
        Ok(None)
    }

    /// (A, B) the `Expr` functor, and the unit/drop of its wrapper.
    fn coerce_value(&mut self, a: &Ty, e: &Ty) -> Result<Option<()>, Fail> {
        match (a, e) {
            // `EFFECT-SYSTEM.md` §5.3, (Unit). The literal rules are this rule
            // plus `lift`'s own widening: a literal is a *value*, so it can stand
            // where an expression is wanted, carrying whatever grade the context
            // needs (that freedom is (Sub), and it is why `1` is usable in a
            // `where`, a `select` and an `agg` alike).
            (Ty::Con(s, sa), Ty::Con("expr", ea)) if sa.is_empty() && SCALARS.contains(s) => {
                let v = ea[2].clone();
                self.lift(s, &v).map(|_| Some(()))
            }
            // A literal against a *bare* scalar. `ta.is_empty()` used to be
            // required here, which silently excluded `decimal p s` — the one
            // scalar whose constructor carries arguments — so `f : decimal 10 2
            // -> …` refused `f 1` while `f : float -> …` accepted `f 1`. Both
            // are the same concession, and the `expr`-wrapped arm above (rule 3)
            // already lifted to `decimal`; only this one did not.
            //
            // The guard still rules out the composite constructors: `maybe int`
            // and `list int` are not scalars, and a literal is not a lift *into*
            // them (that would turn `1` into `just 1`, which the language says
            // with `just`). `decimal` is the sole exception, and `lift`'s own
            // `("int", "decimal")` arm decides that — this rule only chooses to
            // ask it.
            (Ty::Con(s, sa), Ty::Con(t, ta))
                if sa.is_empty()
                    && SCALARS.contains(s)
                    && (ta.is_empty() || (*t == "decimal" && ta.len() == 2)) =>
            {
                self.lift(s, e).map(|_| Some(()))
            }
            // (Unit) again, for a value the checker types directly. A list literal
            // (`[1, 2]`) is a value with no expression wrapper; in expression
            // position it reads as an expression over no row, exactly like the
            // row-free expression below reads as a value in the other direction.
            // Only `list` needs an arm here: every other value type is a scalar,
            // and a scalar reaches `Expr` through `lift` above.
            (Ty::Con("list", _), Ty::Con("expr", ea)) if ea.len() == 3 => {
                self.unify(&ea[2], a).map(|_| Some(()))
            }

            (Ty::Con("expr", ea), want)
                if ea.len() == 3
                    && self.is_row_free(ea)
                    && matches!(
                        self.resolve(want),
                        Ty::Con(s, sa) if sa.is_empty() && SCALARS.contains(&s)
                    ) =>
            {
                self.unify(&ea[2], want).map(|_| Some(()))
            }
            // `EFFECT-SYSTEM.md` §5.2: `A ⟹ B` gives `Expr g r A ⟹ Expr g r B`,
            // preserving the grade. `list` maps the same way; the `Expr` case is
            // handled by the value rules above (the value slot is unified, so the
            // element coercion runs through the ordinary path).
            (Ty::Con("list", x), Ty::Con("list", y)) => {
                let (x, y) = (x[0].clone(), y[0].clone());
                self.coerce(&x, &y).map(|_| Some(()))
            }
            _ => Ok(None),
        }
    }

    /// (C) SQL's three-valued logic.
    fn coerce_sql_bridge(&mut self, a: &Ty, e: &Ty) -> Result<Option<()>, Fail> {
        match (a, e) {
            // `EFFECT-SYSTEM.md` §5.4. This is the one arm where the type system
            // is looser than the value discipline, and it is a *theorem*, not a
            // choice: SQL already says `NULL = anything` is never true.
            //
            // A join predicate: `bool` in the signature, `maybe bool` accepted.
            //
            // The row `(join ?r ?s)` appears in no other position, so this is
            // exactly the join predicate and nothing else. SQL's own join
            // semantics already say `NULL = anything` is never true, which is
            // what joining on a key that an outer join made nullable wants — so
            // the value needs no rewrite, only the type system's permission.
            //
            // Without it a three-table left join whose second key had gone
            // nullable could not be written at all, and the only advice the
            // compiler gave (`?? 0`) emits `COALESCE(key, 0)`, which matches a
            // NULL-extended row to a real row whose key is 0.
            (Ty::Con("expr", a), Ty::Con("expr", e))
                if a.len() == 3
                    && e.len() == 3
                    && matches!(self.resolve(&e[1]), Ty::Con("join", _))
                    && matches!(self.resolve(&a[2]), Ty::Con("maybe", m) if matches!(self.resolve(&m[0]), Ty::Con("bool", b) if b.is_empty())) =>
            {
                self.unify(&a[0], &e[0])?;
                self.unify(&a[1], &e[1]).map(|_| Some(()))
            }
            _ => Ok(None),
        }
    }

    /// (D) stage entry points.
    fn coerce_stage_entry(&mut self, a: &Ty, e: &Ty) -> Result<Option<()>, Fail> {
        match (a, e) {
            // Entry points into stage constraints rather than subsumption rules: a
            // sort key has to *say* its direction, and a record has to be converted
            // into the window spec the stage reads.
            (Ty::Con("expr", ea), Ty::Con("sortkey", _)) => {
                self.key_phase(&ea[0].clone())?;
                Err(Fail::from(
                    "a sort key must say its direction: write `asc <expr>` or `desc <expr>` — \
                 `order [asc .a, desc .b]`"
                        .to_string(),
                ))
            }
            (Ty::Con("row", fields), Ty::Con("winspec", w)) => {
                let r = w[0].clone();
                self.winspec(&fields[0], &r).map(|_| Some(()))
            }
            _ => Ok(None),
        }
    }

    /// Would binding the field's value to `e` contradict the row it came from?
    ///
    /// The value type and the row's field type are one variable, so a `coerce` that
    /// binds it never reaches the row constraint: it *replaces* the column's type
    /// with the one the caller wanted. A `maybe string` column used where a
    /// non-null `string` is expected is a real error, and this is where it is
    /// caught.
    fn field_nullability_clash(&mut self, a: &Ty, e: &Ty) -> Option<String> {
        let v = match self.resolve(a) {
            Ty::Var(v) => v,
            _ => return None,
        };
        let wants_non_null = !matches!(self.resolve(e), Ty::Con("maybe", _));
        if !wants_non_null {
            return None;
        }
        // The row each reference read, and the field type recorded there.
        for (value, row) in self.field_values.clone() {
            if !matches!(self.resolve(&value), Ty::Var(u) if u == v) {
                continue;
            }
            let (fields, _) = self.flatten(&row);
            for (name, ty) in fields {
                if let Ty::Con("maybe", inner) = self.resolve(&ty) {
                    let inner = inner[0].clone();
                    // Only when it is the same variable chain: the recorded field
                    // may already have been resolved apart by an earlier binding.
                    if matches!(self.resolve(&inner), Ty::Var(w) if w == v) {
                        return Some(format!(
                            "`{name}` is a `maybe {}` column, so it cannot be used where a                              non-null value is wanted; use `.{name} ?? default` to give it one",
                            self.show(&inner)
                        ));
                    }
                }
            }
        }
        None
    }

    pub(crate) fn lift(&mut self, s: &'static str, target: &Ty) -> U {
        match self.resolve(target) {
            Ty::Var(_) if matches!(s, "int" | "string") => {
                self.pending.push((
                    Cons::Lit {
                        lit: s,
                        target: target.clone(),
                    },
                    self.span,
                ));
                Ok(())
            }
            // Integer literals widen to the wider numeric types, and string
            // literals to the two temporal ones. An integer is *exactly*
            // representable as a `float` and as a `decimal`, so accepting `2`
            // where either is expected is the same concession — leaving
            // `decimal` out made the two numeric types disagree for no reason a
            // reader could see (`.a > 2` worked on a `float` column and was
            // rejected one line later on a `decimal` one).
            //
            // `float` does **not** widen to `decimal`, and that is deliberate: a
            // binary float is not exactly representable in a base-10 type with a
            // fixed scale, so the conversion is `toDecimal`, where the author
            // states the precision and scale. This function lifts *literals*; it
            // is not a general type conversion.
            Ty::Con(t, args)
                if args.is_empty()
                    && matches!((s, t), ("int", "float") | ("string", "date" | "timestamp")) =>
            {
                Ok(())
            }
            Ty::Con(t, _) if matches!((s, t), ("int", "decimal")) => Ok(()),
            _ => self.unify(&con(s), target),
        }
    }

    /// Does this expression read a row? `expr ?g r a` does when `r` is bound to
    /// one. A free row means the expression is built from constants, which is
    /// what makes `year currentDate` a value.
    ///
    /// The phase matters too: an aggregate (`expr agg expr row ?r a`) has a free
    /// inner row in the same way, and it is *not* a value — it is a row
    /// computation, which the phase slot says.
    fn is_row_free(&self, ea: &[Ty]) -> bool {
        // `expr` is always `[phase, row, value]`; a two-slot shape existed while
        // the phase was optional and no longer does.
        let debug_assert_len = ea.len() == 3;
        debug_assert!(debug_assert_len, "`expr` must have three slots");
        let (row, phase_ok) = (
            &ea[1],
            matches!(
                self.resolve(&ea[0]),
                Ty::Con("col", _) | Ty::Con("const", _) | Ty::Var(_)
            ),
        );
        // A free row means "built from constants" only when *nothing* asks the
        // row for a column. A deferred column requirement leaves the row a
        // variable, but the expression still reads a row — `.a` alone is a
        // column reference, not a value, and dropping it to `int` here is how
        // `x : int = .a` would start type-checking.
        phase_ok && matches!(self.resolve(row), Ty::Var(_)) && !self.row_required(row)
    }

    /// Does this type mention a value variable that a pending column
    /// requirement still has to pin?
    fn awaits_field(&self, t: &Ty, awaiting: &std::collections::HashSet<u32>) -> bool {
        match self.resolve(t) {
            Ty::Var(v) => awaiting.contains(&v),
            Ty::Con(_, args) => args.iter().any(|a| self.awaits_field(a, awaiting)),
            Ty::Fun(a, b) => self.awaits_field(&a, awaiting) || self.awaits_field(&b, awaiting),
            Ty::Row(fs, tail) => {
                fs.iter().any(|(_, t)| self.awaits_field(t, awaiting))
                    || self.awaits_field(&tail, awaiting)
            }
            Ty::MapKey(km, row) => {
                self.awaits_field(&km, awaiting) || self.awaits_field(&row, awaiting)
            }
            Ty::Stuck(_, args) => args.iter().any(|a| self.awaits_field(a, awaiting)),
            _ => false,
        }
    }

    /// Is this row (or one side of a join row) the subject of a pending column
    /// requirement?
    pub(crate) fn row_required(&self, t: &Ty) -> bool {
        match self.resolve(t) {
            Ty::Var(v) => self.pending.iter().any(|(c, _)| {
                matches!(
                    c,
                    Cons::Field { row, .. }
                        if matches!(self.resolve(row), Ty::Var(w) if w == v)
                )
            }),
            Ty::Con("join", args) => args.iter().any(|a| self.row_required(a)),
            _ => false,
        }
    }

    pub(crate) fn key_phase(&mut self, p: &Ty) -> U {
        self.place(Place::Key, p)
    }

    /// The phase a value's type carries, in the form the placement rules take.
    ///
    /// An `expr` names its phase in its first slot; an aggregate or a window is
    /// its own phase; everything else is a constant. `const` is a phase like the
    /// other three rather than the absence of one — `mix` has it as its unit and
    /// `rules::place` accepts it everywhere, so the four together are a complete
    /// kind (see `docs/research/CORE-CALCULUS-V2.md` §3, §9).
    fn value_phase(&self, t: &Ty) -> Ty {
        match self.resolve(t) {
            Ty::Con("expr", ea) => ea[0].clone(),
            Ty::Con("agg", _) => con("agg"),
            Ty::Con("win", _) => con("win"),
            _ => con("const"),
        }
    }

    pub(crate) fn winspec(&mut self, spec: &Ty, r: &Ty) -> U {
        let (fs, tail) = self.flatten(spec);
        self.unify(&tail, &Ty::Empty)?;
        for (k, t) in fs {
            let want = match k.as_str() {
                // A partition key is a row expression, *not* a sort key: the two
                // differ in key phase, and `sortkey` here made a partition
                // element that was still a hole become a sort key — so
                // `partition = [year .at]` asked `year` for a `sortkey`.
                rules::winspec::PARTITION => {
                    let a = self.fresh();
                    let want = list(expr(con("col"), r.clone(), a.clone()));
                    // A partition key ignores a direction marker: `[asc .x]` is
                    // `[.x]` here. Accepting it *only* in this position keeps
                    // `asc (desc .x)` an error.
                    if let (Ty::Con("list", xs), Ty::Con("list", _)) = (self.resolve(&t), &want) {
                        for x in xs {
                            let e = expr(con("col"), r.clone(), a.clone());
                            match self.resolve(&x) {
                                Ty::Con("sortkey", ka) => self.unify(&ka[0], r)?,
                                other => self.coerce(&other, &e)?,
                            }
                        }
                        continue;
                    }
                    want
                }
                rules::winspec::ORDER => list(sortkey(r.clone())),
                // A frame is data, not a constructor: the prelude builds a
                // record and `over` reads it. Typing it here is the *only*
                // frame rule the checker has; the words it accepts are checked
                // where the record is interpreted (`normalize::scalar`).
                rules::winspec::FRAME => frame_record_type(),
                o => {
                    return Err(Fail::from(format!(
                        "unknown window spec field `{o}`; expected {}",
                        rules::winspec::names()
                    )))
                }
            };
            self.coerce(&t, &want)
                .map_err(|m| format!("window spec field `{k}`: {m}"))?;
        }
        Ok(())
    }

    /// The nullable advice for a failed overload, if one applies.
    ///
    /// The `maybe` is *inside* a row expression (`expr ?g ?r (maybe int)`), so the
    /// comparison is between the candidates' value slots. The sentence names the
    /// *argument's* type rather than a candidate's parameter: the parameter is
    /// written with the signature's variables (`decimal a b`), and what the reader
    /// has in hand is the column.
    fn overload_nullable_note(
        &mut self,
        module: usize,
        cands: &[usize],
        target: &Ty,
    ) -> Option<String> {
        let value = |this: &Self, t: &Ty| -> Ty {
            match this.resolve(t) {
                Ty::Con("expr", ea) if ea.len() >= 2 => this.resolve(&ea[ea.len() - 1]),
                other => other,
            }
        };
        for &i in cands {
            let sig = self.cand_scheme(module, i);
            let (trail, nvars) = (self.trail.len(), self.vars.len());
            let t = self.inst(&sig.ty, &mut HashMap::new(), &sig.gens);
            let mut c = t;
            let mut u = target.clone();
            let mut note = None;
            while let (Ty::Fun(cp, cr), Ty::Fun(up, ur)) = (self.resolve(&c), self.resolve(&u)) {
                let (cv, av) = (value(self, &cp), value(self, &up));
                if let Some(n) = crate::check::overload::nullable_note(&cv, &av, self) {
                    note = Some(n);
                    break;
                }
                c = (*cr).clone();
                u = (*ur).clone();
            }
            while self.trail.len() > trail {
                let (v, old) = self.trail.pop().expect("trail entry");
                if (v as usize) < nvars {
                    self.vars[v as usize] = old;
                }
            }
            self.vars.truncate(nvars);
            if note.is_some() {
                return note;
            }
        }
        None
    }

    /// `no overload` for a use at `sp`, labelled with the field it is in.
    ///
    /// An overload failure is reported when the constraint is solved, which is long
    /// after the projection field holding it was checked — so the message named the
    /// operator and not the field. `select { x = .name + 1 }` and
    /// `select { x = upper .id }` are the same mistake in the same place and read
    /// differently: one says which field, the other does not. The field spans are
    /// already kept (for the nullable rewrite); this asks them which field holds
    /// this use.
    /// Is `over` being given a function that is already a window?
    ///
    /// `over : winspec ?r -> expr agg expr ?g ?r a -> expr win expr ?g ?r a` turns an *aggregate* into a
    /// window. `rowNumber` and its relatives are already `winspec ?r -> win (…)`, so
    /// `over { … } (rowNumber)` cannot type-check — and the reader who wrote it most
    /// likely wanted `rowNumber { … }`, which is the same spec without the wrapper.
    ///
    /// The test is on the argument's own type, which is why this runs before the
    /// application is unified: the two `over` overloads are tried in order, and the
    /// failure that surfaces is between `agg (… c)` and `agg (… (maybe c))` — a detail
    /// of the overloads rather than of what the reader wrote.
    fn over_applied_to_a_window(
        &mut self,
        callee: &ast::Expr,
        args: &[ast::Expr],
    ) -> Option<String> {
        let ast::ExprKind::Name(name) = &callee.kind else {
            return None;
        };
        if name != "over" {
            return None;
        }
        let ast::ExprKind::Name(window) = &args.last()?.kind else {
            return None;
        };
        let binding = self.env.scope.get(window).cloned()?;
        let ty = match binding {
            Binding::Def(m, i) => self.def_scheme(m, i)?.ty,
            Binding::Overloads(m, is) => self.def_scheme(m, *is.first()?)?.ty,
            Binding::Module(_) => return None,
        };
        let Ty::Fun(first, rest) = self.resolve(&ty) else {
            return None;
        };
        // The result is `expr ?g ?r (win …)` — `win` is the *phase* argument of `expr`, not a
        // type of its own — so the second half is checked through it. Measured: the
        // resolved shape is `Con("winspec", [Gen(0)]) -> Con("expr", [Con("win", []), …])`.
        let phase = match self.resolve(&rest) {
            Ty::Con("expr", mut ea) if ea.len() == 3 => ea.remove(0),
            _ => return None,
        };
        if !matches!(self.resolve(&first), Ty::Con("winspec", _))
            || !matches!(self.resolve(&phase), Ty::Con("win", _))
        {
            return None;
        }
        Some(
            "`over` takes an aggregate to turn into a window, and this is already a \
             window function: it takes the spec itself. Write `rowNumber { order = \
             [asc .x] }` — and keep `over { … } (sum .n)` for aggregates"
                .to_string(),
        )
    }

    /// `sum -1` in a field: a negative argument that `-` took as a subtraction from a
    /// *function*.
    ///
    /// The same precedence slip as `& limit -1`, one level down. `& limit -1` is caught
    /// where the stage is an argument of `&`; `agg { x = sum -1 }` is caught here, because
    /// the application is `_-_ sum 1` and the reader's mistake is the *first operand*.
    /// Both messages say the same thing: the operator binds tighter than the reader
    /// expected, and parentheses fix it.
    ///
    /// Narrow on purpose — the operand must be a name whose **type** is a function or an
    /// `agg`/`win` producer, so `age - 1` on a column is left alone.
    fn negative_operand(&mut self, callee: &ast::Expr, args: &[ast::Expr]) -> Option<String> {
        let ast::ExprKind::Name(op) = &callee.kind else {
            return None;
        };
        let spelling = op_spelling(op)?;
        if !matches!(spelling, "-" | "+") || args.len() != 2 {
            return None;
        }
        let ast::ExprKind::Name(operand) = &args[0].kind else {
            return None;
        };
        let shown = match &args[1].kind {
            ast::ExprKind::Lit(cagara_syntax::ast::Lit::Int(v)) => v.to_string(),
            ast::ExprKind::Lit(cagara_syntax::ast::Lit::Float(v)) => v.to_string(),
            _ => return None,
        };
        let binding = self.env.scope.get(operand).cloned()?;
        let ty = match binding {
            Binding::Def(m, i) => self.def_scheme(m, i)?.ty,
            Binding::Overloads(m, is) => self.def_scheme(m, *is.first()?)?.ty,
            Binding::Module(_) => return None,
        };
        let resolved = self.resolve(&ty);
        let not_a_number = match &resolved {
            Ty::Fun(..) => true,
            other => {
                let rendered = self.show(other);
                let result = rendered.rsplit(" -> ").next().unwrap_or("");
                result.starts_with("agg") || result.starts_with("win")
            }
        };
        if !not_a_number {
            return None;
        }
        Some(format!(
            "`{operand} {spelling}{shown}` reads as `{operand} {spelling} {shown}`: `{spelling}` \
             binds tighter than the argument list, so this subtracts from `{operand}` rather \
             than passing it a negative argument. Write `{operand} ({spelling}{shown})`"
        ))
    }

    /// `& stage -1`: a negative argument that `-` took as a subtraction.
    ///
    /// `-` is infix at a tighter precedence than `&`, so `limit -1` parses as
    /// `limit - 1` — subtracting one from the `limit` *function* — and the diagnostic
    /// that follows talks about function types the reader never wrote. The spelling
    /// that works is `limit (-1)`, and that is what this says.
    ///
    /// Narrow on purpose: the argument must be a numeric operator applied to a name
    /// that **resolves to a function**. That is the condition that makes this not a
    /// guess — a function is never a number, so `stage - 1` cannot be a program, while
    /// `n - 1` on an ordinary value is left alone. That is why the name's *type* is
    /// looked up rather than its spelling.
    fn negative_argument(&mut self, arg: &ast::Expr) -> Option<String> {
        let ast::ExprKind::App(f, args) = &arg.kind else {
            return None;
        };
        let ast::ExprKind::Name(op) = &f.kind else {
            return None;
        };
        let spelling = op_spelling(op)?;
        if !matches!(spelling, "-" | "+") || args.len() != 2 {
            return None;
        }
        let ast::ExprKind::Name(callee) = &args[0].kind else {
            return None;
        };
        // The operand as written, when it is a literal: the reader recognises their own
        // `-1` faster than a description of it.
        let shown = match &args[1].kind {
            ast::ExprKind::Lit(cagara_syntax::ast::Lit::Int(v)) => v.to_string(),
            ast::ExprKind::Lit(cagara_syntax::ast::Lit::Float(v)) => v.to_string(),
            _ => return None,
        };
        // Is the left operand something a number cannot be? A stage is a function;
        // `sum` is an `expr ?g ?r a -> expr agg expr ?g ?r a`, and `sum - 1` is the same slip in
        // a field. A plain number or column is neither, and is left alone — which is
        // why the name's *type* is looked up rather than its spelling.
        let binding = self.env.scope.get(callee).cloned()?;
        let ty = match binding {
            Binding::Def(m, i) => self.def_scheme(m, i)?.ty,
            Binding::Overloads(m, is) => self.def_scheme(m, *is.first()?)?.ty,
            Binding::Module(_) => return None,
        };
        let resolved = self.resolve(&ty);
        let not_a_number = match &resolved {
            // A stage: `limit`, `where`, `order` — and `sum`, whose result is an
            // `expr agg expr ?g ?r a`.
            Ty::Fun(..) => true,
            other => {
                let shown = self.show(other);
                let result = shown.rsplit(" -> ").next().unwrap_or("");
                result.starts_with("agg") || result.starts_with("win")
            }
        };
        if !not_a_number {
            return None;
        }
        Some(format!(
            "`{callee} {spelling}{shown}` reads as `{callee} {spelling} {shown}`: `{spelling}` \
             binds tighter than `&`, so this subtracts from the `{callee}` stage instead of \
             passing it a negative argument. Write `{callee} ({spelling}{shown})`"
        ))
    }

    fn no_overload_at(
        &mut self,
        module: usize,
        name: &str,
        cands: &[usize],
        target: &Ty,
        sp: Span,
    ) -> Fail {
        let msg = self.no_overload_message(module, name, cands, target);
        let message = match self.field_label(sp) {
            Some(l) => format!("field `{l}`: {msg}"),
            None => msg,
        };
        Fail::kinded(crate::workspace::DiagKind::Overload, message)
    }

    /// Where field `l` of the record literal is written.
    fn field_span(&self, stage: Span, l: &str) -> Option<Span> {
        self.field_spans
            .get(&(stage.start, stage.end))?
            .iter()
            .find(|(n, _)| n == l)
            .map(|(_, sp)| *sp)
    }

    /// The projection field whose expression contains `sp`, if any.
    ///
    /// `field_spans` is keyed by the record literal's span and was added for the
    /// nullable rewrite, which needs a field's own span to edit. This asks the same
    /// map the other question — which field is this use in — and the answer is the
    /// innermost containing one, because a nested record is a field of a field.
    fn field_label(&self, sp: Span) -> Option<String> {
        self.field_spans
            .values()
            .flatten()
            .filter(|(_, f)| f.start <= sp.start && sp.end <= f.end)
            .min_by_key(|(_, f)| f.end - f.start)
            .map(|(n, _)| n.clone())
    }

    /// The `no overload` diagnostic, with each candidate's first disagreement.
    ///
    /// Listing the signatures alone makes the reader compare three of them
    /// against one use by hand, and the use is the part that is usually wrong.
    /// Saying *where* each candidate parts company turns that into one line per
    /// candidate: `argument 1 expects int, the use has string`.
    fn no_overload_message(
        &mut self,
        module: usize,
        name: &str,
        cands: &[usize],
        target: &Ty,
    ) -> String {
        let mut msg = format!(
            "no overload of `{}` matches {}",
            op_name(name),
            self.show(target)
        );
        // Division is the one arithmetic operator money does not have a form of,
        // and the reason is the engines rather than the type system: PostgreSQL
        // keeps a decimal quotient exact and DuckDB promotes it to `DOUBLE`, so a
        // same-type rule would be a promise one target breaks. Saying that here is
        // more useful than a list of candidates that were never going to match.
        // A `maybe` where a present value is wanted: the mismatch path offers the
        // `??` fix, and the overload path should not be silent about it.
        if self.show(target).contains("maybe") {
            if let Some(note) = self.overload_nullable_note(module, cands, target) {
                msg.push_str(&note);
            }
        }
        if name == "_/_" && self.show(target).contains("decimal") {
            msg.push_str(
                "\n  `decimal` division has no overload: PostgreSQL keeps a quotient exact and \
                 DuckDB promotes it to `DOUBLE`, so no same-type rule holds on both; divide \
                 with `toFloat`, then `toDecimal p s` the result",
            );
        }
        for &i in cands {
            let sig = self.cand_shown(module, i);
            match self.divergence(module, i, target) {
                Some(why) => msg.push_str(&format!("\n  `{sig}`: {why}")),
                // Nothing concrete to compare: the candidate is not *ruled out*
                // by a type, so say that rather than inventing a difference.
                None => msg.push_str(&format!("\n  `{sig}`: differs elsewhere")),
            }
        }
        msg
    }

    // ── primitives ─────────────────────────────────────────────────────────

    pub(crate) fn prim_type(&mut self, p: Prim, tag: Option<&str>, sp: Span) -> Ty {
        use Contract::*;
        // One table decides what reaches this function and *which* rule it
        // takes: `Prim::contract`. The match below is exhaustive over
        // `Contract`, so a new contract primitive cannot be added to the table
        // and silently left untyped here — the compiler asks for its arm.
        let Some(contract) = p.contract() else {
            unreachable!("`{p:?}` has no stage contract, so it has no compiler-side type")
        };
        match contract {
            // Only a contract primitive reaches this function: `check_def`
            // calls it for one, and for a definition that is an alias of one.
            // Every other primitive's declared type is the whole story.
            Where => {
                let (pred, r) = (self.fresh(), self.fresh_row());
                self.pending.push((
                    Cons::Filter {
                        pred: pred.clone(),
                        row: r.clone(),
                    },
                    sp,
                ));
                fun(pred, fun(query(r.clone()), query(r)))
            }
            Select | Agg | Update => {
                let input = self.fresh_row();
                let values = self.fresh_row();
                let context = if matches!(contract, Agg) {
                    Place::Agg
                } else {
                    Place::Select
                };
                self.pending.push((Cons::NonEmpty(values.clone()), sp));
                let result = if matches!(contract, Update) {
                    merge_rows(input.clone(), values.clone())
                } else {
                    values.clone()
                };
                fun(
                    mapped_record(con(context.cap().name()), input.clone(), values),
                    fun(query(input), query(result)),
                )
            }
            // `requirePresent .k` keeps the rows where `k` is present and
            // refines `k` from `maybe a` to `a`. The rule is the definition's
            // own, and it is stated *twice* in the signature for the same
            // reason `omit`'s is: the label comes from `columnLabel ?k`, the
            // input row from `?r`, and the output is the term `present ?k ?r` —
            // so the obligation is this stage's, instantiated per use, rather
            // than something a later pass recovers from a composed result.
            //
            // The value type is pinned to `maybe ?a` here rather than left open:
            // a column that is not nullable has nothing to refine, and that is
            // this stage's error to report.
            Present => {
                let (k, r, a) = (self.fresh(), self.fresh_row(), self.fresh());
                let out = present_field(k.clone(), r.clone());
                self.pending.push((
                    Cons::Present {
                        label: k.clone(),
                        input: r.clone(),
                        output: out.clone(),
                    },
                    sp,
                ));
                // The marker's payload is the *value* type the reference must
                // have. The row is stated by `Cons::Present` instead, so a
                // singleton reference row never gets unified with the query's.
                let param = Ty::Con("columnLabel", vec![k, maybe(a)]);
                fun(param, fun(query(r), query(out)))
            }
            // `omit "k"` drops one column. The rule is the definition's own:
            // the label comes from the signature's `symbol ?k`, the input row
            // from its `r`, and the output row is `removeKey ?k ?r` — the same
            // term the signature names, which is what makes the equation
            // `input ~ { k : t | output }` an obligation of *this* stage rather
            // than something a later pass recovers from a composed result.
            Omit => {
                let (k, r) = (self.fresh(), self.fresh_row());
                let out = remove_key(k.clone(), r.clone());
                self.pending.push((
                    Cons::Omit {
                        label: k.clone(),
                        input: r.clone(),
                        output: out.clone(),
                    },
                    sp,
                ));
                fun(Ty::Con("keyLabel", vec![k]), fun(query(r), query(out)))
            }
            Contract::Join => {
                let Some(kind) = tag.and_then(crate::primitive::join_kind) else {
                    unreachable!("`{p:?}` has no join tag, so it has no compiler-side type")
                };
                let nullable = match kind {
                    JoinKind::Inner => (false, false),
                    JoinKind::Left => (false, true),
                    JoinKind::Right => (true, false),
                    JoinKind::Full => (true, true),
                };
                let (l, r, pred, out) = (
                    self.fresh_row(),
                    self.fresh_row(),
                    self.fresh(),
                    self.fresh_row(),
                );
                self.pending.push((
                    Cons::JoinOn {
                        pred: pred.clone(),
                        left: l.clone(),
                        right: r.clone(),
                    },
                    sp,
                ));
                let c = Cons::JoinOut {
                    left: l.clone(),
                    right: r.clone(),
                    out: out.clone(),
                    nullable,
                };
                self.pending.push((c, sp));
                fun(query(r), fun(pred, fun(query(l), query(out))))
            }
            Set => {
                // `union b a`: two rows that must agree, and the answer is the
                // *subject's* row — the last argument, which the pipeline
                // supplies. `Cons::Set` is where "must agree" is checked, so the
                // result is one of the two variables rather than a third unified
                // with both: unifying two fresh variables is ambiguous in
                // direction, and the ambiguity is how `a & union b` reported `b`'s
                // column order while the SQL emitted `a`'s.
                let (arg, subject) = (self.fresh_row(), self.fresh_row());
                self.pending.push((
                    Cons::Set {
                        left: arg.clone(),
                        right: subject.clone(),
                    },
                    sp,
                ));
                fun(query(arg), fun(query(subject.clone()), query(subject)))
            }
            // `Prefix`/`Suffix` are not projections, so their signatures come
            // from the prelude's annotations rather than from here: a
            // `__prefix`/`__suffix` use without one is rejected before this
            // point. They fall to the same catch-all as the other
            // non-projection primitives.
            Prefix | Suffix => {
                let (k, r) = (self.fresh(), self.fresh_row());
                let label = Ty::Con(
                    if matches!(contract, Prefix) {
                        "labelPrefix"
                    } else {
                        "labelSuffix"
                    },
                    vec![k.clone()],
                );
                fun(
                    Ty::Con("keyLabel", vec![k]),
                    fun(
                        query(r.clone()),
                        query(Ty::MapKey(Box::new(label), Box::new(r))),
                    ),
                )
            }
        }
    }

    // ── deferred constraints ───────────────────────────────────────────────

    /// Solve pending constraints until no more progress; unsolved ones stay
    /// pending (and become part of the enclosing definition's scheme).
    pub(crate) fn solve(&mut self) -> R<()> {
        self.solve_rows(None)
    }

    fn solve_rows(&mut self, definition: Option<&Ty>) -> R<()> {
        loop {
            let mut progress = false;
            let mut keep = Vec::new();
            // A column requirement is the *cheapest* source of type
            // information: once the subject has closed its row, solving it
            // binds a value variable the later overloads and coercions need
            // (`.score + 1` on a `maybe float` column must see the column type
            // before `+` commits to `int`). Requirements are independent of
            // one another, so putting them first cannot change an answer; it
            // only makes the same answer reachable in fewer passes.
            self.pending.sort_by_key(|(c, _)| match c {
                Cons::Field { .. } => 0,
                _ => 1,
            });
            // The pass takes the list, but hands it to `step` as a *view*:
            // an overload has to see the column requirements it should wait
            // for (`.<user_id == .>name` must not commit to `int` before
            // `name` is known), and a list moved into a local is otherwise
            // invisible to every step in the pass.
            let current = std::mem::take(&mut self.pending);
            // The overload steps ask "is this value still pinned by a column
            // requirement?" many times per pass. Build the set once instead of
            // scanning the whole list at every overload.
            let awaiting: std::collections::HashSet<u32> = current
                .iter()
                .filter_map(|(c, _)| match c {
                    Cons::Field { value, .. } => match self.resolve(value) {
                        Ty::Var(v) => Some(v),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            for (c, sp) in &current {
                match self.step(c, *sp, definition, &awaiting) {
                    Ok(true) => progress = true,
                    Ok(false) => keep.push((c.clone(), *sp)),
                    Err(msg) => {
                        // Completion probes are checked against a partially
                        // typed expression. Another field in the same join
                        // predicate may still be an unfinished name; keep the
                        // probe row so completion can report the side under
                        // the cursor instead of failing on that sibling.
                        if self.probe.is_some()
                            && msg.kind == crate::workspace::DiagKind::UnknownColumn
                        {
                            progress = true;
                            continue;
                        }
                        self.pending = keep;
                        // A constraint may know where the problem really is —
                        // `Cons::ExprRow` locates the field's own
                        // expression — and that beats the constraint's span, which
                        // names the stage.
                        return Err(TyErr {
                            nested_phase: msg.nested_phase,
                            span: msg.at.unwrap_or(*sp),
                            kind: msg.kind,
                            msg: msg.message,
                            suggestions: self.suggested.take().into_iter().collect(),
                        });
                    }
                }
            }
            // A `step` may append (an instantiated scheme brings its own
            // constraints); the append is why the loop still drains them, and
            // why termination has to be re-examined if a future step does.
            keep.append(&mut self.pending);
            self.pending = keep;
            if !progress {
                return Ok(());
            }
        }
    }

    /// `Ok(true)` when solved, `Ok(false)` when it must wait.
    fn step(
        &mut self,
        c: &Cons,
        sp: Span,
        definition: Option<&Ty>,
        awaiting: &std::collections::HashSet<u32>,
    ) -> Result<bool, Fail> {
        match c {
            Cons::Overload { .. } => self.step_overload(c, sp, awaiting),
            Cons::Filter { .. } => self.step_filter(c, sp),
            Cons::Field { .. } => self.step_field(c, sp),
            Cons::NonEmpty(r) => {
                let (fs, tail) = self.flatten(r);
                if !fs.is_empty() {
                    Ok(true)
                } else if tail == Ty::Empty {
                    Err(Fail::from("a projection needs at least one field"))
                } else {
                    Ok(false)
                }
            }
            Cons::ExprRow { .. } => self.step_expr_row(c, sp, definition),
            Cons::JoinOn { .. } => self.step_join_on(c, sp),
            Cons::Set { .. } => self.step_set(c, sp),
            Cons::Lit { .. } => self.step_lit(c, sp),
            Cons::Ascribe { .. } => self.step_ascribe(c, sp),
            Cons::Omit { .. } => self.step_omit(c, sp),
            Cons::Present { .. } => self.step_present(c, sp),
            Cons::JoinOut { .. } => self.step_join_out(c, sp),
        }
    }

    fn step_overload(
        &mut self,
        c: &Cons,
        sp: Span,
        awaiting: &std::collections::HashSet<u32>,
    ) -> Result<bool, Fail> {
        let Cons::Overload {
            name,
            module,
            cands,
            target,
            origin,
        } = c
        else {
            unreachable!("dispatched on Cons::Overload")
        };
        // A target whose value variables are still pinned by an open column
        // requirement is not ready: `.<user_id == .>name` must see `name` is a
        // `string` before `==` chooses `int`. Solving the requirement is what
        // supplies it, and the requirement is kept while its row is open, so
        // waiting here lets the join's rows close first.
        let fits = self.fitting(*module, cands, target);
        // When more than one candidate still fits and a column requirement is
        // about to pin one of the target's value types, wait: `.<user_id ==
        // .>name` must see that `name` is a `string` before `==` chooses `int`.
        // A single fit is not ambiguous — `asc` has one candidate and defers
        // only to a row that may never close, which would leave an overload
        // hole where the program is well typed.
        if fits.len() > 1 && self.awaits_field(target, awaiting) {
            return Ok(false);
        }
        // While the *result* is still unknown, which form is wanted depends on
        // the context: `just "x"` is the value form in `v : maybe string = …`
        // and the row form inside `(.email == just "x")`, where the comparison
        // expects `expr ?g ?r (maybe string)`. Waiting lets the context decide; a
        // definition that never pins the result is finalized by `prefer`.
        if self.result_is_open(target) && self.results_disagree(*module, &fits) {
            return Ok(false);
        }
        // Several candidates can fit while an argument is still open; rank
        // them by the shape they expect rather than by declaration order.
        let fits = self.prefer(*module, &fits, target, true);
        match fits.as_slice() {
            [] => Err(self.no_overload_at(*module, name, cands, target, sp)),
            [i] => {
                self.choose(*module, *i, target, origin, name, sp)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Commit to candidate `i` of an overload constraint: instantiate its
    /// scheme, unify it with the target, and record the choice for
    /// elaboration.
    fn choose(
        &mut self,
        module: usize,
        i: usize,
        target: &Ty,
        origin: &Origin,
        name: &str,
        sp: Span,
    ) -> U {
        let s = self.cand_scheme(module, i);
        if s.failed {
            return Err(self.failed_use(module, i));
        }
        let (t, instance) = self.instantiate(&s, sp, None)?;
        self.unify(&t, target)?;
        let Origin::Site(site) = *origin else {
            return Err(Fail::from(format!(
                "internal error: unresolved hole of `{}`",
                op_name(name)
            )));
        };
        let (use_site, k) = decode(site);
        let key = *self.active.last().expect("solving inside a definition");
        self.record(key, use_site, k, Choice::Def(module, i), instance);
        Ok(())
    }

    /// Do the surviving candidates answer with different kinds of result — a
    /// row-indexed expression on one side, a plain value on the other?
    ///
    /// That is the value/row twin pair, and while the context has not said
    /// which it wants, choosing is a guess: `just "x"` is a value on its own
    /// and a row expression inside `(.email == just "x")`.
    /// Whether the candidates that fit disagree about the result being a row
    /// expression or a plain value.
    ///
    /// When they do, the *context* decides which form is wanted (`just "x"` is
    /// the value form in `v : maybe string = …` and the row form inside
    /// `(.email == just "x")`), so the constraint waits. Ranking the candidates
    /// here instead — which an earlier version did, to stop a value twin from
    /// deferring a decision — cost enough to show up in the scaling test
    /// (`perf::the_pipeline_is_not_exponential`), and it was solving the wrong
    /// problem: the window-spec case it was written for turned out to be a
    /// sort-key confusion in `winspec`, fixed where it belongs.
    fn results_disagree(&mut self, module: usize, fits: &[usize]) -> bool {
        let mut expr = false;
        let mut value = false;
        for &i in fits {
            let s = self.cand_scheme(module, i);
            let mut t = s.ty.clone();
            loop {
                match self.resolve(&t) {
                    Ty::Fun(_, r) => t = (*r).clone(),
                    tail => {
                        if matches!(tail, Ty::Con("expr", _)) {
                            expr = true;
                        } else {
                            value = true;
                        }
                        break;
                    }
                }
            }
        }
        expr && value
    }

    /// Is the tail of this arrow spine still a variable?
    fn result_is_open(&self, t: &Ty) -> bool {
        let mut t = self.resolve(t);
        loop {
            match t {
                Ty::Fun(_, r) => t = self.resolve(&r),
                Ty::Var(_) => return true,
                _ => return false,
            }
        }
    }

    /// A column read: the row must carry `label`, with the read's value type.
    ///
    /// The requirement waits while the row is open, because the subject may
    /// still bind it (and the extra fields are what decide the column order).
    /// Once the row is closed, a missing label is the column error — at the
    /// field's own span, which is where the reader edits.
    fn step_field(&mut self, c: &Cons, sp: Span) -> Result<bool, Fail> {
        let Cons::Field {
            label,
            value,
            row,
            owner,
        } = c
        else {
            unreachable!("dispatched on Cons::Field")
        };
        // `??r` is a different row at each use, so a column read cannot pin it:
        // the argument would have to promise a column of every row the
        // parameter is used at. Say that rather than "no column" over an empty
        // row the reader never wrote.
        if let Ty::Poly(_, name, _) = self.resolve(row) {
            return Err(Fail::kinded(
                crate::workspace::DiagKind::TypeMismatch,
                format!(
                    "`??{name}` is a row-polymorphic parameter: each use gets its own row, so a \
                     column read cannot bind it. Use `?{name}` where one row is meant"
                ),
            ));
        }
        // A plain column against the two-row shape of a join predicate names
        // no side. The requirement cannot be met by either input, and the
        // spelling is the mistake, so say that rather than "no column".
        if matches!(self.resolve(row), Ty::Con("join", _)) {
            return Err(Fail::kinded(
                crate::workspace::DiagKind::JoinSide,
                rules::needs_side(label),
            ));
        }
        let (fields, _) = self.flatten(row);
        if let Some((_, ty)) = fields.iter().find(|(name, _)| name == label) {
            // The column is the actual type and the use is the expected one, so
            // the wording (and the fix `nullable_fix` builds from it) reads the
            // same way it did when the row equation did this work.
            if let Err(m) = self.unify(ty, value) {
                self.suggested = crate::check::ty::nullable_fix(&m.message, sp)
                    .into_iter()
                    .next();
                let prefix = match owner {
                    Some(owner) => format!("field `{owner}`: field `{label}`: "),
                    None => format!("field `{label}`: "),
                };
                return Err(m.prefixed(&prefix).located(Some(sp)));
            }
            return Ok(true);
        }
        if self.row_open(row) {
            return Ok(false);
        }
        let mut fail = missing(label, &fields);
        if let Some(note) = self.parameter_row_note(row) {
            fail.message.push_str(&note);
        }
        Err(fail)
    }

    /// The advice a missing-column error gets when the row is the one a bare
    /// lambda parameter was pinned to.
    ///
    /// A parameter's first expression use fixes its row, so a second use at
    /// another row (usually after a `select`) fails somewhere else entirely:
    /// the parameter's row and the stage's row have already been made equal, so
    /// the column the reader just wrote is reported missing from the *old* row.
    /// The fix is the annotation the source does not show, and naming the
    /// parameter turns an unreadable column error into one edit.
    pub(crate) fn parameter_row_note(&self, row: &Ty) -> Option<String> {
        let here = self.resolve(row);
        let (name, _) = self
            .param_rows
            .iter()
            .find(|(_, pinned)| self.resolve(pinned) == here)?;
        Some(format!(
            " If `{name}` is the lambda parameter reused here, its row was fixed by its first use; \
             annotate it — `({name} : t)` makes it a value, so each use lifts it over its own row, \
             or `({name} : expr ?g ??r t)` gives it a row per use"
        ))
    }

    /// The note a signature/body mismatch gets when the signature gives a
    /// *parameter* a per-use index and the body's lambda leaves that parameter
    /// bare.
    ///
    /// The two declarations are about different things: the signature says the
    /// parameter is fresh at each mention, while a bare parameter is one variable
    /// that its *first* use fixes. The mismatch then surfaces as the argument
    /// rule on the whole lambda, so name the annotation that joins them.
    fn rank_two_body_hint(&self, sig: &Ty, body: &ast::Expr) -> Option<String> {
        let ast::ExprKind::Lambda(param, _) = &body.kind else {
            return None;
        };
        if param.ty.is_some() {
            return None;
        }
        let mut t = self.resolve(sig);
        while let Ty::Fun(p, r) = t {
            if let Some((n, kind)) = self.first_poly_in(&p) {
                let (index, annotation) = match kind {
                    Kind::Phase => ("phase", "expr ??g ?r t"),
                    _ => ("row", "expr ?g ??r t"),
                };
                return Some(format!(
                    " The signature's `??{n}` gives `{}` a different {index} at each use, but it \
                     is a bare parameter here, and a bare parameter's first use fixes it to one \
                     {index}; write the same annotation on the lambda parameter — \
                     `({} : {annotation})` — so each mention gets its own.",
                    param.name, param.name
                ));
            }
            t = self.resolve(&r);
        }
        None
    }

    /// The first `??` marker inside a type, for `rank_two_body_hint`.
    fn first_poly_in(&self, t: &Ty) -> Option<(String, Kind)> {
        match self.resolve(t) {
            Ty::Poly(_, n, k) => Some((n, k)),
            Ty::Con(_, args) => args.iter().find_map(|a| self.first_poly_in(a)),
            Ty::Fun(a, b) => self.first_poly_in(&a).or_else(|| self.first_poly_in(&b)),
            Ty::Row(fs, tail) => fs
                .iter()
                .find_map(|(_, v)| self.first_poly_in(v))
                .or_else(|| self.first_poly_in(&tail)),
            Ty::MapKey(k, r) => self.first_poly_in(&k).or_else(|| self.first_poly_in(&r)),
            Ty::Stuck(_, args) => args.iter().find_map(|a| self.first_poly_in(a)),
            _ => None,
        }
    }

    fn step_filter(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::Filter { pred, row } = c else {
            unreachable!("dispatched on Cons::Filter")
        };
        match self.resolve(pred) {
            Ty::Var(_) => Ok(false),
            Ty::Con("bool", _) => Ok(true),
            Ty::Con("expr", a) => {
                let (p, r, v) = (a[0].clone(), a[1].clone(), a[2].clone());
                if is_join(&self.resolve(&r)) {
                    return Err(Fail::from(rules::JOIN_ONLY));
                }
                self.place(Place::Where, &p)?;
                if self.row_open(row) {
                    return Ok(false);
                }
                self.unify(row, &r)?;
                // `bool` or `maybe bool`. SQL's `WHERE` already drops a NULL
                // predicate, so a three-valued condition is exactly what this
                // stage means; requiring `bool` forced every filter over a
                // nullable column — or over an aggregate, which is `maybe` —
                // to spell a `coalesce` sentinel, and the sentinel changes
                // which rows survive (`SUM` NULL vs `COALESCE(SUM, 0)`).
                let v = self.resolve(&v);
                match &v {
                    // The predicate's own type is still open — the row it reads
                    // may not have closed yet (`where .ok` over a column the
                    // annotation declares `maybe bool`). Defaulting it to
                    // `bool` here would then contradict that column, so wait.
                    Ty::Var(_) => return Ok(false),
                    Ty::Con("bool", _) => {}
                    Ty::Con("maybe", a) if matches!(self.resolve(&a[0]), Ty::Con("bool", _)) => {}
                    _ => {
                        return Err(Fail::from(format!(
                            "`where` needs a bool or maybe bool condition, found {}",
                            self.show(&v)
                        )))
                    }
                }
                Ok(true)
            }
            o => Err(Fail::from(format!(
                "`where` needs a bool condition, found {}",
                self.show(&o)
            ))),
        }
    }

    /// Is the phase variable still visible to a caller of this definition?
    fn in_parameter(&self, v: u32, ty: &Ty) -> bool {
        let mut ty = self.resolve(ty);
        while let Ty::Fun(arg, rest) = ty {
            if self.occurs(v, &arg) {
                return true;
            }
            ty = self.resolve(&rest);
        }
        false
    }

    fn step_expr_row(
        &mut self,
        c: &Cons,
        record_span: Span,
        definition: Option<&Ty>,
    ) -> Result<bool, Fail> {
        let Cons::ExprRow {
            fields,
            input,
            output,
            grade,
        } = c
        else {
            unreachable!("dispatched on Cons::ExprRow")
        };
        let grade = self.resolve(grade);
        let expected = phase_of(&grade);
        let mut joined = Phase::Const;
        let mut unknown = Vec::new();
        let mut wait_for_defaults = false;
        let mut complete = true;
        let (fs, tail) = self.flatten(fields);
        match tail {
            Ty::Empty => {}
            Ty::Var(_) | Ty::Rigid(..) if fs.is_empty() => return Ok(false),
            _ => {
                let msg = format!(
                    "expected a record of column expressions, found {}",
                    self.show(fields)
                );
                return Err(Fail::from(msg));
            }
        }

        // A field that is still a bare variable is a *stage field*: the record's
        // value will be an expression, and the only thing the position says is
        // that it is read over this stage's input row. A use site can resolve the
        // variable later (`q & select { v = p }` then `h .name`), so the check
        // waits while `definition` is `None`. At the definition's own final solve
        // there is nothing left to wait for, and leaving the field a variable is
        // what made
        //
        //     n = p => q => q & select { v = p }
        //
        // print as `?a -> query ?b -> query ?c`: the whole stage, row and value
        // alike, disappeared from the definition's type. Binding it here to the
        // expression the position requires keeps `query { v = ?a }` in the type
        // and leaves the use site exactly as it was.
        if fs
            .iter()
            .any(|(_, t)| matches!(self.resolve(t), Ty::Var(_)))
        {
            if definition.is_none() {
                return Ok(false);
            }
            for (_, t) in &fs {
                if let Ty::Var(v) = self.resolve(t) {
                    let value = self.fresh();
                    self.unify(&Ty::Var(v), &expr(grade.clone(), input.clone(), value))?;
                }
            }
        }
        let mut out = Vec::new();
        for (l, t) in fs {
            match self.resolve(&t) {
                // A scalar is a constant expression, and so is a list: a
                // `select { xs = [1, 2] }` field is a value, not a nullary
                // function, and the lowering spells it as an array literal.
                Ty::Con(s, sa) if sa.is_empty() && SCALARS.contains(&s) => out.push((l, t)),
                Ty::Con("list", _) => out.push((l, t)),
                Ty::Con("expr", a) => {
                    let (p, r, v) = (a[0].clone(), a[1].clone(), a[2].clone());
                    // A projection's field is a `select`/`agg` field, so a
                    // side-qualified name is the join-predicate mistake.
                    if is_join(&self.resolve(&r)) {
                        return Err(Fail::kinded(
                            crate::workspace::DiagKind::JoinSide,
                            format!("field `{l}`: {}", rules::JOIN_ONLY),
                        ));
                    }
                    let field = self.resolve(&p);
                    // A column reference is usable at col or win. Choose col
                    // only when no caller can still determine that variable.
                    // In `x => observe { n = x + .a }`, the grade of `x`
                    // reaches the field: a window argument must give win.
                    let column = matches!(&field, Ty::Var(v) if self.vars[*v as usize].row_or_win);
                    let shared = column
                        && matches!(&field, Ty::Var(v) if definition.is_some_and(|ty| self.in_parameter(*v, ty)));
                    let found = if column {
                        Some(Phase::Col)
                    } else {
                        phase_of(&field)
                    };
                    if let Some(ph) = found {
                        if let Some(limit) = expected.filter(|limit| !ph.is_below(*limit)) {
                            let msg = rules::field_phase_mismatch(ph, limit);
                            return Err(placement(format!("field `{l}` {msg}"))
                                .located(self.field_span(record_span, &l)));
                        }
                        if column && definition.is_none() && matches!(grade, Ty::Var(_)) {
                            wait_for_defaults = true;
                        }
                        if shared && matches!(grade, Ty::Var(_)) {
                            if !unknown.contains(&field) {
                                unknown.push(field.clone());
                            }
                        } else {
                            joined = rules::mix(joined, ph).map_err(placement)?;
                            if column && phase_of(&grade) == Some(Phase::Col) {
                                self.unify(&p, &grade)?;
                            }
                        }
                    } else if !unknown.contains(&field) {
                        unknown.push(field);
                    }
                    // The value row can already be checked, even when comparing
                    // the expression's column requirements must wait for input.
                    if self.row_open(input)
                        && (definition.is_none() || !matches!(self.flatten(input).1, Ty::Var(_)))
                    {
                        out.push((l, v));
                        complete = false;
                        continue;
                    }
                    if let Err(m) = self.unify(input, &r) {
                        // A nullable mismatch names the whole value, and the
                        // field's own span is what a rewrite must touch — so
                        // the suggestion is built here, where the message and
                        // that span meet.
                        if let Some(field) = self
                            .field_spans
                            .get(&(record_span.start, record_span.end))
                            .and_then(|fs| fs.iter().find(|(n, _)| *n == l))
                            .map(|(_, sp)| *sp)
                        {
                            // The value to rewrite is the `maybe` inside the
                            // field, not the field: `upper .s` is a `string`,
                            // `.s` is the `maybe string` the position refused.
                            // The message names the value's column: the outer
                            // prefix is the projection's field, the inner one
                            // is the column the record literal wrote.
                            let column = m
                                .message
                                .match_indices("field `")
                                .filter_map(|(i, _)| {
                                    let tail = &m.message[i + 7..];
                                    tail.find('`').map(|j| (&tail[..j], i))
                                })
                                .last()
                                .map(|(n, _)| n.to_string())
                                .unwrap_or_else(|| l.clone());
                            let inner = self
                                .field_uses
                                .iter()
                                .filter(|(n, sp)| {
                                    *n == column && sp.start >= field.start && sp.end <= field.end
                                })
                                .map(|(_, sp)| *sp)
                                .min_by_key(|sp| sp.end - sp.start)
                                .unwrap_or(field);
                            self.suggested = crate::check::ty::nullable_fix(&m.message, inner)
                                .into_iter()
                                .next();
                        }
                        // The message may already name a field, and it stays: the
                        // language server reads the *innermost* name to decide what
                        // to wrap (`nullable_wrap` takes the last `field `…`` in
                        // the message), so `field `x`: field `s`: …` is a contract
                        // between the two crates and not just a chain of labels.
                        // It does read as two problems, which is worth fixing — but
                        // only together with the LSP rule, not before it.
                        let located = self.field_span(record_span, l.as_str());
                        return Err(m.prefixed(&format!("field `{l}`: ")).located(located));
                    }
                    out.push((l, v));
                }
                o => {
                    let msg = format!(
                        "field `{l}` must be a column expression or constant, found {}",
                        self.show(&o)
                    );
                    return Err(Fail::from(msg));
                }
            }
        }
        self.unify(&row_or_tail(out, Ty::Empty), output)?;
        // Concrete fields determine the least admissible grade. An index in
        // an annotation is an expectation: smaller field grades lift to it.
        if wait_for_defaults {
            return Ok(false);
        }
        // Neither col nor win can raise a join already at win.
        if joined == Phase::Win {
            unknown.retain(|t| !matches!(t, Ty::Var(v) if self.vars[*v as usize].row_or_win));
        }
        match &grade {
            Ty::Var(_) if unknown.is_empty() => self.unify(&grade, &con(joined.name()))?,
            Ty::Var(_)
                if unknown.len() == 1
                    && (joined == Phase::Const
                        || (joined == Phase::Col
                            && matches!(unknown[0], Ty::Var(v) if self.vars[v as usize].row_or_win))) =>
            {
                self.unify(&grade, &unknown[0])?
            }
            Ty::Var(_) => complete = false,
            Ty::Rigid(..) if joined != Phase::Const => {
                return Err(Fail::from(format!(
                    "a field of phase {} cannot be lifted to arbitrary {}",
                    joined.name(),
                    self.show(&grade)
                )))
            }
            _ => {
                for phase in unknown {
                    self.unify(&phase, &grade)?;
                }
            }
        }
        Ok(complete)
    }

    fn step_join_on(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::JoinOn { pred, left, right } = c else {
            unreachable!("dispatched on Cons::JoinOn")
        };
        let (p, r, v) = match self.resolve(pred) {
            Ty::Var(_) => return Ok(false),
            Ty::Con("bool", _) => return Ok(true),
            Ty::Con("expr", a) => (a[0].clone(), a[1].clone(), a[2].clone()),
            o => {
                return Err(Fail::kinded(
                    crate::workspace::DiagKind::NotACondition,
                    format!(
                        "a join predicate must be a bool expression, found {}",
                        self.show(&o)
                    ),
                ))
            }
        };
        self.place(Place::JoinOn, &p)?;
        match self.resolve(&r) {
            Ty::Con("join", sides) => {
                if [left, right].iter().any(|t| self.row_open(t)) {
                    return Ok(false);
                }
                let (sl, sr) = (sides[0].clone(), sides[1].clone());
                self.unify(left, &sl)
                    .map_err(|m| format!("left join input: {m}"))?;
                self.unify(right, &sr)
                    .map_err(|m| format!("right join input: {m}"))?;
            }
            Ty::Var(_) => self.unify(&r, &join(left.clone(), right.clone()))?,
            o => {
                let (fs, _) = self.flatten(&o);
                let n = fs.first().map_or("x", |(k, _)| k.as_str());
                return Err(Fail::from(rules::needs_side(n)));
            }
        }
        // A join predicate is a condition, so a `maybe bool` is as valid as a
        // `bool` — and it is the *only* way to join on a nullable key.
        //
        // SQL's own rule is that `NULL = anything` never matches, which is
        // exactly what a join on a nullable key wants: the unmatched rows stay
        // unmatched. The ordinary expression `==` still requires two non-null
        // operands, because there a NULL result silently drops a row from a
        // `where`; a join predicate is a different position with a different
        // meaning, so it is the position that changes rather than the operator.
        //
        // Before this, a three-table left join whose second key had gone nullable
        // could not be written at all: the natural spelling was refused, and the
        // only suggestion was `?? 0`, which emits `COALESCE(key, 0)` and matches
        // a NULL-extended row to a real row whose key is 0 — a wrong answer that
        // looks right.
        let is_bool = self.unify(&v, &con("bool")).is_ok();
        if !is_bool {
            let maybe_bool = maybe(con("bool"));
            self.unify(&v, &maybe_bool).map_err(|_| {
                Fail::kinded(
                    crate::workspace::DiagKind::NotACondition,
                    format!("a join predicate must be bool, found {}", self.show(&v)),
                )
            })?;
        }
        Ok(true)
    }

    /// A set operation's two operands must have the same columns — by **name**, not
    /// by position — and the answer keeps the **left** operand's order.
    ///
    /// Aligning by name is what makes `{ id, name }` and `{ name, id }` the same row
    /// written differently, which they are: a set operation is about which rows
    /// appear, and a row's columns are named. Requiring the same order made the user
    /// write a `select` on one branch purely to reorder, which says nothing about the
    /// query.
    ///
    /// The *left* operand is the one written first in the source — `a & union b` — so
    /// the answer is `a`'s order. That is what the lowering already emits (it takes
    /// the piped argument as the left input) and what the arena already answers with;
    /// this makes the type agree with both.
    ///
    /// Each column still has to have the same type on both sides, which is the part
    /// that is about meaning rather than arrangement.
    fn step_set(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::Set { left, right } = c else {
            unreachable!("dispatched on Cons::Set")
        };
        if self.row_open(left) || self.row_open(right) {
            // The shapes are not known yet; `solve` re-runs this once they are.
            return Ok(false);
        }
        let (lf, _) = self.flatten(left);
        let (rf, _) = self.flatten(right);
        let mut left_names: Vec<&str> = lf.iter().map(|(n, _)| n.as_str()).collect();
        let mut right_names: Vec<&str> = rf.iter().map(|(n, _)| n.as_str()).collect();
        left_names.sort_unstable();
        right_names.sort_unstable();
        if left_names != right_names {
            return Err(Fail::from(format!(
                "set-operation inputs must have the same columns: left has [{}], right has                  [{}]",
                lf.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "),
                rf.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
            )));
        }
        // Each name's type must agree. Matched by name, so the two orders do not have
        // to line up.
        for (name, lty) in &lf {
            let Some((_, rty)) = rf.iter().find(|(n, _)| n == name) else {
                unreachable!("the name sets are equal")
            };
            self.unify(lty, rty)
                .map_err(|m| format!("set-operation column `{name}`: {m}"))?;
        }
        Ok(true)
    }

    fn step_lit(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::Lit { lit, target } = c else {
            unreachable!("dispatched on Cons::Lit")
        };
        match self.resolve(target) {
            Ty::Var(_) => Ok(false),
            _ => self.lift(lit, target).map(|_| true),
        }
    }

    /// `(e : ty)` holds once `e`'s row is known.
    ///
    /// Waiting is the whole point: `(.a : int)` is `expr ?g ?r ?a` against `int`, and
    /// `?r` is pinned by the stage the ascription sits in. A row that is still open
    /// means the enclosing stage has not been resolved yet, so this is retried
    /// rather than reported.
    fn step_ascribe(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::Ascribe { inner, want } = c else {
            unreachable!("dispatched on Cons::Ascribe")
        };
        // An expression's type is `expr ?ghase ?row ?a`, and the annotation is
        // about `?a` — the value's type. The row and the phase are properties of
        // *where the expression was written*, not of what the ascription says, so
        // they are not part of the check: `(.a : int)` constrains the column's
        // type, and the stage still decides the row.
        //
        // This is what makes the check happen at all. Unifying the whole
        // `expr …` against `int` compares a row against a scalar, which either
        // fails on a well-typed program or — worse — waits forever for a row that
        // the ascription itself is not asking about.
        let subject = match self.resolve(inner) {
            Ty::Con("expr", args) if args.len() == 3 => args[2].clone(),
            other => other,
        };
        self.unify(&subject, want).map(|_| true)
    }

    /// `omit "k"` *is* this equation, and the equation is the stage's own:
    /// `output` is `removeKey ?k input`, so it reduces exactly when the column
    /// is there. The rule belongs to `omit`'s definition and is instantiated
    /// per use, so the label arrives as the signature's `k` bound to the
    /// literal's `Sym` — never recovered from a composed result row.
    ///
    /// The reducer is what tells "not yet" from "not there", which is the
    /// difference between waiting for the row to close and reporting a missing
    /// column. Only this stage reports it, because only this stage owns it.
    fn step_omit(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::Omit { label, output, .. } = c else {
            unreachable!("dispatched on Cons::Omit")
        };
        // The label is a `symbol ?k` until the use site binds it to a literal.
        if !matches!(self.resolve(label), Ty::Sym(_)) {
            return Ok(false);
        }
        match reduce_row(self, output) {
            RowOutcome::Failed { error, .. } => Err(error.message()),
            RowOutcome::Open(..) => Ok(false),
            RowOutcome::Closed(fs) => {
                // A row with no columns is a relation SQL cannot write: there is
                // no zero-column `SELECT`. `omit` is the one stage that can reach
                // it (`select` refuses an empty record for the same reason), and
                // the answer is a diagnostic here rather than invalid SQL later.
                if fs.is_empty() {
                    return Err(Fail::kinded(
                        crate::workspace::DiagKind::TypeMismatch,
                        "`omit` would leave the query with no columns, and SQL has no \
                         zero-column `SELECT`; drop the last column by projecting a \
                         different row instead of removing it",
                    ));
                }
                Ok(true)
            }
        }
    }

    /// `requirePresent .k` *is* this equation: `output` is `present ?k input`,
    /// so it reduces exactly when the column is there and nullable. The rule
    /// belongs to `requirePresent`'s definition and is instantiated per use, so
    /// the label arrives as the signature's `k` bound to the field the reader
    /// wrote — never recovered from a composed result row.
    ///
    /// The reducer is what tells "not yet" from "not refineable", which is the
    /// difference between waiting for the row to close and reporting a column
    /// that is missing or already non-null. Only this stage reports those,
    /// because only this stage owns them.
    fn step_present(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::Present { label, output, .. } = c else {
            unreachable!("dispatched on Cons::Present")
        };
        // The label is a `columnLabel ?k` variable until the use site binds it.
        if !matches!(self.resolve(label), Ty::Sym(_)) {
            return Ok(false);
        }
        match reduce_row(self, output) {
            RowOutcome::Failed { error, .. } => Err(error.message()),
            RowOutcome::Open(..) => Ok(false),
            RowOutcome::Closed(_) => Ok(true),
        }
    }

    fn step_join_out(&mut self, c: &Cons, _sp: Span) -> Result<bool, Fail> {
        let Cons::JoinOut {
            left,
            right,
            out,
            nullable,
        } = c
        else {
            unreachable!("dispatched on Cons::JoinOut")
        };
        let (lf, lt) = self.flatten(left);
        let (rf, rt) = self.flatten(right);
        if !matches!(lt, Ty::Empty) || !matches!(rt, Ty::Empty) {
            // Wait for both inputs; with a rigid tail the output
            // columns are not statically known.
            return Ok(false);
        }
        // The far side of an outer join may be missing: its columns
        // become `maybe` (once; `maybe (maybe a)` is `maybe a`). That
        // needs to know which already are: wait for a column whose
        // type may still turn out to be a `maybe`.
        let open = |t: &Ty| match self.resolve(t) {
            Ty::Var(v) => !self.vars[v as usize].nonnull,
            _ => false,
        };
        if (nullable.0 && lf.iter().any(|(_, t)| open(t)))
            || (nullable.1 && rf.iter().any(|(_, t)| open(t)))
        {
            return Ok(false);
        }
        // A name both inputs have is renamed, not dropped: the merged row keeps
        // the left value under its own name and the right one under
        // `right_<name>` (`rules::join_columns`). Nothing is lost and nothing is
        // silently shadowed, so there is nothing to warn about — the previous
        // version warned and dropped, which told a reader about the loss without
        // preventing it.
        let wrap = |this: &Self, on: bool, (k, t): (String, Ty)| match this.resolve(&t) {
            Ty::Con("maybe", _) => (k, t),
            _ if on => (k, maybe(t)),
            _ => (k, t),
        };
        let lf: Vec<_> = lf.into_iter().map(|c| wrap(self, nullable.0, c)).collect();
        let rf: Vec<_> = rf.into_iter().map(|c| wrap(self, nullable.1, c)).collect();
        let actual = row(rules::join_columns(&lf, &rf), Ty::Empty);
        // An annotated join exposes a row former in its result type: the prelude
        // writes `joinOverlay ?r ?s` (a join renames colliding names) and an
        // alias of an older `merge` wrapper still says `merge ?r ?s`. Bind those
        // row operands from the actual inputs before comparing the computed
        // output, so fields discovered by the predicate (`.<id`) cannot leave the
        // public term open. The operands are read out of the neutral term,
        // because that is what an unreduced former is.
        let merge_parts = |t: &Ty| -> Option<(crate::check::ty::RowOp, Ty, Ty)> {
            match t {
                Ty::Stuck(
                    op @ (crate::check::ty::RowOp::Merge | crate::check::ty::RowOp::JoinOverlay),
                    args,
                ) if args.len() == 2 => Some((*op, args[0].clone(), args[1].clone())),
                _ => None,
            }
        };
        let public_merge = merge_parts(&self.resolve(out)).is_some();
        // The public row former's operands are the two inputs: bind them before
        // the output is computed, so a predicate that discovered `.x` cannot
        // leave the public term open. Which former it is decides the collision
        // rule below; both `merge` and `joinOverlay` need their sides concrete.
        if let Some((_, al, ar)) = merge_parts(&self.resolve(out)) {
            let bind_input = |this: &mut Self, input: &Ty, schema: &Ty| {
                match this.resolve(schema) {
                    // Outer-join signatures wrap the missing side in
                    // `mapValue`; the join input itself still has the
                    // unwrapped row.
                    Ty::Stuck(crate::check::ty::RowOp::MapValue, args) if args.len() == 2 => {
                        this.unify(input, &args[1])
                    }
                    _ => this.unify(input, schema),
                }
            };
            bind_input(self, left, &al)?;
            bind_input(self, right, &ar)?;
        }
        if public_merge {
            // Reduce the public row former after its operands have been tied to
            // the concrete inputs, so later projections do not see an open term.
            // Which former it is decides the collision rule: `merge` keeps the
            // right value, `joinOverlay` keeps both columns and renames the
            // right one. Reading the operator is what makes the join's row and
            // its SQL agree — the previous version always applied `merge`'s rule,
            // which is how `join` could promise one row and emit another.
            let Some((op, al, ar)) = merge_parts(&self.resolve(out)) else {
                unreachable!("join output changed while resolving its row former");
            };
            let (alf, alt) = self.flatten(&al);
            let (arf, art) = self.flatten(&ar);
            let al = row_or_tail(alf, alt);
            let ar = row_or_tail(arf, art);
            let public_row = match op {
                crate::check::ty::RowOp::Merge => reduce_merge(&al, &ar),
                _ => reduce_overlay(&al, &ar),
            };
            if let Some(public_row) = public_row {
                self.unify(&public_row, out)?;
            }
        } else {
            self.unify(&actual, out)?;
        }
        Ok(true)
    }

    /// Phase rules for a `where` condition, join predicate, or key: row (or
    /// constant). An open phase becomes `row`.
    pub(crate) fn place(&mut self, at: Place, p: &Ty) -> U {
        match phase_of(&self.resolve(p)) {
            Some(ph) => rules::place(at, ph).map_err(placement),
            None => self.unify(p, &con("col")),
        }
    }
}

/// The diagnostic for a type name the language does not have.
fn unknown_type_name(name: &str) -> String {
    const KNOWN: &[&str] = &[
        "int",
        "float",
        "string",
        "bool",
        "date",
        "timestamp",
        "maybe",
        "list",
        "expr",
        "agg",
        "win",
        "query",
        "row",
        "const",
        "col",
    ];
    let near = KNOWN
        .iter()
        .map(|k| (*k, crate::suggest::edit_distance(name, k)))
        .filter(|(k, d)| *d <= 2 || k.starts_with(name) || name.starts_with(*k))
        .min_by_key(|(_, d)| *d);
    // The hint names the sigil, because that is the one thing a writer of a
    // generic signature has to know and the one thing the old rule got wrong: a
    // bare name is never a variable, so `?a` is how a variable is written.
    match near {
        Some((k, _)) => format!(
            "unknown type `{name}`: did you mean `{k}`? Type names are closed; a type \
             *variable* is written with a `?`, as in `?a`"
        ),
        None => format!(
            "unknown type `{name}`: type names are closed ({}); a type *variable* is \
             written with a `?`, as in `?a`",
            KNOWN.join(", ")
        ),
    }
}
