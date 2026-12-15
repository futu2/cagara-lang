//! Speculative column probing for completion: one throwaway module input reused to ask what row a
//! cursor has.

use super::*;
use crate::db::{ModuleInput, SourceFile};
use crate::lower::parse_module;
use salsa::Setter;
use std::path::PathBuf;

/// Where the speculative probe module of [`Workspace::probe_fields`] is filed.
/// It is never rendered, saved, or looked up by path.
pub(super) const PROBE_PATH: &str = "<probe>";

impl Workspace {
    /// The columns the row at `PROBE_FIELD` is known to have, for `text` in
    /// place of the root's own text.
    ///
    /// Column completion has to check a hypothetical text (the one with a
    /// marker written where the cursor is) without disturbing the module graph
    /// the user is editing. It goes to a dedicated module input in *this*
    /// database rather than a separate workspace copy, which would build a
    /// whole new database and re-add every module — parsing the prelude and
    /// the file again for each keystroke typed after a `.`. Here only a probe
    /// module is parsed and checked, and the modules it imports are the ones
    /// already memoized for the real graph, so a probe costs one module check
    /// and leaves the live queries untouched.
    ///
    /// Takes `&mut self` because writing the probe's text is a write to this
    /// database, exactly like [`Workspace::set_source`]: a copy of the storage
    /// handle must not be used for that.
    pub fn probe_fields(&mut self, text: &str) -> Option<Vec<(String, String)>> {
        let root = self.inputs[self.root];
        let prelude = *root.prelude(&self.db);
        let imports = root.imports(&self.db).clone();
        let root_file = *root.file(&self.db);
        let base = root_file.base(&self.db).clone();
        let files = *root_file.files(&self.db);
        let generation = self.data_generation;
        let (file, input, previous_defs, previous_sources) = match &self.probe {
            Some(slot) if slot.generation == generation => (
                slot.file,
                slot.input,
                slot.defs.clone(),
                slot.def_sources.clone(),
            ),
            Some(slot) => (slot.file, slot.input, Vec::new(), Vec::new()),
            None => {
                let file = SourceFile::new(&self.db, text.to_string(), base.clone(), files);
                let input = ModuleInput::new(
                    &self.db,
                    self.modules.len(),
                    PathBuf::from(PROBE_PATH),
                    file,
                    prelude,
                    imports.clone(),
                    Vec::new(),
                );
                self.probe = Some(ProbeSlot {
                    file,
                    input,
                    defs: Vec::new(),
                    def_sources: Vec::new(),
                    generation,
                });
                (file, input, Vec::new(), Vec::new())
            }
        };
        // The root, and with it the imports a probe must see, may have changed
        // since the slot was made. Its directory too: a reader path is relative
        // to the file the probe is standing in for.
        if *input.prelude(&self.db) != prelude {
            input.set_prelude(&mut self.db).to(prelude);
        }
        if input.imports(&self.db).as_slice() != imports.as_slice() {
            input.set_imports(&mut self.db).to(imports);
        }
        if file.base(&self.db) != &base {
            file.set_base(&mut self.db).to(base);
        }
        if *file.files(&self.db) != files {
            file.set_files(&mut self.db).to(files);
        }
        if file.text(&self.db) != text {
            file.set_text(&mut self.db).to(text.to_string());
        }
        // Re-read the definitions of the probe text: only the one the marker
        // sits in is new, so the rest of the module keeps its checks.
        let mut parsed = parse_module(&self.db, file).clone();
        let refs = parsed.data_refs.clone();
        if self.load_refs(&refs) {
            parsed = parse_module(&self.db, file).clone();
        }
        let (defs, sources) =
            self.sync_defs(&previous_defs, &previous_sources, &parsed.module.defs, text);
        if defs != previous_defs {
            input.set_defs(&mut self.db).to(defs.clone());
        }
        if let Some(slot) = &mut self.probe {
            slot.defs = defs;
            slot.def_sources = sources;
            slot.generation = generation;
        }
        crate::check::probe_fields(&self.db, input)
    }
}
