//! [`Checker`] substitution and unification (including row unification).
//!
//! Split out of the single `check.rs` for readability only: whole items and
//! whole `Checker` methods were moved, and no logic was changed.

use super::*;

/// Equality solves equations; subsumption additionally permits phase weakening.
/// Only arrow parameters reverse the direction. Row and value indices stay invariant.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Relation {
    Equal,
    Subtype,
}

impl<'w> Checker<'w> {
    // ── variables and substitution ─────────────────────────────────────────

    /// Commit a variable's kind through the trail.
    ///
    /// Kind adoption is a mutation like binding: a trial unification that
    /// adopts a kind must be undone by [`Checker::rollback`] just as its
    /// bindings are, or an overload candidate that merely *considered* a row or
    /// phase leaves the variable committed to that kind for the later real
    /// choice. The version bump is part of the change too: the fingerprint used
    /// to cache overload fitting includes it.
    fn set_kind(&mut self, v: u32, kind: Kind) {
        if self.vars[v as usize].kind == kind {
            return;
        }
        self.trail.push((v, self.vars[v as usize].clone()));
        self.vars[v as usize].kind = kind;
        self.vars[v as usize].version = self.vars[v as usize].version.wrapping_add(1);
    }

    pub(crate) fn fresh_with(&mut self, row_or_win: bool, nonnull: bool, kind: Kind) -> u32 {
        self.vars.push(VarInfo {
            bound: None,
            kind,
            row_or_win,
            nonnull,
            version: 0,
        });
        self.vars.len() as u32 - 1
    }

    pub(crate) fn fresh(&mut self) -> Ty {
        Ty::Var(self.fresh_with(false, false, Kind::Type))
    }

    pub(crate) fn fresh_row(&mut self) -> Ty {
        Ty::Var(self.fresh_with(false, false, Kind::Row))
    }

    pub(crate) fn fresh_col_phase(&mut self) -> Ty {
        Ty::Var(self.fresh_with(true, false, Kind::Phase))
    }

