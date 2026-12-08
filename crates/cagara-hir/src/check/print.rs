//! [`Checker`] type printing, used by diagnostics and hover.
//!
//! Split out of the single `check.rs` for readability only: whole items and
//! whole `Checker` methods were moved, and no logic was changed.

use super::*;

impl<'w> Checker<'w> {
    // ── printing ───────────────────────────────────────────────────────────

    pub(crate) fn show(&self, t: &Ty) -> String {
        let t = self.zonk(t);
        Printer::default().ty(&t, 0)
    }

    pub(crate) fn show_scheme(&mut self, s: &Scheme) -> String {
        // A helper's column requirements are part of what its type *says*:
        // `adult = .age >= 18` needs a row with `age`, and printing only
        // `expr ?a ?b bool` hides the one fact a caller has to satisfy. The
        // requirements are deferred constraints rather than a closed row (that
        // is what keeps the subject's column order), so they are rendered onto
        // the row variable they constrain here, at the printer, without putting
        // the fields back into the type the unifier works with.
        let mut rows: HashMap<u32, Vec<(String, Ty)>> = HashMap::new();
        for constraint in &s.cons {
            if let Cons::Field {
                label,
                value,
                row: Ty::Gen(k),
                ..
            } = constraint
            {
                let fields = rows.entry(*k).or_default();
                if !fields.iter().any(|(name, _)| name == label) {
                    fields.push((label.clone(), value.clone()));
                }
            }
        }
        let mut p = Printer {
            gens: s.gens.iter().map(|g| g.name.clone()).collect(),
            rows,
            ..Printer::default()
        };
        let ty = p.ty(&s.ty, 0);
        // A note is useful when the inferred scalar result itself is still
        // open. If the enclosing type already settled it (for example a
        // comparison inferred as `bool`), listing an alternative candidate
        // result would contradict the type the scheme actually exports.
        if !scheme_result_has_open_value(&s.ty) {
            return ty;
        }
        let mut notes = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for constraint in &s.cons {
            let Cons::Overload {
                name,
                module,
                cands,
                target,
                ..
            } = constraint
            else {
                continue;
            };
            // The residual constraint stores candidate ids plus the common
            // shape. Filter against that shape so the note reflects only
            // candidates that can still satisfy this scheme.
            let target = self.inst(target, &mut HashMap::new(), &s.gens);
            let fitting = self.fitting(*module, cands, &target);
            let mut results = Vec::new();
            let mut all_expr_results = true;
            for candidate in fitting {
                let scheme = self.cand_scheme(*module, candidate);
                let mut result = &scheme.ty;
                while let Ty::Fun(_, next) = result {
                    result = next;
                }
                let scalar = match result {
                    Ty::Con("expr", args) if args.len() == 3 => &args[2],
                    other => {
                        all_expr_results = false;
                        other
                    }
                };
                let mut candidate_printer = Printer {
                    gens: scheme.gens.iter().map(|g| g.name.clone()).collect(),
                    ..Printer::default()
                };
                let rendered = candidate_printer.ty(scalar, 0);
                if !results.contains(&rendered) {
                    results.push(rendered);
                }
            }
            // A residual overload with one observable result type does not
            // explain an otherwise-open result variable, so it is not useful
            // noise in a type report. More than one result is exactly the
            // information a reader needs to understand the open scheme.
            if results.len() < 2 {
                continue;
            }
            let alternatives = results.join(" | ");
            let label = if all_expr_results {
                "possible scalar results"
            } else {
                "possible results"
            };
            if seen.insert((name.clone(), alternatives.clone())) {
                notes.push(format!(
                    "unresolved overload `{name}`; {label}: {alternatives}"
                ));
            }
        }
        if notes.is_empty() {
            ty
        } else {
            format!("{ty} [{}]", notes.join("; "))
        }
    }
}

/// Whether the final result has an unresolved scalar value slot.
///
/// The row and phase indices of `Expr` are intentionally open in many useful
/// schemes; those do not make the operator's scalar result unclear. Only the
/// value position determines whether listing residual overload results helps.
fn scheme_result_has_open_value(t: &Ty) -> bool {
    let mut result = t;
    while let Ty::Fun(_, next) = result {
        result = next;
    }
    match result {
        Ty::Con("expr", args) if args.len() == 3 => contains_open_type(&args[2]),
        other => contains_open_type(other),
    }
}

