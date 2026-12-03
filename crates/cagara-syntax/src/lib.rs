//! Lossless syntax tree and parser for Cagara.
//!
//! Every byte a user types is either lexed into a token or kept as trivia, so
//! a file always has a tree to work on — including one that failed to parse.
//! That makes this crate's input untrusted in the ordinary sense: it is
//! whatever is on disk or in an editor buffer, and it must not be able to
//! panic. The lints below are how the crate keeps that promise: an `unwrap`
//! or a slice index here is a bug report from the future, not a shortcut.
//!
//! Each remaining `#[allow]` is paired with the invariant that licenses it;
//! where the invariant was a guess rather than a proof, the code was
//! rewritten instead.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

pub mod ast;
pub mod docs;
pub mod lexer;
pub mod ops;
pub mod parser;
pub mod syntax_kind;

pub use ops::{op_name, ops, Fixity, Ops};
pub use parser::{parse, parse_with, Parse, ParseError, ParseErrorKind};
pub use syntax_kind::SyntaxKind;

/// The built-in prelude, as one source string.
///
/// The prelude is written as several files by topic (`prelude/core.cagara`,
/// `prelude/query.cagara`, …), and this is the one place that fixes their
/// order. The checker parses and checks the joined text as **one** module, so
/// a definition in a later file may use a name from an earlier one, and a name
/// may be defined in only one file.
///
/// This constant is the single source of truth for the text: `cagara-hir`'s
/// `PRELUDE_SRC` is this value, and the formatter and the end-to-end tests read
/// it from here too. A new prelude file is added to this list and nowhere else.
/// `cagara-hir`'s `prelude_split` test holds the list and the directory to each
/// other, so a file that is not listed is a build failure rather than a
/// silently missing definition.
pub const PRELUDE_SRC: &str = concat!(
    include_str!("../../../prelude/core.cagara"),
    "\n",
    include_str!("../../../prelude/query.cagara"),
    "\n",
    include_str!("../../../prelude/join.cagara"),
    "\n",
    include_str!("../../../prelude/aggregate.cagara"),
    "\n",
    include_str!("../../../prelude/scalar.cagara"),
    "\n",
    include_str!("../../../prelude/text.cagara"),
    "\n",
    include_str!("../../../prelude/math.cagara"),
    "\n",
    include_str!("../../../prelude/cast.cagara"),
    "\n",
    include_str!("../../../prelude/date.cagara"),
    "\n",
    include_str!("../../../prelude/shorthand.cagara")
);

/// Strip a leading UTF-8 byte-order mark.
///
/// A BOM is transport metadata, not source text: editors on Windows add one,
/// and every diagnostic should point at the code rather than three bytes before
/// it. The lexer does not accept it, so callers that receive arbitrary file
/// contents (the workspace, the formatter) strip it once at the boundary.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

pub type SyntaxNode = rowan::SyntaxNode<CagaraLanguage>;
pub type SyntaxToken = rowan::SyntaxToken<CagaraLanguage>;
pub type SyntaxElement = rowan::SyntaxElement<CagaraLanguage>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CagaraLanguage {}

impl rowan::Language for CagaraLanguage {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> Self::Kind {
        SyntaxKind::from(raw.0)
    }

    fn kind_to_raw(kind: Self::Kind) -> rowan::SyntaxKind {
        rowan::SyntaxKind(kind.into())
    }
}