    pub(crate) fn resolve(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.vars[v as usize].bound {
                Some(b) => t = b.clone(),
                None => break,
            }
        }
        t
    }

    /// Reduce a type one step: the weak head normal form of the type-level
    /// language.
    ///
    /// A row is a map; `merge`, `joinOverlay`, `mapValue` and `removeKey` are
    /// functions on it. A function applied to a row that has fields computes;
    /// applied to a variable it is stuck, and the term is a `Ty::Stuck` naming
    /// the function and keeping its operands. There is one shape for a neutral
    /// term, whatever the function — not one `Ty` variant per operation.
    ///
    /// This is the single entry point those functions share. Without it each
    /// caller decides for itself whether to try reducing, which is how the same
    /// operation can compute in one place and wait in another.
    ///
    /// It does not loop: each reducer recurses only into its operands, which
    /// strictly shrink, and a variable stops it.
    pub(crate) fn whnf(&mut self, t: &Ty) -> Ty {
        let t = self.resolve(t);
        match &t {
            Ty::MapKey(km, row) => match crate::check::reduce::reduce_mapkey(km, row) {
                Some(reduced) => self.whnf(&reduced),
                None => t.clone(),
            },
            // A neutral term: re-apply the function it names. The application
            // reduces when the operands now allow it, and comes back as the same
            // neutral term when they do not.
            Ty::Stuck(op, args) => match apply_row_op(*op, args.clone()) {
                reduced @ Ty::Stuck(..) => reduced,
                reduced => self.whnf(&reduced),
            },
            _ => t.clone(),
        }
    }

    /// Resolve a variable chain and collapse it to the first non-variable.
    /// Changes are trailed because overload fitting temporarily rolls back
    /// unification, just like ordinary bindings.
    pub(crate) fn resolve_compress(&mut self, t: &Ty) -> Ty {
        let Ty::Var(v) = t else {
            return t.clone();
        };
        let Some(bound) = self.vars[*v as usize].bound.clone() else {
            return Ty::Var(*v);
        };
        let resolved = self.resolve_compress(&bound);
        if resolved != bound {
            self.trail.push((*v, self.vars[*v as usize].clone()));
            self.vars[*v as usize].bound = Some(resolved.clone());
        }
        resolved
    }

    /// A mapper resolved to its concrete form. A label-driven witness
    /// (`labelPrefix (Sym s)`) becomes the `KeyAffix` it stands for once its
    /// label is bound; anything else is returned as it resolves.
    pub(crate) fn resolve_mapper(&self, km: &Ty) -> Ty {
        let km = self.resolve(km);
        // The label lives *inside* the constructor, where `resolve`'s
        // top-level substitution does not reach: `prependSym k` is stored as
        // `labelPrefix α`, and α is bound to `Sym "u_"` at the call site. Follow
        // that argument explicitly, or `of_label_ty` sees an open label, returns
        // `None`, and the symbolic form reaches the stage as an affix mismatch.
        let km = match &km {
            Ty::Con(name @ ("labelPrefix" | "labelSuffix"), a) if a.len() == 1 => {
                Ty::Con(name, vec![self.resolve(&a[0])])
            }
            // `renameSym` carries *two* labels, bound by two separate
            // applications, so both have to be followed for the same reason.
            Ty::Con("labelRename", a) if a.len() == 2 => Ty::Con(
                "labelRename",
                vec![self.resolve(&a[0]), self.resolve(&a[1])],
            ),
            other => other.clone(),
        };
        match KeyMap::of_label_ty(&km) {
            Some(mapper) => mapper.to_ty(),
            None => km,
        }
    }

    /// Whether a `keyMap` term survives on the *spine* of `t` once bound
    /// variables are followed. A term on the spine renames the row it is part
    /// of, so that row is still constrainable by a later signature.
    ///
    /// Only the spine is walked. A `keyMap` inside a field's *value* type
    /// describes that value, not the shape of this row, and counting it would
    /// make every row that projects a renamed row look constrainable.
    pub(crate) fn keymap_on_spine(&self, t: &Ty) -> bool {
        let mut cur = self.resolve(t);
        loop {
            match cur {
                Ty::MapKey(..) => return true,
                Ty::Row(_, tail) => cur = self.resolve(&tail),
                Ty::Stuck(RowOp::Merge, args) if !args.is_empty() => cur = self.resolve(&args[0]),
                Ty::Stuck(RowOp::MapValue, args) if args.len() == 2 => cur = self.resolve(&args[1]),
                _ => return false,
            }
        }
    }

    /// Whether a row's field list is still **incomplete**, so a stage that
    /// reads its columns has to wait for it (`Ok(false)` from a constraint
    /// step) instead of comparing against a row that may still grow.
    ///
    /// A variable is the plain case. The one that matters is an *unreduced row
    /// term* — `keyMap`, `merge`, `mapValue` — whose operands are not known
    /// yet, so its fields have not been computed. Reading such a row as final
    /// reports the columns it is about to contribute as missing:
    /// `q & update { a = … } & update { b = .a }` hands the second stage
    /// `merge α { a = int }`, whose left operand only becomes known once the
    /// helper is applied to a query, so `a` looked absent.
    ///
    /// This is the predicate `step_expr_row` has always used; the other stages
    /// that read their input's columns ask the same question, so they now ask
    /// it the same way.
    pub(crate) fn row_open(&self, t: &Ty) -> bool {
        matches!(
            self.flatten(t).1,
            Ty::Var(_) | Ty::MapKey(..) | Ty::Stuck(..)
        )
    }

    /// Row fields and the tail after following bound variables.
    ///
    /// The reader half of [`reduce_row`], in the shape a comparison wants: a
    /// closed row's tail is `Empty`, and an open row's tail is whatever the
    /// reducer could not reduce. A failure reads like an open row here — the
    /// stage that owns the operation asks the reducer itself and reports it —
    /// because a comparison through an unreduced term has to wait rather than
    /// fail on a row that may still grow.
    pub(crate) fn flatten(&self, t: &Ty) -> (Vec<(String, Ty)>, Ty) {
        reduce_row(self, t).parts()
    }

    pub(crate) fn zonk(&self, t: &Ty) -> Ty {
        match self.resolve(t) {
            Ty::Con(n, args) => {
                let args: Vec<Ty> = args.iter().map(|a| self.zonk(a)).collect();
                // `maybe (maybe t)` is `maybe t`: the same idempotence the
                // unification rule states, applied to the printed form so a type
                // cannot *read* as a double wrap even if it was built as one.
                if n == "maybe" && args.len() == 1 {
                    if let Ty::Con(inner, _) = &args[0] {
                        if *inner == "maybe" {
                            return args[0].clone();
                        }
                    }
                }
                Ty::Con(n, args)
            }
            Ty::Fun(a, b) => fun(self.zonk(&a), self.zonk(&b)),
            r @ Ty::Row(..) => {
                let (fs, tail) = self.flatten(&r);
                let fs = fs.into_iter().map(|(k, v)| (k, self.zonk(&v))).collect();
                row_or_tail(fs, tail)
            }
            Ty::MapKey(km, row) => {
                // Resolve *both* sides before reducing. The mapper may have
                // been an unbound variable when the term was built and bound
                // since (that is how a deferred `prefix p` becomes concrete),
                // so passing the unresolved `km` here would miss the reduction.
                let km = self.resolve_mapper(&self.zonk(&km));
                let row = self.zonk(&row);
                // The reduced form is *not* zonked recursively: a row whose
                // tail is still a `keyMap` would otherwise re-enter this arm on
                // the same term forever.
                match reduce_mapkey(&km, &row) {
                    Some(reduced) => self.zonk(&reduced),
                    None => Ty::MapKey(Box::new(km), Box::new(row)),
                }
            }
            // A neutral term: zonk its operands and reduce if they are now
            // known. Two neutral terms unify when they are the same function
            // applied to unifiable operands — that is the ordinary structural
            // rule, and it is what makes `merge ?r ?s` in a signature match the
            // `merge ?a ?b` a use site produces.
            Ty::Stuck(op, args) => {
                let args: Vec<Ty> = args.iter().map(|a| self.zonk(a)).collect();
                // Re-apply the operation to the zonked operands. This is what
                // makes a deferred term — `a = users & mv "nullable"`, where `mv`
                // names `mapValue ?w ?r` and `?w` is only bound at the call site
                // — reduce for printing, for `--types`, and for comparing against
                // a row the stage already computed. Without it the term was
                // correct but never shown in its computed form.
                match apply_row_op(op, args) {
                    reduced @ Ty::Stuck(..) => reduced,
                    reduced => self.zonk(&reduced),
                }
            }
            o => o,
        }
    }

    pub(crate) fn occurs(&self, v: u32, t: &Ty) -> bool {
        match self.resolve(t) {
            Ty::Var(u) => u == v,
            Ty::Con(_, args) => args.iter().any(|a| self.occurs(v, a)),
            Ty::Fun(a, b) => self.occurs(v, &a) || self.occurs(v, &b),
            Ty::Row(fs, tail) => fs.iter().any(|(_, t)| self.occurs(v, t)) || self.occurs(v, &tail),
            // A mapper is a type-level term like any other: a cycle through
            // the mapper (`?r ~ keyMap ?r ?s`) is an infinite type even when
            // the row operand itself is a fresh variable. Walking only `row`
            // let such a cycle be bound, after which `zonk` and printing
            // recursed forever.
            Ty::MapKey(km, row) => self.occurs(v, &km) || self.occurs(v, &row),
            Ty::Stuck(_, args) => args.iter().any(|a| self.occurs(v, a)),
            _ => false,
        }
    }

    // ── unification ────────────────────────────────────────────────────────

    pub(crate) fn bind(&mut self, v: u32, t: Ty) -> U {
        let t = self.resolve_compress(&t);
        if t == Ty::Var(v) {
            return Ok(());
        }
        if self.occurs(v, &t) {
            // A genuinely infinite type: the program has no HM type, not merely a
            // wrong one. Two shapes account for almost every case, and they have
            // different fixes, so name both instead of showing the equation:
            //
            //   f = g => g g            — a value applied to itself
            //   both = k => a => (k a) & (k a)
            //                           — `&`'s second argument must be a
            //                             *function*, so `k a` is asked to be a
            //                             value and a function at once
            //
            // The message briefly said only "a type would contain itself
            // (?a -> ?b)", which is accurate and unusable: the reader cannot tell
            // which of their subexpressions is self-referential, because the
            // occurrence is discovered while binding a variable whose name never
            // appears in the source.
            return Err(Fail::from(format!(
                "this expression has no type: `{}` would have to contain itself. An \
                 expression cannot be both a value and a function of that value — check for \
                 a value applied to itself (`g g`), or for `&`'s second operand (which must \
                 be a function, `x & f`) being a value",
                self.show(&t)
            )));
        }
        self.trail.push((v, self.vars[v as usize].clone()));
        if self.vars[v as usize].row_or_win {
            match &t {
                Ty::Var(u) => {
                    self.trail.push((*u, self.vars[*u as usize].clone()));
                    if !self.vars[*u as usize].row_or_win {
                        self.vars[*u as usize].row_or_win = true;
                        self.vars[*u as usize].version =
                            self.vars[*u as usize].version.wrapping_add(1);
                    }
                }
                Ty::Con("col" | "win", _) => {}
                Ty::Con("agg", _) => {
                    return Err(Fail::kinded(
                        crate::workspace::DiagKind::AggregatePlacement,
                        UNGROUPED,
                    ))
                }
                // A `??` marker is not a phase, and this variable has already
                // committed to being one: it is the phase of a column read. Say
                // what the marker accepts rather than "a column expression cannot
                // have phase ??g", which describes the binding instead of the
                // argument rule the reader has to act on.
                Ty::Poly(_, _, kind) => return Err(marker_needs_index_free(*kind)),
                o => {
                    return Err(Fail::kinded(
                        crate::workspace::DiagKind::AggregatePlacement,
                        format!("a column expression cannot have phase {}", self.show(o)),
                    ))
                }
            }
        }
        if self.vars[v as usize].nonnull {
            match &t {
                Ty::Var(u) => {
                    self.trail.push((*u, self.vars[*u as usize].clone()));
                    if !self.vars[*u as usize].nonnull {
                        self.vars[*u as usize].nonnull = true;
                        self.vars[*u as usize].version =
                            self.vars[*u as usize].version.wrapping_add(1);
                    }
                }
                // `maybe bool` against a `bool` is the condition case, where the
                // generic `??` advice would answer a different question.
                Ty::Con("maybe", args) => {
                    let is_bool = matches!(args.first(), Some(Ty::Con("bool", a)) if a.is_empty());
                    return Err(if is_bool {
                        NULLABLE_CONDITION.into()
                    } else {
                        NULLABLE.into()
                    });
                }
                _ => {}
            }
        }
        self.vars[v as usize].bound = Some(t);
        self.vars[v as usize].version = self.vars[v as usize].version.wrapping_add(1);
        Ok(())
    }

    /// Bind a variable to a `??` marker, unless the variable already carries an
    /// index of its own.
    ///
    /// The two committed cases are exactly the two ways a value can be tied to an
    /// index: a column read's phase (`row_or_win`) and a row with a pending column
    /// requirement. Passing those to a marker is the argument rule, so the error
    /// belongs at the argument. Every other unbound variable can become rank-2,
    /// which is what lets `q => two q` infer `expr col ??r string -> …` without an
    /// annotation.
    fn poly_into_var(&mut self, kind: Kind, v: u32, marker: &Ty) -> U {
        match kind {
            Kind::Phase if self.vars[v as usize].row_or_win => {
                Err(marker_needs_index_free(Kind::Phase))
            }
            Kind::Row if self.row_required(&Ty::Var(v)) => Err(marker_needs_index_free(Kind::Row)),
            _ => self.bind(v, marker.clone()),
        }
    }

    /// Unify `actual` with `expected` (the order only affects messages).
    /// Reduce a `keyMap` term on either side of a unification, if it can be
    /// reduced. Returns the replacement pair, or `None` when neither side is a
    /// reducible term.
    ///
    /// This is R-MapKey-Closed/Compose applied at the point where the row
    /// becomes known: a key stage may have been registered against an
    /// unresolved row and retained its term, and the binding that completes the
    /// row happens during a later unification.
    ///
    /// The term's stored row is resolved first, because it was captured when
    /// the stage ran, which may have been before the row's tail was bound. That
    /// resolution is what turns a retained `keyMap ?m ?r` into a reducible one.
    pub(crate) fn reduce_mapkey_pair(&mut self, a: &Ty, e: &Ty) -> Option<(Ty, Ty)> {
        match (a, e) {
            // Two `keyMap` terms unify structurally, not by reduction: their
            // mappers and rows are unified in turn, which is what lets an
            // unbound mapper variable adopt a concrete witness. Only a `keyMap`
            // facing something *other* than a `keyMap` is a reduction.
            (Ty::MapKey(..), Ty::MapKey(..)) => None,
            (Ty::MapKey(km, row), other) => {
                let reduced = self.reduce_mapkey_row(km, row)?;
                Some((reduced, other.clone()))
            }
            (other, Ty::MapKey(km, row)) => {
                let reduced = self.reduce_mapkey_row(km, row)?;
                Some((other.clone(), reduced))
            }
            _ => None,
        }
    }

    /// Reduce one `keyMap` term to the row it denotes, or `None` while the
    /// mapper or the row is still open.
    ///
    /// A row that is already closed reduces exactly as it stands, and must: its
    /// shape may be an annotation's, deliberately narrower than the column set
    /// a later stage binds.
    ///
    /// The remaining case is a row left open by a stage that narrowed it —
    /// `{first, … | tail}` with the tail bound afterwards — or a *chained* key
    /// stage, whose term's inner row is another `keyMap` term. `resolve` follows
    /// only a top-level variable, so such a row still looked open, the term was
    /// judged unreduced, and the rewrite was silently lost or — worse — left
    /// uncompared: `users & order [asc .id] & prefix "lit_"` reached the next
    /// stage unrenamed and the projection after it was left with an
    /// unconstrained row, and `users & prefix "u_" & suffix "_v2"` skipped its
    /// signature check entirely. `flatten` follows both shapes, so it is what
    /// decides reducibility here. It is only consulted when the shallow form did
    /// not reduce, so a closed row is still never re-normalized into a wider
    /// one.
    pub(crate) fn reduce_mapkey_row(&mut self, km: &Ty, row: &Ty) -> Option<Ty> {
        // Only a *concrete* mapper can reduce. A variable mapper has no
        // transformation to apply, and trying anyway is how a deferred term
        // turns into a cycle.
        let km = self.resolve_mapper(km);
        KeyMap::of_ty(&km)?;
        let shallow = self.resolve(row);
        let reduced = match reduce_mapkey(&km, &shallow) {
            Some(reduced) => reduced,
            None => {
                // `resolve` follows only a top-level variable, so a row that is
                // still open *inside* — a chained key stage's `keyMap ?m ?r` whose
                // `r` has been bound since, or a narrowed `{ … | tail }` — reads
                // as open here even though it has become reducible. `flatten`
                // does follow those, and hands back the term itself as the tail
                // when it still cannot reduce, so it decides reducibility for
                // both shapes.
                //
                // This must not be narrowed to the `{ … | tail }` case alone:
                // for a chained stage the misread left `unify_inner` taking its
                // "not reducible yet" path, which returns `Ok(())` and skips the
                // comparison entirely — so a signature naming a column the
                // pipeline never produces (`query { bogus = int }` over `users &
                // prefix "u_" & suffix "_v2"`) was accepted unchallenged.
                let (fs, tail) = self.flatten(row);
                reduce_mapkey(&km, &row_or_tail(fs, tail))?
            }
        };
        if matches!(&reduced, Ty::MapKey(..)) {
            return None;
        }
        Some(reduced)
    }

    pub(crate) fn unify(&mut self, actual: &Ty, expected: &Ty) -> U {
        self.relate(actual, expected, Relation::Equal)
    }

    pub(crate) fn subsume(&mut self, actual: &Ty, expected: &Ty) -> U {
        self.relate(actual, expected, Relation::Subtype)
    }

    fn relate(&mut self, actual: &Ty, expected: &Ty, relation: Relation) -> U {
        // A `keyMap` term can reduce into another `keyMap` term, so unification
        // needs a depth bound: without one, a cyclic reduction overflows the
        // stack instead of reporting a type error. The bound is generous enough
        // that no real term reaches it.
        const MAX_UNIFY_DEPTH: usize = 512;
        if self.unify_depth >= MAX_UNIFY_DEPTH {
            // A limit of this implementation, not a mistake in the program: the
            // type is well formed, the unifier simply stops at this depth. Tagged so
            // a client can tell "write it differently" from "your query is wrong".
            return Err(Fail::kinded(
                crate::workspace::DiagKind::Limit,
                "type is too deeply nested to unify; a `keyMap` term may \
                 reduce in a cycle",
            ));
        }
        self.unify_depth += 1;
        let r = self.relate_inner(actual, expected, relation);
        self.unify_depth -= 1;
        r
    }

    fn relate_inner(&mut self, actual: &Ty, expected: &Ty, relation: Relation) -> U {
        // `whnf` compresses the variable chain *and* reduces the row operations
        // in the head position. Unifying a `merge` that has fields to compute
        // against the row it should equal has to see the row, not the term; a
        // stuck operation is returned unchanged, so this costs nothing on the
        // paths that had nothing to reduce.
        let (a, e) = (self.whnf(actual), self.whnf(expected));
        // A mapped record carries exactly the same indices as a single expression:
        // phase can weaken; the shared input and the value schema cannot change.
        let indices = match (&a, &e) {
            (Ty::Con("expr", a), Ty::Con("expr", e)) if relation == Relation::Subtype => {
                match (a.as_slice(), e.as_slice()) {
                    ([g, r, s], [h, u, v]) => Some((
                        (g.clone(), r.clone(), s.clone()),
                        (h.clone(), u.clone(), v.clone()),
                    )),
                    _ => None,
                }
            }
            (Ty::Con("row", _), Ty::Con("row", _)) if relation == Relation::Subtype => {
                expr_row_parts(&a).zip(expr_row_parts(&e))
            }
            _ => None,
        };
        if let Some(((g, r, s), (h, u, v))) = indices {
            let target = self.resolve(&h);
            let weaker = match (phase_of(&self.resolve(&g)), phase_of(&target)) {
                (Some(x), Some(y)) => x.is_below(y),
                // `const` is below every choice of a universally quantified phase.
                (Some(Phase::Const), None) => matches!(target, Ty::Rigid(..)),
                _ => false,
            };
            if !weaker {
                if let Some(fail) = self.universal_phase_fix(&g, &target) {
                    return Err(fail);
                }
                self.unify(&g, &h)?;
            }
            self.unify(&r, &u)?;
            return self.unify(&s, &v);
        }
        // Kind check before unifying.
        //
        // A *variable* has not committed to a kind yet: `self.fresh()` creates
        // an unconstrained one, and it is the use that decides what it is. So a
        // variable adopts the other side's kind instead of clashing with it —
        // which is what lets a lambda parameter be inferred as a row, as in
        // `select : row … -> query ?r -> query ?s`. Only two *concrete* types of
        // different kinds are a genuine error.
        let kind_a = kind_of(&a, &self.vars);
        let kind_e = kind_of(&e, &self.vars);
        if kind_a != kind_e {
            match (&a, &e) {
                // Two uncommitted variables: neither has decided, so adopt the
                // more specific kind and let the binding carry it. Reached when
                // an inferred lambda parameter is later used as a row.
                (Ty::Var(v), Ty::Var(w)) => {
                    let kind = if kind_a == Kind::Type { kind_e } else { kind_a };
                    self.set_kind(*v, kind);
                    self.set_kind(*w, kind);
                }
                (Ty::Var(v), _) => {
                    self.set_kind(*v, kind_e);
                }
                (_, Ty::Var(v)) => {
                    self.set_kind(*v, kind_a);
                }
                // A row of one kind where a row of the other is expected has a
                // message of its own, and a much better one than naming two kinds:
                // the two rows say which spelling the reader needs, and the fix is
                // a one-character edit. Both directions are reachable and both
                // were, until now, reported as `kind mismatch`:
                //
                //   * a plain row where a `join` row is expected — a column in a
                //     join predicate written without its side (`.x` for `.<x`);
                //   * a `join` row where a plain row is expected — the reverse,
                //     which is what `.>y` beside a plain `.x` produces, and what
                //     `where (.>x)` would be.
                //
                // The first names the column because the row knows it; the second
                // cannot, because the side is the thing that is wrong.
                (_, Ty::Con("join", _)) if kind_a == Kind::Row => {
                    let n = match &a {
                        Ty::Row(fs, _) => fs.first().map_or("x", |(k, _)| k.as_str()),
                        // A row former still waiting to reduce: the column is
                        // inside it, but not in a shape this can read, so the
                        // message names the spelling without naming the column.
                        _ => "x",
                    };
                    return Err(Fail::kinded(
                        crate::workspace::DiagKind::JoinSide,
                        crate::rules::needs_side(n),
                    ));
                }
                (Ty::Con("join", _), _) if kind_e == Kind::Row => {
                    return Err(Fail::kinded(
                        crate::workspace::DiagKind::JoinSide,
                        "cannot mix join-side columns (`.<x`, `.>x`) with plain columns (`.x`)",
                    ));
                }
                _ => {
                    return Err(Fail::from(format!(
                        "kind mismatch: cannot unify {:?} with {:?}",
                        kind_a, kind_e
                    )))
                }
            }
        }
        // R-MapKey-Closed: `keyMap ?m row` reduces as soon as `row` is known.
        //
        // A key stage is registered while its input may still be an unresolved
        // variable, in which case the term is retained (R-MapKey-Open). The
        // binding that completes the row happens later, so the reduction has to
        // be attempted here, when either side of a unification still carries a
        // reducible term. The term's stored row is resolved first, since it was
        // captured before the tail was bound.
        match (&a, &e) {
            // A `??` marker facing a fresh variable is usually rank-2
            // *inference*: `h = q => two q` has nothing but the call to say that
            // `q` is row-free, and binding `q` to the marker is how its inferred
            // type comes to say `??r`. It is not inference when the variable is
            // already an index of its own — a phase variable a column read fixed
            // (`row_or_win`), or a row variable with a pending column
            // requirement. Those are the argument rule, and saying it here puts
            // the error on the argument instead of on a field read or a row
            // equation one level away.
            (Ty::Poly(_, _, kind), Ty::Var(v)) => self.poly_into_var(*kind, *v, &e),
            (Ty::Var(v), Ty::Poly(_, _, kind)) => self.poly_into_var(*kind, *v, &a),
            (Ty::Var(v), _) => self.bind(*v, e.clone()),
            (_, Ty::Var(v)) => self.bind(*v, a.clone()),
            (Ty::Rigid(x, _), Ty::Rigid(y, _)) if x == y => Ok(()),
            // Two markers of the same kind in a *parameter* position are one
            // binder written twice: the signature's `??r` and the body
            // parameter's. `marker_meet` is set only while function parameters
            // are compared, so a marker in a result position still fails (see
            // its field comment for why).
            (Ty::Poly(_, _, ka), Ty::Poly(_, _, kb)) if self.marker_meet && ka == kb => Ok(()),
            (Ty::Empty, Ty::Empty) => Ok(()),
            // An index-free value satisfies a `??` marker. A row is "free" when
            // it is empty (the expression reads no column), and a phase is free
            // at `const`, which stands below every phase. Both would otherwise
            // reach `mismatch` and be reported as carrying an index they do not
            // have. A *concrete* row or phase still reaches it, which is the
            // rule the marker states.
            (Ty::Poly(_, _, Kind::Row), Ty::Empty) | (Ty::Empty, Ty::Poly(_, _, Kind::Row)) => {
                Ok(())
            }
            (Ty::Poly(_, _, Kind::Phase), Ty::Con("const", c))
            | (Ty::Con("const", c), Ty::Poly(_, _, Kind::Phase))
                if c.is_empty() =>
            {
                Ok(())
            }
            // A mapper written as a label-driven witness on one side and as a
            // concrete affix on the other are the *same* mapper once the label
            // is bound: `prefix`'s signature names `prependSym k` (stored as
            // `labelPrefix α`) in its result, while the literal at the call site
            // builds `KeyMapPrefix "u_"`. Decode before the affix arms, or the
            // two spellings of one mapper are reported as a mismatch.
            //
            // An *open* label does not decode, and that is the deferred case —
            // `prefix p` in a helper leaves the label a variable, so the term is
            // retained. Such a label still has to unify with its own kind
            // (the same variable on both sides, or one that is still a free
            // variable), so fall through to a structural comparison rather than
            // reporting a mismatch.
            (
                Ty::Con("labelPrefix" | "labelSuffix", aa),
                Ty::Con("labelPrefix" | "labelSuffix", bb),
            ) if !aa.is_empty() && !bb.is_empty() => {
                let (da, de) = (self.resolve_mapper(&a), self.resolve_mapper(&e));
                if da == a && de == e {
                    // Neither side decoded: the labels are still open, which is
                    // the deferred case. Compare them as ordinary types so the
                    // same variable matches itself and a free one can be bound.
                    let (la, lb) = (aa[0].clone(), bb[0].clone());
                    return self.unify(&la, &lb);
                }
                self.unify(&da, &de)
            }
            (Ty::Con("labelPrefix" | "labelSuffix", aa), _) if !aa.is_empty() => {
                let da = self.resolve_mapper(&a);
                if da == a {
                    return Err(self.mismatch(&a, &e));
                }
                self.unify(&da, &e)
            }
            (_, Ty::Con("labelPrefix" | "labelSuffix", bb)) if !bb.is_empty() => {
                let de = self.resolve_mapper(&e);
                if de == e {
                    return Err(self.mismatch(&a, &e));
                }
                self.unify(&a, &de)
            }
            // Two affixes unify when they are the same constructor applied to
            // the same literal — `prefix "u_"` with `prefix "u_"`. Different
            // affixes are a genuine mismatch, reported as such.
            (Ty::KeyAffix(ca, sa), Ty::KeyAffix(cb, sb)) if ca == cb && sa == sb => Ok(()),
            // A literal type unifies only with the same literal: `symbol ?k`
            // bound to `"k"` and nothing else.
            (Ty::Sym(sa), Ty::Sym(sb)) if sa == sb => Ok(()),
            // A type-level number unifies only with itself: a precision is not a
            // type, and `decimal 10 2` is not `decimal 12 2`.
            (Ty::Nat(x), Ty::Nat(y)) if x == y => Ok(()),
            // Two symbolic row terms unify componentwise. This must be checked
            // before the one-sided reduction arm below: otherwise the wildcard
            // would swallow this case and leave the mapper variables unrelated.
            (Ty::MapKey(km_a, row_a), Ty::MapKey(km_b, row_b)) => {
                let (ka, kb) = (km_a.as_ref().clone(), km_b.as_ref().clone());
                let (ra, rb) = (row_a.as_ref().clone(), row_b.as_ref().clone());
                self.unify(&ka, &kb)?;
                self.unify(&ra, &rb)
            }
            // A `keyMap` term facing a concrete row reduces first, so a stage's
            // `query (keyMap (prefix "u_") s)` and an annotation's
            // `query { u_id = … }` are the same type. This must come before the
            // `unify_rows` arm: flattening there would compare the term's *inner*
            // (unrenamed) row instead of the row the rewrite produces.
            (Ty::MapKey(..), _other) | (_other, Ty::MapKey(..)) => {
                let (ra, re) = (a.clone(), e.clone());
                match self.reduce_mapkey_pair(&ra, &re) {
                    // Reduced: unify the row the rewrite produces.
                    Some(pair) if pair.0 != ra || pair.1 != re => self.unify(&pair.0, &pair.1),
                    // Not reducible *yet*: the mapper or the row is still open.
                    //
                    // Comparing the term's inner row here would be wrong — that
                    // row has not been renamed — and it is what produced "no
                    // column `u_id`" for a stage that was about to be correct.
                    // Leaving the comparison satisfied-and-pending is safe: the
                    // term is re-reduced on every later unification (`flatten`
                    // and `zonk` both do it), so a genuine mismatch is reported
                    // as soon as the row and the mapper are known. The rename is
                    // a *type-level term*, not an obligation of a stage
                    // constraint: a `keyMap` written by `prefix`'s own signature
                    // is the operation, stated once.
                    _ => Ok(()),
                }
            }
            // Two neutral terms unify when they name the same function and their
            // operands unify. This is the ordinary structural rule, and it is
            // what makes `merge ?r ?s` in a signature match the `merge ?a ?b` a
            // use site builds — the two print identically and would otherwise
            // fail to unify, which is the worst kind of error message.
            //
            // It has to come *before* the flattening arm below: both sides of a
            // stuck term flatten to an empty field list plus the term as their
            // tail, so comparing the tails there would re-enter this unification
            // on the same terms and recurse until the depth bound. It is also the
            // honest reading — `removeKey ?k ?r` equals `removeKey ?k' r'` exactly
            // when the labels and the rows do.
            //
            // A *different* operation facing a neutral term falls through to the
            // flattening arm instead, because two stuck rows may still be the same
            // row once reduced: `merge ?a ?b` and `mapValue "id" ?c` do not
            // conflict, they are just not yet computed.
            (Ty::Stuck(o1, a1), Ty::Stuck(o2, a2)) if o1 == o2 && a1.len() == a2.len() => {
                let (a1, a2) = (a1.clone(), a2.clone());
                for (p, q) in a1.iter().zip(a2.iter()) {
                    self.unify(p, q)?;
                }
                Ok(())
            }
            // Invert a constructor map, including its unknown tail. The same
            // equation works for `list`, `maybe`, and `expr g r`: C a = C b
            // determines a = b. A wrapper *label* need not be injective.
            (Ty::Stuck(RowOp::MapValue, parts), other @ (Ty::Empty | Ty::Row(..)))
            | (other @ (Ty::Empty | Ty::Row(..)), Ty::Stuck(RowOp::MapValue, parts))
                if matches!(parts.as_slice(), [Ty::Con(_, _), _]) =>
            {
                let [mapper @ Ty::Con(head, args), values] = parts.as_slice() else {
                    unreachable!()
                };
                let (fields, tail) = self.flatten(other);
                let mut raw = Vec::new();
                for (name, field) in fields {
                    // `maybe` is idempotent, so the equation `maybe v = field`
                    // has a *closest* solution: when the field is already a
                    // `maybe`, `v = field` itself. Inventing a fresh variable
                    // and unifying it through the constructor picks the other
                    // solution — `v = string` for `field = maybe string` — and
                    // that narrows the row the signature describes. A left join
                    // over an already-nullable column is exactly this case: the
                    // prelude writes `mapValue (AsNullable)`, and the inverse of
                    // that over `maybe string` has to be `maybe string`.
                    if *head == "maybe" && matches!(field, Ty::Con("maybe", _)) {
                        raw.push((name, field));
                        continue;
                    }
                    let value = self.fresh();
                    self.unify(&field, &apply_constructor(head, args, value.clone()))?;
                    raw.push((name, value));
                }
                let rest = if tail == Ty::Empty {
                    Ty::Empty
                } else {
                    self.fresh_row()
                };
                self.unify(values, &row_or_tail(raw, rest.clone()))?;
                if tail != Ty::Empty {
                    self.unify(&tail, &map_value(mapper.clone(), rest))?;
                }
                Ok(())
            }
            // A row compared with any row term — including a neutral one — goes
            // through the flattening rule: an unreduced term is read through its
            // fields, so it waits until its operands are known instead of being
            // treated as a distinct type. `Stuck(..)` has to be here explicitly:
            // without it a stuck merge and the row it should equal print the same
            // and fail to unify.
            (Ty::Row(..), Ty::Row(..) | Ty::Empty | Ty::Rigid(..) | Ty::Stuck(..))
            | (Ty::Empty | Ty::Rigid(..) | Ty::Stuck(..), Ty::Row(..))
            | (Ty::Stuck(..), Ty::Empty | Ty::Rigid(..) | Ty::Stuck(..))
            | (Ty::Empty | Ty::Rigid(..), Ty::Stuck(..)) => self.unify_rows(&a, &e),
            // `maybe` is idempotent at the *type* level, not just when a wrapper
            // is applied: `maybe (maybe a)` and `maybe a` are the same type. Both
            // sides here are `maybe`-headed, so each stands for `maybe` of what is
            // inside its outermost `maybe`; peeling the nested ones and unifying
            // what remains is the same equation.
            //
            // The nesting is not hypothetical: a join's null-extended side wraps
            // a column in `maybe` before that column's type is known, and the
            // column may then turn out to be `maybe` itself — so a left join over
            // an already-nullable column produced `maybe (maybe string)`.
            (Ty::Con(x, xs), Ty::Con(y, ys))
                if *x == "maybe" && *y == "maybe" && xs.len() == 1 && ys.len() == 1 =>
            {
                let a = peel_maybe(&self.resolve(&xs[0]));
                let b = peel_maybe(&self.resolve(&ys[0]));
                self.unify(&a, &b)
            }
            (Ty::Con(x, xs), Ty::Con(y, ys)) if x == y && xs.len() == ys.len() => {
                for (p, q) in xs.clone().iter().zip(ys.clone().iter()) {
                    self.unify(p, q)?;
                }
                Ok(())
            }
            (Ty::Fun(a1, r1), Ty::Fun(a2, r2)) => {
                let (a1, r1, a2, r2) = (a1.clone(), r1.clone(), a2.clone(), r2.clone());
                // A stage handed the query where it wanted its own argument.
                //
                // `u & where` is `_&_ u where`, so `where : expr ?g ?r bool -> query ?r ->
                // query ?r` is unified against `query {…} -> b` — measured, those are the
                // two types this arm receives. Unifying the parameters then fails between
                // `expr ?g ?r bool` and `query {…}`, which is reported one level up as
                // `expected query {…}, found expr ?a b`: a shape the reader never wrote,
                // and one that never says the stage is short of an argument.
                //
                // Checked here because this arm still has both *whole* function types.
                // By the time the inner unification fails, only one parameter is left.
                if let Some(msg) = self.unsaturated_stage(&a, &a2, &e) {
                    return Err(Fail::kinded(crate::workspace::DiagKind::TypeMismatch, msg));
                }
                // A function's parameters are a *binder position* for markers: a
                // signature's `??r` and the body parameter's `??r` are the same
                // rank-2 promise under different names, so they may meet here.
                // The results are not: a marker there has no mention to freshen,
                // which is why the permission is dropped before they are compared
                // even when this function type is itself a parameter of an outer
                // one.
                let outer = std::mem::replace(&mut self.marker_meet, true);
                let param = match relation {
                    Relation::Equal => self.unify(&a1, &a2),
                    Relation::Subtype => self.subsume(&a2, &a1),
                };
                self.marker_meet = false;
                let result = param.and_then(|_| self.relate(&r1, &r2, relation));
                self.marker_meet = outer;
                result
            }
            _ => Err(self.mismatch(&a, &e)),
        }
    }

    /// Is a stage being given the query where it still wants an argument?
    ///
    /// The shape is exact, which is what keeps this from being a guess: a stage of this
    /// kind is `P -> query ?r -> query ?q` — two parameters, the second the query it
    /// consumes, the result a query. All six of `where`, `select`, `agg`, `order`,
    /// `limit` and `offset` have it; `distinct` has one parameter and `_&_`'s result is
    /// not a query, so neither is confused for one.
    ///
    /// `other_param` is what the other function wanted at that position. A `query` there
    /// means the caller supplied the pipeline's value instead of the argument.
    fn unsaturated_stage(&mut self, whole: &Ty, other_param: &Ty, other: &Ty) -> Option<String> {
        let Ty::Fun(first, rest) = whole else {
            return None;
        };
        let Ty::Fun(second, result) = rest.as_ref() else {
            return None;
        };
        if !matches!(self.resolve(second), Ty::Con("query", _))
            || !matches!(self.resolve(result), Ty::Con("query", _))
            || !matches!(self.resolve(other_param), Ty::Con("query", _))
        {
            return None;
        }
        // The other side is `query {…} -> b` with `b` still unbound — it is the `b` of
        // `_&_`'s own signature — so its *result* cannot be asked about. What identifies
        // the slip is the pair: a stage-shaped function on one side, a `query` in the
        // parameter slot on the other, and **one parameter fewer** on that side.
        //
        // The arity test is what keeps the prelude's own definitions out. `union` is
        // `query ?s -> query ?r -> query ?r` — stage-shaped by every other measure — and it
        // is unified against its own signature whenever a definition is reconciled with
        // the type it declares. Both sides having two parameters means two stages, not a
        // stage handed a pipeline; only `query -> b` is that.
        let mut other_arity = 0usize;
        let mut t = other;
        while let Ty::Fun(_, next) = t {
            other_arity += 1;
            t = next;
        }
        if other_arity != 1 {
            return None;
        }
        // What it still wants, in the reader's words.
        //
        // Read from the *type structure*, not from its printed form: `where`'s parameter
        // is `expr ?a b` with `b` still an unbound variable, so a check for the word
        // `bool` never matches and every stage fell through to the generic message. The
        // third argument of `expr` is the value's type — `bool` for a predicate, `int`
        // for a count, an open variable for a record of fields — and that is what tells
        // the six apart.
        let (what, example) = match self.resolve(first) {
            Ty::Con("list", _) => ("a list of sort keys", "& order [asc .x]"),
            // The cap distinguishes aggregate from per-row projections.
            ref t if expr_map(t).is_some() => {
                if phase_of(&self.resolve(expr_map(t).unwrap().0)) == Some(Phase::Agg) {
                    ("an aggregate", "& agg { n = count }")
                } else {
                    ("a record of fields", "& select { x = .id }")
                }
            }
            // `expr ?g ?r a` with the value type still open or known: `where`'s predicate and
            // `limit`/`offset`'s count, which are the two that are not records.
            Ty::Con("expr", ea) if ea.len() == 3 => match self.resolve(&ea[2]) {
                Ty::Con("bool", _) => ("a predicate", "& where (.id > 1)"),
                Ty::Con("int", _) => ("a count", "& limit 5"),
                _ => ("a predicate", "& where (.id > 1)"),
            },
            _ => ("an argument", "& <stage> <argument>"),
        };
        Some(format!(
            "this stage still needs {what}: `&` supplies the query, so write `{example}`"
        ))
    }

    pub(crate) fn unify_rows(&mut self, actual: &Ty, expected: &Ty) -> U {
        let (fa, ta) = self.flatten(actual);
        let (fe, te) = self.flatten(expected);
        // The tail of an irreducible merge is the term itself. It is not
        // equal to a declared row merely because it has no visible fields,
        // and recursing on the same two tails cannot prove that it is.
        let unproven_merge = |tail: &Ty, other: &Ty| {
            matches!(tail, Ty::Stuck(RowOp::Merge, _)) && matches!(other, Ty::Empty | Ty::Rigid(..))
        };
        if unproven_merge(&ta, &te) || unproven_merge(&te, &ta) {
            return Err(self.mismatch(actual, expected));
        }
        for (l, t) in &fa {
            if let Some((_, u)) = fe.iter().find(|(k, _)| k == l) {
                self.unify(t, u).map_err(|m| {
                    // A row equation about one column is *about that column's
                    // reference*. The row can be built far from where the column was
                    // written — `substring 3 (length .s - 4) (.s ?? "")` compares a
                    // row against one assembled arguments later — so the span here
                    // is the enclosing expression's. The reference is the place to
                    // change, and it was recorded when the field was read.
                    let at = self
                        .field_uses
                        .iter()
                        .find(|(n, _)| n == l)
                        .map(|(_, sp)| *sp);
                    Fail::from(format!("field `{l}`: {m}")).located(at)
                })?;
            }
        }
        let only_a: Vec<(String, Ty)> = fa
            .iter()
            .filter(|(l, _)| !fe.iter().any(|(k, _)| k == l))
            .cloned()
            .collect();
        let only_e: Vec<(String, Ty)> = fe
            .iter()
            .filter(|(l, _)| !fa.iter().any(|(k, _)| k == l))
            .cloned()
            .collect();
        let closed = |t: &Ty| !self.row_open(t);
        // A row mismatch between a lambda parameter's pinned row and a later use
        // is the same story `step_field` tells, but through a *row* equation
        // instead of a missing column: `x & where (.d == p)` then
        // `y & where (.d == p)` compares `x`'s row with `y`'s, and the bare
        // "no column" message names a column of a table the reader never
        // mentioned. The parameter is the thing both uses share, so name it and
        // the annotation that fixes the program.
        let note = self
            .parameter_row_note(actual)
            .or_else(|| self.parameter_row_note(expected));
        if let Some((l, _)) = only_a.first() {
            if closed(&te) {
                return if self.probe.is_some() {
                    Ok(())
                } else {
                    let mut fail = missing(l, &fe);
                    if let Some(note) = &note {
                        fail.message.push_str(note);
                    }
                    Err(fail)
                };
            }
        }
        if let Some((l, _)) = only_e.first() {
            if closed(&ta) {
                return if self.probe.is_some() {
                    Ok(())
                } else {
                    let mut fail = missing(l, &fa);
                    if let Some(note) = &note {
                        fail.message.push_str(note);
                    }
                    Err(fail)
                };
            }
        }
        // The tails decide where leftover fields go, and only a *variable* tail
        // can take them: binding `τ` to `{ fields | τ }` is the row equation
        // for a stage whose input row is not known yet. A tail that is still an
        // unreduced row term cannot absorb fields here, and deciding now would
        // be reading an unfinished row as final — the mistake `closed` above
        // refuses to make. Leaving the comparison satisfied-and-pending is safe
        // for the same reason the `keyMap` arm above does: the stage registered
        // a constraint over this row, so `solve` re-runs the comparison once the
        // term reduces, and any genuine mismatch is reported then.
        let absorb = |t: &Ty| matches!(t, Ty::Var(_));
        match (only_a.is_empty(), only_e.is_empty()) {
            (true, true) => self.unify(&ta, &te),
            (false, true) if absorb(&te) => self.unify(&te, &row(only_a, ta)),
            (true, false) if absorb(&ta) => self.unify(&ta, &row(only_e, te)),
            (false, false) if absorb(&ta) && absorb(&te) => {
                if ta == te {
                    return Err(Fail::from("incompatible row types"));
                }
                let tail = self.fresh_row();
                self.unify(&ta, &row(only_e, tail.clone()))?;
                self.unify(&te, &row(only_a, tail))
            }
            // The row is known and the *term* is the side that is still waiting:
            // `joinOverlay ?r { b = int }` against `{ a, b }`. The left operand is
            // an unbound row variable and the right is closed, so the equation has
            // exactly one solution — the leftover fields are the left's, because a
            // collision would have had the right column renamed and it would not be
            // present under its own name. Binding it here is what keeps a wrapper
            // annotated with a join row former usable: without it the comparison
            // stayed satisfied-and-pending forever and a later `.column` read `?a`.
            _ => {
                if only_e.is_empty() {
                    if let Some((left, right)) = overlay_parts(&te) {
                        let (rf, rt) = self.flatten(&right);
                        let right_names: Vec<&String> = rf.iter().map(|(k, _)| k).collect();
                        if matches!(rt, Ty::Empty)
                            && only_a.iter().all(|(k, _)| !right_names.contains(&k))
                        {
                            let rest: Vec<(String, Ty)> = only_a
                                .iter()
                                .filter(|(k, _)| !right_names.contains(&k))
                                .cloned()
                                .collect();
                            self.unify(&left, &row(rest, ta.clone()))?;
                            return self.unify(&ta, &te);
                        }
                    }
                }
                Ok(())
            }
        }
    }

    /// The advice for a signature's universal phase that the body specialises.
    ///
    /// `?g` in a definition's signature is universal: the definition promises to
    /// take an expression at *any* phase. A body that puts the parameter into a
    /// `where`, `select` or `agg` only works at that stage's phase, so the
    /// signature's promise is stronger than the body can keep. The checker
    /// reports the resulting equation as `expected col, found ?g`, which names
    /// neither the cause nor either edit — this does.
    fn universal_phase_fix(&self, actual: &Ty, expected: &Ty) -> Option<Fail> {
        let a = self.resolve(actual);
        let e = self.resolve(expected);
        let (phase, name) = if let (Some(p), Ty::Rigid(_, n)) = (phase_of(&a), &e) {
            (p, n)
        } else if let (Ty::Rigid(_, n), Some(p)) = (&a, phase_of(&e)) {
            (p, n)
        } else {
            return None;
        };
        let rigid = match (&a, &e) {
            (Ty::Rigid(..), _) => &a,
            _ => &e,
        };
        if kind_of(rigid, &self.vars) != Kind::Phase {
            return None;
        }
        Some(Fail::kinded(
            crate::workspace::DiagKind::TypeMismatch,
            format!(
                "`?{name}` is a universal phase: the signature says this position accepts any \
                 phase, but the body only works at `{}`, because the stage it uses accepts that \
                 one. Write `{}` in the signature where the body pins the phase, or annotate the \
                 parameter `(p : expr ?g ?r t)` so the body chooses the phase instead",
                phase.name(),
                phase.name()
            ),
        ))
    }

    pub(crate) fn mismatch(&self, a: &Ty, e: &Ty) -> Fail {
        // A precision or a scale is only ever the parameter of a `decimal`, so a
        // pair of them that differ is a decimal mismatch however deep the
        // unification got — and saying so is what makes the rule usable: two
        // decimals of different parameters do not mix, and a cast is how one of
        // them moves.
        if let (Ty::Nat(x), Ty::Nat(y)) = (a, e) {
            return Fail::kinded(
                crate::workspace::DiagKind::TypeMismatch,
                format!(
                    "`decimal` parameters differ (expected {y}, found {x}); two decimals combine \
                 only when they are the same `(precision, scale)`, so bring them to one type \
                 with `toDecimal` first"
                ),
            );
        }
        if let (Some(x), Some(y)) = (phase_of(a), phase_of(e)) {
            // An `agg` / `win` where a row expression is expected is an
            // argument that nests one (a plain `expr` parameter, or the
            // argument of an aggregate or window function).
            let fail = Fail::kinded(
                crate::workspace::DiagKind::AggregatePlacement,
                match (y, x) {
                    (Phase::Col, Phase::Agg | Phase::Win) => {
                        rules::nested("this argument", x).unwrap_err()
                    }
                    _ => rules::clash(x, y),
                },
            );
            // The phase is the part of a placement failure that decides the
            // advice, and a later pass reports it. Carrying it here is what keeps
            // that pass from having to read the sentence it just built.
            return match x {
                Phase::Agg | Phase::Win => fail.about_phase(x),
                // `clash` already names both sides; there is no single phase to
                // attach.
                _ => fail,
            };
        }
        // A signature's universal phase meeting a concrete one is the same
        // story however it arrives. The subsumption path reports it with the
        // advice below when both sides are whole `expr` types; this catches the
        // indirect case, where the phase was fixed inside another definition's
        // inferred type and only the two phase slots meet here.
        if let Some(fail) = self.universal_phase_fix(a, e) {
            return fail;
        }
        // Two `??` markers do not unify with each other, and printing both as
        // `??r` makes the message unreadable: "expected ??r, found ??r" describes
        // a type as failing to equal itself. `??` is a *marker*, not a variable —
        // each use site replaces it with a fresh variable, so it has no identity
        // to match. Say what it is instead of showing it twice.
        if matches!(a, Ty::Poly(..)) || matches!(e, Ty::Poly(..)) {
            // Two markers being compared is the "written twice" case: neither is
            // an argument, and the sentence has to explain the marker itself. A
            // marker facing a *concrete* index is the argument rule instead — the
            // value on the other side carries an index of its own, so say which
            // index and how to fix it. (`Ty::Empty` and `const` never get here:
            // they are index-free and the unification accepts them above.)
            let other_is_poly = |t: &Ty| matches!(t, Ty::Poly(..));
            if !(other_is_poly(a) && other_is_poly(e)) {
                let kind = match (a, e) {
                    (Ty::Poly(_, _, k), _) | (_, Ty::Poly(_, _, k)) => *k,
                    _ => Kind::Row,
                };
                return marker_needs_index_free(kind);
            }
            let what = match (a, e) {
                (Ty::Poly(_, n, _), Ty::Poly(_, m, _)) if n == m => {
                    format!("`??{n}` (written twice)")
                }
                (Ty::Poly(_, n, _), Ty::Poly(_, m, _)) => format!("`??{n}` and `??{m}`"),
                _ => unreachable!("guarded on two `Poly` operands"),
            };
            // The marker carries its kind, and the wording has to follow it:
            // an `??g` reported as a row sent a reader to the wrong sigil, and
            // `??r`'s sentence does not describe a phase at all.
            let kind = match (a, e) {
                (Ty::Poly(_, _, k), _) | (_, Ty::Poly(_, _, k)) => *k,
                _ => Kind::Row,
            };
            let (sigil, index, plain) = marker_words(kind);
            let tail = if kind == Kind::Phase {
                format!(
                    "Write `{plain}` where one {index} is meant, and keep `{sigil}` only for a \
                     parameter whose {index} is chosen at each mention"
                )
            } else {
                format!(
                    "Write `{plain}` where one {index} is meant, and keep `{sigil}` only for a \
                     parameter that must read a different {index} at each use"
                )
            };
            return Fail::kinded(
                crate::workspace::DiagKind::TypeMismatch,
                format!(
                    "{what} cannot unify: `{sigil}` is not a type variable but a marker saying \
                     `each use gets its own {index}`, so two occurrences are never the same \
                     {index}. {tail}"
                ),
            );
        }
        let join = |t: &Ty| matches!(t, Ty::Con("join", _));
        let plain = |t: &Ty| matches!(t, Ty::Row(..) | Ty::Empty);
        if (join(a) && plain(e)) || (plain(a) && join(e)) {
            // A join predicate reads two rows, so every column in it has to say
            // which one: `.<x` for the left input, `.>x` for the right. A plain
            // `.x` names neither, and mixing the two spellings in one predicate is
            // always a slip — the message names both so the fix is visible. (The
            // side-less case has its own message; see `rules::needs_side`.)
            return Fail::kinded(
                crate::workspace::DiagKind::JoinSide,
                "cannot mix join-side columns (`.<x`, `.>x`) with plain columns (`.x`)",
            );
        }
        let maybe = |t: &Ty| matches!(t, Ty::Con("maybe", _));
        // One side `bool` and the other `maybe bool` is the **condition** case,
        // and the generic `??` advice is wrong there: it answers "NULL means this
        // default", which decides which rows survive. Name the filters instead.
        let bool_vs_maybe_bool = |x: &Ty, y: &Ty| {
            let is_bool = |t: &Ty| matches!(t, Ty::Con("bool", z) if z.is_empty());
            let is_maybe_bool = |t: &Ty| matches!(t, Ty::Con("maybe", z) if matches!(z.first(), Some(b) if is_bool(b)));
            (is_bool(x) && is_maybe_bool(y)) || (is_maybe_bool(x) && is_bool(y))
        };
        // A `bool` and a `maybe bool` are the same condition at different
        // nullability, so "expected X, found Y" reads backwards whichever way the
        // two arrived: the user wrote a `maybe bool` and the position wants a
        // `bool`. Say that directly.
        if bool_vs_maybe_bool(a, e) {
            return Fail::kinded(
                crate::workspace::DiagKind::TypeMismatch,
                "a condition here must be a non-null `bool`, and this one is a \
                 `maybe bool`; use `whereTrue p` to keep the rows where it is TRUE, \
                 or `isTrue p` to read NULL as false",
            );
        }
        let hint = if maybe(a) != maybe(e) {
            "; only one side is nullable: `x ?? default` takes a `maybe`, `just x` makes one"
        } else {
            ""
        };
        Fail::kinded(
            crate::workspace::DiagKind::TypeMismatch,
            format!(
                "type mismatch: expected {}, found {}{hint}",
                self.show(e),
                self.show(a)
            ),
        )
    }
}

