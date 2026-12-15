//! Workspace-owned compile-cache reuse: per-root compilation results and reachability-based
//! invalidation across edits.

use super::diag::*;
use super::*;
use crate::compile::Compilation;
use crate::incremental::CachedCompilation;

impl Workspace {
    /// Drop every compilation that can see `m`, keeping nothing for reuse.
    ///
    /// A data edit changes an expanded body without changing the definition's
    /// source text, and the reuse proof (`DefinitionFacts`) is built from that
    /// text and the checker's facts — neither of which sees a literal. Reuse
    /// would therefore hand back the old rows. A data edit is rare and a full
    /// rebuild of the roots that read the file is the honest price.
    pub(super) fn invalidate_compile_caches_hard(&mut self, m: usize) {
        let stale: Vec<usize> = (0..self.modules.len())
            .filter(|&root| self.reaches(root, m))
            .collect();
        let mut cache = self.compile_cache.borrow_mut();
        let mut previous = self.previous_compile_cache.borrow_mut();
        for root in stale {
            cache.remove(&root);
            previous.remove(&root);
            self.needs_publish.insert(root);
        }
    }
}

impl Workspace {
    pub(crate) fn compilation_cache(&self) -> Option<Compilation> {
        self.compile_cache
            .borrow()
            .get(&self.root)
            .map(|cached| cached.compilation.clone())
    }
}

impl Workspace {
    pub(crate) fn compilation_diagnostics(&self) -> Option<Vec<Diag>> {
        self.compile_cache
            .borrow()
            .get(&self.root)
            .map(|cached| cached.compilation.diagnostics.clone())
    }
}

impl Workspace {
    pub(crate) fn set_compilation_cache(&self, compilation: CachedCompilation) {
        self.compile_cache
            .borrow_mut()
            .insert(self.root, compilation);
    }
}

impl Workspace {
    pub(crate) fn take_previous_compilation(&self) -> Option<CachedCompilation> {
        self.previous_compile_cache.borrow_mut().remove(&self.root)
    }
}

impl Workspace {
    /// Drop the compilation of every root that can see module `m`.
    ///
    /// A root that cannot reach `m` — a document in another file that imports
    /// none of the same modules — is unaffected by the edit, so its cached
    /// compilation is still exactly right and is kept. The dropped entries are
    /// retained as *previous* compilations, which is what lets the compiler
    /// reuse the definitions an edit did not touch.
    pub(super) fn invalidate_compile_caches(&mut self, m: usize) {
        let stale: Vec<usize> = self
            .compile_cache
            .borrow()
            .keys()
            .copied()
            .filter(|&root| self.reaches(root, m))
            .collect();
        if stale.is_empty() {
            return;
        }
        let mut cache = self.compile_cache.borrow_mut();
        let mut previous = self.previous_compile_cache.borrow_mut();
        for root in stale {
            if let Some(cached) = cache.remove(&root) {
                previous.insert(root, cached);
            }
            // The document that owns this root is exactly the document whose
            // published diagnostics no longer hold: they were computed from the
            // compilation that has just been dropped.
            self.needs_publish.insert(root);
        }
    }
}

impl Workspace {
    /// Whether module `from` is `target` or (transitively) imports it.
    pub(super) fn reaches(&self, from: usize, target: usize) -> bool {
        self.modules_reachable_from(from)[target]
    }
}
