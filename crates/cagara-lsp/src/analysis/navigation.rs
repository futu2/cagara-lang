//! Navigation and refactoring: go-to-definition, references, highlights, and rename across modules.

use super::positions::*;
use super::resolution::*;
use cagara_hir::workspace::{Binding, Workspace};
use lsp_types::{DocumentHighlightKind, Position, Range, TextEdit};
use std::path::PathBuf;

/// Where the name under the cursor is defined: file and range of the name
/// in each definition (several for an overload set), or the parameter of a
/// lambda. The prelude has no file, so its definitions are not returned.
pub fn definition(ws: &Workspace, pos: Position) -> Vec<(PathBuf, Range)> {
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let occs = occurrences(ws, ws.root);
    let Some(o) = p.offset(pos).and_then(|off| occ_at(&occs, off)) else {
        return vec![];
    };
    let (m, is) = match &o.target {
        Target::Local(at) => {
            let root = &ws.modules[ws.root];
            return vec![(
                root.path.clone(),
                root_range(&p, *at, *at + (o.end - o.start)),
            )];
        }
        Target::Global(Binding::Def(m, i)) => (*m, vec![*i]),
        Target::Global(Binding::Overloads(m, is)) => (*m, is.clone()),
        Target::Global(_) => return vec![],
    };
    if m == 0 {
        return vec![];
    }
    let md = &ws.modules[m];
    let mp = Positions::new(&md.text);
    is.iter()
        .map(|&i| {
            let d = &md.module.defs[i];
            let start = d.span.start as usize;
            let range = Range {
                start: mp.position(start),
                end: mp.position(start + d.name.len()),
            };
            (md.path.clone(), range)
        })
        .collect()
}

/// Every reference in any module reachable from any of `roots`.
///
/// A *reference* is not the question `highlights` answers: that one is defined
/// per document, by `textDocument/documentHighlight`. A definition used from
/// three files has three uses, and an editor's "find all references" that listed
/// only the one it was asked from would be quietly wrong — it does not error, it
/// shows a short list.
///
/// The `roots` are the documents an editor has open. With only the root, the
/// search covers what the cursor's own file imports; a definition in a library
/// does not import the files that use it, so from the definition's file that
/// search cannot see a single use. The server passes every open document, which
/// is the only set it knows about, and the union is what makes "find all
/// references" answer for the project rather than for the tab.
///
/// The target is resolved once, from the cursor's own file, and then looked for
/// in every reachable module. Each module's offsets are its own, so each is
/// converted with its own `Positions`; a shared offset across two texts would
/// point at unrelated text and still return a plausible range.
pub fn references_across(
    ws: &Workspace,
    roots: &[usize],
    pos: Position,
    include_declaration: bool,
) -> Vec<(PathBuf, Range)> {
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let root_occs = occurrences(ws, ws.root);
    let Some(target) = p
        .offset(pos)
        .and_then(|off| occ_at(&root_occs, off))
        .map(|o| o.target.clone())
    else {
        return Vec::new();
    };
    // A lambda parameter is identified by the byte offset where it is bound, and an
    // offset means nothing outside its own text: two files can bind a parameter at
    // the same byte and a cross-file match would report one as a reference to the
    // other. So a local is looked for in the cursor's file only, which is also the
    // only place it can appear.
    let cross_file = matches!(target, Target::Global(_));
    let mut out = Vec::new();
    for (m, reachable) in reachable_union(ws, roots).into_iter().enumerate() {
        if !reachable || (!cross_file && m != ws.root) {
            continue;
        }
        let md = &ws.modules[m];
        let mp = Positions::new(&md.text);
        for o in occurrences(ws, m) {
            if o.target != target || (!include_declaration && o.decl) {
                continue;
            }
            out.push((md.path.clone(), root_range(&mp, o.start, o.end)));
        }
    }
    out
}

/// The modules reachable from any one of `roots`, each once.
///
/// A union rather than a single traversal: every open document is a root, and a
/// library is reachable from the documents that import it but not the other way
/// round.
pub(super) fn reachable_union(ws: &Workspace, roots: &[usize]) -> Vec<bool> {
    let mut seen = vec![false; ws.modules.len()];
    for &r in roots {
        if r >= ws.modules.len() {
            continue;
        }
        for (i, ok) in ws.modules_reachable_from(r).into_iter().enumerate() {
            seen[i] |= ok;
        }
    }
    seen
}

