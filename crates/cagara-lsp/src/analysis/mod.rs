//! Diagnostics, hover, definitions, references, highlights, symbols,
//! completion, and formatting for the root file of a workspace. Names are resolved on the
//! AST, so a lambda parameter shadows a top-level name of the same spelling.
//! LSP positions count UTF-16 code units; the workspace uses byte offsets.
//!
//! The implementation is split by feature: `diagnostics`, `hover`,
//! `navigation`, `tokens`, `symbols`, `completion`, `actions`, `hints` and
//! `format`, over the shared `positions` mapping and `resolution` occurrence
//! index.

mod actions;
mod completion;
mod diagnostics;
mod format;
mod hints;
mod hover;
mod navigation;
mod positions;
mod resolution;
mod symbols;
mod tokens;

pub use actions::{code_actions, Fix};
pub use completion::completion;
pub(crate) use diagnostics::diagnostic_code;
pub use diagnostics::{diagnostics_with, Report};
pub use format::format;
pub use hints::type_hints;
pub use hover::{hover, signature_help};
pub use navigation::{
    definition, highlights, prepare_rename, references_across, rename_across, Rename,
};
#[cfg(test)]
pub(crate) use positions::Positions;
pub use symbols::{symbols, workspace_symbols_across};
pub use tokens::{encode_tokens, folding_ranges, semantic_tokens, Token, TOKEN_TYPES};

#[cfg(test)]
mod tests;