fn contains_open_type(t: &Ty) -> bool {
    match t {
        Ty::Var(_) | Ty::Rigid(..) | Ty::Gen(_) => true,
        Ty::Con(_, args) => args.iter().any(contains_open_type),
        Ty::Fun(a, b) => contains_open_type(a) || contains_open_type(b),
        Ty::Row(fields, tail) => {
            fields.iter().any(|(_, value)| contains_open_type(value)) || contains_open_type(tail)
        }
        Ty::MapKey(mapper, row) => contains_open_type(mapper) || contains_open_type(row),
        Ty::Stuck(_, args) => args.iter().any(contains_open_type),
        Ty::KeyAffix(..) | Ty::Sym(_) | Ty::Nat(_) | Ty::Empty | Ty::Poly(..) => false,
    }
}

#[derive(Default)]
pub(crate) struct Printer {
    names: HashMap<u32, String>,
    /// Signature names of a scheme's `Gen` variables; others get fresh names.
    gens: Vec<Option<String>>,
    gen_names: HashMap<u32, String>,
    /// Deferred column requirements on a row variable, rendered as the open
    /// row they describe. Keyed by `Gen`; empty for diagnostics, which have no
    /// scheme to read the constraints from.
    rows: HashMap<u32, Vec<(String, Ty)>>,
}

impl Printer {
    /// The name of a scheme's quantified variable `k`, without the sigil.
    fn gen(&mut self, k: u32) -> String {
        if let Some(n) = self.gens.get(k as usize).cloned().flatten() {
            return n.trim_start_matches('?').to_string();
        }
        let n = self.names.len() + self.gen_names.len();
        self.gen_names
            .entry(k)
            .or_insert_with(|| var_name(n))
            .clone()
    }

    pub(crate) fn var(&mut self, v: u32) -> String {
        let n = self.names.len() + self.gen_names.len();
        self.names.entry(v).or_insert_with(|| var_name(n)).clone()
    }