/// What `textDocument/rename` would change, or why it will not.
///
/// The refusals are part of the answer rather than an empty list, because an empty
/// edit set and "this name cannot be renamed" are different things to an editor: the
/// first says the file is already right, the second says nothing was attempted. A
/// rename that silently did nothing would leave the user believing it worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rename {
    /// Edits per file. Every entry has at least one edit.
    Edits(Vec<(PathBuf, Vec<TextEdit>)>),
    /// A sentence to show the user. Always says *why*, because the cursor landing
    /// on a column and on a definition look identical from the outside.
    Refused(String),
}

/// The name under the cursor, if it is one this server will rename.
///
/// `textDocument/prepareRename` uses this to decide whether to put the editor into
/// rename mode at all: a column name, a literal or the space between two tokens is
/// not a rename target, and the honest answer is a range or a refusal.
pub fn prepare_rename(ws: &Workspace, pos: Position) -> Result<Range, String> {
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let occs = occurrences(ws, ws.root);
    let o = p
        .offset(pos)
        .and_then(|off| occ_at(&occs, off))
        .ok_or_else(|| {
            "there is no name here to rename: this is a column, a literal or a \
             punctuation mark, and none of them is bound to anything"
                .to_string()
        })?;
    check_renamable(&o.target)?;
    Ok(root_range(&p, o.start, o.end))
}

/// Why `target` cannot be renamed, or `Ok` when it can.
///
/// The prelude is the one interesting refusal. `sum` is a name the *language*
/// defines, and it lives in a file the user does not have: rewriting every use of it
/// in their program would break those uses, not rename the definition. The message
/// says so, because "no" without a reason reads like a bug.
pub(super) fn check_renamable(target: &Target) -> Result<(), String> {
    match target {
        // The prelude is module 0 (`Workspace::empty` adds it first), which is the
        // same test `definition` uses to keep prelude definitions out of its answer.
        Target::Global(Binding::Def(0, _) | Binding::Overloads(0, _)) => Err(
            "this name is defined by the prelude, in a file you do not have; \
                 give it a name of your own instead of renaming the language's"
                .to_string(),
        ),
        Target::Global(Binding::Def(..) | Binding::Overloads(..) | Binding::Module(_)) => Ok(()),
        Target::Local(_) => Ok(()),
    }
}

/// Rename the name under the cursor, everywhere it means that name, in every
/// module reachable from any of `roots`.
///
/// The edit set is `references_across` with declarations included: a
/// definition's own name is one of its occurrences, so renaming a definition
/// rewrites the declaration and every use together. Doing it any other way — a
/// rename that left the definition alone — would produce two names that do not
/// resolve to each other.
///
/// A local is looked for in its own file only, for the reason `references_across`
/// gives: the identity of a lambda parameter is a byte offset, and an offset is
/// only meaningful in one text.
///
/// The `roots` matter for the same reason as in `references_across`, and the
/// same fix applies: renaming a definition from its own file used to rewrite the
/// declaration and miss every importer, because the definition's file does not
/// import its users. The edit set looked complete and stopped the project from
/// resolving.
pub fn rename_across(ws: &Workspace, roots: &[usize], pos: Position, new_name: &str) -> Rename {
    if let Err(why) = valid_new_name(new_name) {
        return Rename::Refused(why);
    }
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let occs = occurrences(ws, ws.root);
    let Some(o) = p.offset(pos).and_then(|off| occ_at(&occs, off)) else {
        return Rename::Refused(
            "there is no name here to rename: this is a column, a literal or a \
             punctuation mark, and none of them is bound to anything"
                .to_string(),
        );
    };
    if let Err(why) = check_renamable(&o.target) {
        return Rename::Refused(why);
    }
    let target = o.target.clone();
    // The name being replaced, for the collision check below.
    let old_name = &text[o.start..o.end];
    if old_name == new_name {
        // Not a refusal, but not an edit either: the file already says what was
        // asked for.
        return Rename::Edits(Vec::new());
    }
    if let Err(why) = not_captured(ws, &target, new_name) {
        return Rename::Refused(why);
    }
    let cross_file = matches!(target, Target::Global(_));
    let mut out: Vec<(PathBuf, Vec<TextEdit>)> = Vec::new();
    for (m, reachable) in reachable_union(ws, roots).into_iter().enumerate() {
        if !reachable || (!cross_file && m != ws.root) {
            continue;
        }
        let md = &ws.modules[m];
        let mp = Positions::new(&md.text);
        let edits: Vec<TextEdit> = occurrences(ws, m)
            .into_iter()
            .filter(|x| x.target == target)
            .map(|x| TextEdit {
                range: root_range(&mp, x.start, x.end),
                new_text: new_name.to_string(),
            })
            .collect();
        if !edits.is_empty() {
            out.push((md.path.clone(), edits));
        }
    }
    Rename::Edits(out)
}