/// The three spellings a `??` marker's kind needs in a message: the marker
/// sigil, the index it quantifies, and the sigil that means one shared index.
fn marker_words(kind: Kind) -> (&'static str, &'static str, &'static str) {
    match kind {
        Kind::Phase => ("??g", "phase", "?g"),
        _ => ("??r", "row", "?r"),
    }
}

/// The rule a `??` parameter's argument has to meet, said where the argument was
/// written.
///
/// A marker is "a fresh index at each mention", so the value it receives cannot
/// carry an index of its own. The two indices need different sentences because
/// the fixes differ: a row argument can be made row-free, a phase argument can
/// only be a value whose phase is already fixed at `const` (a literal, or an
/// expression built from literals).
fn marker_needs_index_free(kind: Kind) -> Fail {
    let (marker, index, plain) = marker_words(kind);
    let what = match kind {
        Kind::Phase => {
            "this expression is available at one phase, so it cannot be passed to a `??g` \
             parameter: the marker means `a fresh phase at each mention`, and this value's \
             phase is already fixed"
        }
        _ => {
            "this expression reads a row, so it cannot be passed to a `??r` parameter: the \
             marker means `a fresh row at each mention`, and this value is tied to one row"
        }
    };
    Fail::kinded(
        crate::workspace::DiagKind::TypeMismatch,
        format!(
            "{what}. Pass a value that does not carry a {index} of its own (a literal, or an \
             expression built from literals), or write `{plain}` where one {index} is meant \
             instead of `{marker}`"
        ),
    )
}

/// Strip nested `maybe` wrappers: `maybe (maybe t)` is `maybe t`, so the innermost
/// non-`maybe` is what two `maybe`-headed types are really about.
///
/// The inverse direction is not needed: a `maybe` that is *unwrapped* on both
/// sides is simply compared as itself, because `maybe a` and `maybe b` only ever
/// meet in the `maybe`-headed arm.
fn peel_maybe(t: &Ty) -> Ty {
    let mut cur = t.clone();
    while let Ty::Con(name, args) = &cur {
        if *name != "maybe" || args.len() != 1 {
            break;
        }
        cur = args[0].clone();
    }
    cur
}

/// The two operands of a `joinOverlay`, when `t` is one.
fn overlay_parts(t: &Ty) -> Option<(Ty, Ty)> {
    match t {
        Ty::Stuck(RowOp::JoinOverlay, args) if args.len() == 2 => {
            Some((args[0].clone(), args[1].clone()))
        }
        _ => None,
    }
}