    /// `prec`: 0 = top, 1 = function argument, 2 = constructor argument.
    pub(crate) fn ty(&mut self, t: &Ty, prec: u8) -> String {
        let paren = |s: String, need: bool| if need { format!("({s})") } else { s };
        match t {
            // A type variable is printed with the `?` sigil, so a type the
            // compiler shows can be pasted back into a signature: `maybe ?a`
            // parses, `maybe a` does not (a bare name is a constructor).
            Ty::Var(v) => format!("?{}", self.var(*v)),
            Ty::Rigid(_, n) => format!("?{n}"),
            // Printed with both sigils: `??r` is what parses back, and the extra
            // `?` is the whole difference a reader has to see.
            Ty::Poly(_, n, _) => format!("??{n}"),
            Ty::Sym(s) => format!("{s:?}"),
            Ty::Nat(n) => n.to_string(),
            // A scheme's quantified variable carries the `?` too, for the same
            // reason: the printed signature is meant to be paste-able. The name
            // is stored without the sigil so the two sources of a name — a
            // signature's own `?r` and a generated one — agree.
            Ty::Gen(k) if self.rows.contains_key(k) => {
                // Fields first, then the tail's name: that is the order the old
                // `{ field | ?tail }` row allocated its variables, so a printed
                // scheme keeps the names it had before the requirement became
                // deferred.
                let fields: Vec<String> = self.rows[k]
                    .clone()
                    .iter()
                    .map(|(n, v)| format!("{n} = {}", self.ty(v, 0)))
                    .collect();
                let name = self.gen(*k);
                format!("{{ {} | ?{name} }}", fields.join(", "))
            }
            Ty::Gen(k) => format!("?{}", self.gen(*k)),
            // A `symbol ?k` parameter: print the surface form, not the internal
            // marker, so a helper's signature reads the way it is written.
            Ty::Con(n @ "keyLabel", args) if args.len() == 1 => {
                format!("symbol {}", self.ty(&args[0], 2))
            }
            // The label-driven mappers are spelled `prependSym k` / `appendSym k`
            // at the source; the internal names would leak a representation
            // detail into a signature.
            Ty::Con(n @ ("labelPrefix" | "labelSuffix"), args) if args.len() == 1 => {
                let surface = if *n == "labelPrefix" {
                    "prependSym"
                } else {
                    "appendSym"
                };
                format!("{surface} {}", self.ty(&args[0], 2))
            }
            Ty::Empty => "{}".into(),
            Ty::Row(fs, tail) => {
                let body: Vec<String> = fs
                    .iter()
                    .map(|(k, v)| format!("{k} = {}", self.ty(v, 0)))
                    .collect();
                match &**tail {
                    Ty::Empty => format!("{{ {} }}", body.join(", ")),
                    t => format!("{{ {} | {} }}", body.join(", "), self.ty(t, 0)),
                }
            }
            // The row formers, spelled the way the language spells them —
            // application by juxtaposition, so the printed signature can be
            // pasted back into a file. They used to print `merge(a, b)`, which is
            // not this language's syntax at all: `f : query ?a -> query
            // merge(?a, { value = int })` was a *syntax error*, so `--types` and
            // the diagnostics were telling a reader to write something that does
            // not parse.
            //
            // Each is parenthesized as an *argument*, because juxtaposition is
            // greedy: `query removeKey "a" ?r` reads as `query` applied to three
            // things, and the parser says so ("`query` takes 1 type argument(s),
            // got 3"). `query (removeKey "a" ?r)` is the spelling that reads back.
            Ty::MapKey(km, row) => {
                // Print the term as written. The *inner* row is already the
                // renamed row once it has been stored, so applying the mapper
                // again here would double-apply it (`u_u_id`). Reducing is the
                // store's job, not the printer's.
                let s = format!("keyMap {} {}", self.ty(km, 2), self.ty(row, 2));
                paren(s, prec >= 2)
            }
            Ty::Fun(a, b) => {
                let s = format!("{} -> {}", self.ty(a, 1), self.ty(b, 0));
                paren(s, prec >= 1)
            }
            // A stuck row operation prints as the function applied to its
            // operands, so a type the compiler shows names the operation the
            // reader wrote rather than a state they cannot see.
            Ty::Stuck(op, args) => {
                let mut s = match op {
                    crate::check::ty::RowOp::Merge => "merge".to_string(),
                    crate::check::ty::RowOp::JoinOverlay => "joinOverlay".to_string(),
                    crate::check::ty::RowOp::MapValue => "mapValue".to_string(),
                    crate::check::ty::RowOp::Remove => "removeKey".to_string(),
                    crate::check::ty::RowOp::Present => "present".to_string(),
                };
                for a in args {
                    s.push(' ');
                    s.push_str(&self.ty(a, 2));
                }
                paren(s, prec >= 2)
            }
            // `expr <phase> <row> <value>` — all three slots, in that order.
            //
            // The phase used to be *hidden*: a type with the aggregate phase
            // printed as `expr agg expr ?g ?r int`, which is the nested spelling the
            // language no longer accepts. Printing it that way meant `--types`
            // told a reader to write something that would not parse.
            Ty::Con("expr", a) if a.len() == 3 => {
                let s = format!(
                    "expr {} {} {}",
                    self.ty(&a[0], 2),
                    self.ty(&a[1], 2),
                    self.ty(&a[2], 2)
                );
                paren(s, prec >= 2)
            }
            // A key affix prints as its constructor applied to the literal, so
            // `keyMap (prefix "u_") r` reads back the way it was written.
            Ty::KeyAffix(n, s) => {
                let short = match n.strip_prefix("KeyMap").unwrap_or(n) {
                    "Prefix" => "prefix",
                    "Suffix" => "suffix",
                    other => other,
                };
                paren(format!("{short} {s:?}"), prec >= 2)
            }
            // A zero-argument marker is kept for compatibility with older
            // schemes; new directional signatures always carry one witness.
            Ty::Con("KeyMapId", args) if args.is_empty() => "id".into(),
            Ty::Con("KeyMapCompose", args) if args.len() == 2 => {
                let f = self.ty(&args[0], 2);
                let g = self.ty(&args[1], 2);
                paren(format!("compose {f} {g}"), prec >= 2)
            }
            Ty::Con(n, args) if args.is_empty() => n.to_string(),
            Ty::Con(n, args) => {
                let args: Vec<String> = args.iter().map(|a| self.ty(a, 2)).collect();
                paren(format!("{n} {}", args.join(" ")), prec >= 2)
            }
        }
    }
}

fn var_name(n: usize) -> String {
    if n < 26 {
        ((b'a' + n as u8) as char).to_string()
    } else {
        format!("t{n}")
    }
}