/// `new_name` has to be one name, spelled the way this language spells names.
///
/// The check is the *lexer's*, not a re-implemented character class: a name is valid
/// exactly when lexing it produces one `Ident` whose text is the whole input. That
/// keeps the rule in one place, and it rejects `a b`, `1x`, `a.b` and `""` without
/// this function having an opinion about any of them.
pub(super) fn valid_new_name(new_name: &str) -> Result<(), String> {
    if new_name.is_empty() {
        return Err("a name cannot be empty".to_string());
    }
    let lexed: Vec<_> = cagara_syntax::lexer::lex(new_name)
        .into_iter()
        .filter(|l| !l.kind.is_trivia())
        .collect();
    match lexed.as_slice() {
        [one] if one.kind == cagara_syntax::lexer::Token::Ident && one.text == new_name => Ok(()),
        _ => Err(format!(
            "`{new_name}` is not a name: a name starts with a letter or `_` and \
             continues with letters, digits and `_`"
        )),
    }
}

/// Would `new_name` mean something else where the edit lands?
///
/// A rename that introduces a second meaning for a name does not fail — it changes
/// what the program does, quietly. The two ways that happens here are a definition
/// whose new name is already taken in the same module, and a lambda parameter whose
/// new name is already a definition or another parameter in scope. Both are refused
/// rather than resolved, because the right answer depends on which the user meant.
pub(super) fn not_captured(ws: &Workspace, target: &Target, new_name: &str) -> Result<(), String> {
    match target {
        Target::Global(Binding::Def(m, _) | Binding::Overloads(m, _)) => {
            let md = &ws.modules[*m];
            match md.scope.get(new_name) {
                None => Ok(()),
                // A prelude name is in scope here without being in this file, and
                // shadowing one is a different decision from colliding with a
                // definition of the user's own. Saying which is which is the
                // difference between an instruction and a guess.
                Some(Binding::Def(0, _) | Binding::Overloads(0, _)) => Err(format!(
                    "`{new_name}` is the prelude's name for something else; picking it \
                     would shadow the language's definition here"
                )),
                Some(_) => Err(format!(
                    "`{new_name}` already names something in this file; pick a name that \
                     is not in use, or rename that one first"
                )),
            }
        }
        // A parameter may take any name that is not already bound where it is used.
        // The lambda's scope is `[binding offset, scope_end)`, so a *different* target
        // spelled `new_name` inside it would be captured by the new binding and the
        // program would silently mean something else.
        Target::Local(at) => {
            let text = &ws.modules[ws.root].text;
            let occs = occurrences(ws, ws.root);
            let Some(bind) = occs
                .iter()
                .find(|o| o.decl && o.target == Target::Local(*at))
            else {
                return Ok(());
            };
            let captured = occs.iter().any(|o| {
                o.target != Target::Local(*at)
                    && o.start >= bind.start
                    && o.end <= bind.scope_end
                    && &text[o.start..o.end] == new_name
            });
            if captured {
                Err(format!(
                    "`{new_name}` already means something inside this lambda; the \
                     parameter would take over its uses"
                ))
            } else {
                Ok(())
            }
        }
        Target::Global(Binding::Module(_)) => Ok(()),
    }
}

/// Occurrences in the root file of the name under the cursor; binding
/// sites are `WRITE`, uses `READ`.
pub fn highlights(ws: &Workspace, pos: Position) -> Vec<(Range, DocumentHighlightKind)> {
    let text = &ws.modules[ws.root].text;
    let p = Positions::new(text);
    let occs = occurrences(ws, ws.root);
    let Some(o) = p.offset(pos).and_then(|off| occ_at(&occs, off)) else {
        return vec![];
    };
    occs.iter()
        .filter(|x| x.target == o.target)
        .map(|x| {
            let kind = if x.decl {
                DocumentHighlightKind::WRITE
            } else {
                DocumentHighlightKind::READ
            };
            (root_range(&p, x.start, x.end), kind)
        })
        .collect()
}
