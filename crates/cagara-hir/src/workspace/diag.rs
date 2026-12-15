//! Diagnostic data and rendering: the public diagnostic types, stable kinds, and the helpers that
//! build a diagnostic from source offsets.

use super::*;
use crate::lower::ParsedModule;
use cagara_syntax::ast::{Span, TypeExpr};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use unicode_width::UnicodeWidthChar;

/// How serious a diagnostic is.
///
/// Only two levels, because a third would be a code that can be ignored
/// differently from another, and the language does not have that notion. A
/// warning is something the program *means* — the query compiles and returns
/// what its types say — but that the reader probably wants to know about;
/// nothing in the build treats it as a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Severity {
    /// The build fails.
    #[default]
    Error,
    /// The build succeeds; the diagnostic is reported anyway.
    Warning,
}

impl Severity {
    /// The word used in the printed form and in `check --json`.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// One rewrite a diagnostic offers.
///
/// The checker knows which span is wrong and what should be written there; the
/// editor holds the characters at that span. So an edit is *data* — a span plus
/// what to do with it — and the language server turns it into the text edit the
/// client applies. `Retoken` is the one that needs the text: it rewrites each
/// occurrence of a token inside a span (`.<id` inside a join predicate).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SuggestionEdit {
    /// Write `before` at the span's start and `after` at its end: `(` … `)`.
    Surround {
        span: Span,
        before: String,
        after: String,
    },
    /// Replace every occurrence of `from` inside the span with `to`.
    Retoken {
        span: Span,
        from: String,
        to: String,
    },
}

/// A fix the reader can apply in one action.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Suggestion {
    pub title: String,
    pub edits: Vec<SuggestionEdit>,
}

impl Suggestion {
    pub fn new(title: impl Into<String>, edits: Vec<SuggestionEdit>) -> Self {
        Suggestion {
            title: title.into(),
            edits,
        }
    }
}

/// What kind of mistake a diagnostic is: its machine-readable identity.
///
/// The *message* is the language's wording and is meant to change as the wording
/// improves. A client that filters, links or counts on a diagnostic needs an identity
/// that does not move when a sentence is reworded, so the kind is carried on the
/// diagnostic rather than inferred by matching the message text.
///
/// That inference is what this replaced: the language server derived its `code` by
/// searching the message for substrings (`"type mismatch"` → `type-mismatch`), which
/// made an edit to the wording a silent change to machine-readable behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiagKind {
    /// A column the row does not have.
    UnknownColumn,
    /// A name or a type the language does not have.
    UnknownName,
    /// Two types that do not unify.
    TypeMismatch,
    /// An overload set with no fitting candidate, or a use that fits several.
    Overload,
    /// An expression where a condition (`bool`) was needed.
    NotACondition,
    /// An aggregate or a window function where one cannot go.
    AggregatePlacement,
    /// A join-side column (`.<x`, `.>x`) where it means nothing.
    JoinSide,
    /// A token the grammar does not accept.
    Syntax,
    /// A definition that refers to itself.
    Recursion,
    /// A construct the target cannot express: the SQL lowering's refusals, and
    /// the ones that are about the target's dialect rather than the program.
    Lowering,
    /// A **documented limit** of the implementation was reached: the program is
    /// well formed and the compiler is not broken, it simply cannot build
    /// something this deep or this large.
    ///
    /// Its own kind rather than [`DiagKind::Other`], because the two ask a reader
    /// for opposite things. Every other kind names a mistake in the *program*,
    /// and the fix is an edit; this one names the edge of what the compiler
    /// covers, and the fix is to write the query differently or to raise the
    /// limit. A client that groups failures for a human needs to tell those apart,
    /// and so does a CI job deciding whether to file a bug.
    Limit,
    /// A failure that is none of the above. The catch-all, so that a kind is
    /// always known and a caller never has to guess.
    #[default]
    Other,
}

impl DiagKind {
    /// The stable slug a client sees.
    ///
    /// These strings are the ones the language server published before the kind
    /// existed (derived by matching the message text), so a client that filters
    /// on them keeps working.
    pub fn code(self) -> &'static str {
        match self {
            DiagKind::UnknownColumn => "unknown-column",
            DiagKind::UnknownName => "unknown-name",
            DiagKind::TypeMismatch => "type-mismatch",
            DiagKind::Overload => "overload",
            DiagKind::NotACondition => "not-a-condition",
            DiagKind::AggregatePlacement => "aggregate-placement",
            DiagKind::JoinSide => "join-side",
            DiagKind::Syntax => "syntax",
            DiagKind::Recursion => "recursion",
            DiagKind::Lowering => "lowering",
            DiagKind::Limit => "limit",
            DiagKind::Other => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Diag {
    /// Whether this fails the build or only informs it.
    pub severity: Severity,
    /// What kind of mistake this is: the machine-readable identity, which the
    /// message (its wording) is not.
    pub kind: DiagKind,
    pub path: String,
    pub line: usize,
    /// One-based **byte** offset in `source`. The language server slices with
    /// it; `Display` converts it to a character column for humans.
    pub col: usize,
    pub message: String,
    /// The source line, for the excerpt (empty if unknown).
    pub source: String,
    /// Characters to underline, starting at the column shown in the display.
    pub width: usize,
    /// Fixes this diagnostic offers, in the order they should be shown. Empty
    /// for most: a fix exists only where the fix is mechanical.
    pub suggestions: Vec<Suggestion>,
}

/// The widest source excerpt a diagnostic prints.
///
/// A pathological line (a generated query with thousands of nested calls) used
/// to print in full; one diagnostic could then be hundreds of kilobytes and
/// bury the message in a terminal or CI log.
pub(super) const MAX_EXCERPT: usize = 160;

impl Diag {
    /// The 1-based character column shown to a person.
    ///
    /// `col` itself is a byte offset: the language server slices the source at
    /// it, so it has to stay one. Rendering converts it, or a line with `é` in
    /// it reports a column three bytes too far right.
    /// The one-based **character** column a reader sees.
    ///
    /// [`Diag::col`] is a byte offset into `source` — the language server slices
    /// the text with it, and a `String` cannot be sliced at a character index.
    /// Two surfaces print a column: the human rendering (this method) and
    /// `check`'s report. Both must count characters, because a byte column
    /// moves when a line contains a multi-byte character before the caret.
    pub fn display_col(&self) -> usize {
        if self.col == 0 {
            return 0;
        }
        self.source
            .get(..self.col.saturating_sub(1))
            .map_or(self.col, |prefix| prefix.chars().count() + 1)
    }

    /// The excerpt, the caret's character offset in it, and how many carets to
    /// draw. The excerpt is clipped around the caret with ellipses.
    fn excerpt(&self) -> (String, usize, usize) {
        let chars: Vec<char> = self.source.chars().collect();
        let col = self.display_col().saturating_sub(1).min(chars.len());
        let width = self.width.max(1);

        // The underline is drawn under *columns*, not characters: a CJK glyph
        // is two columns wide, and counting characters put the carets one
        // place to the left of the text they name.
        let columns = |from: usize, to: usize| -> usize {
            chars[from..to].iter().map(|c| c.width().unwrap_or(0)).sum()
        };
        let underlined = columns(col, (col + width).min(chars.len())).max(1);

        if chars.len() <= MAX_EXCERPT {
            return (self.source.clone(), columns(0, col), underlined);
        }

        let half = MAX_EXCERPT / 2;
        let mut start = col.saturating_sub(half);
        let end = (start + MAX_EXCERPT).min(chars.len());
        if end == chars.len() {
            start = end.saturating_sub(MAX_EXCERPT);
        }

        let mut text = String::new();
        let mut pad = 0;
        if start > 0 {
            text.push('…');
            pad += 1;
        }
        pad += columns(start, col);
        text.extend(&chars[start..end]);
        if end < chars.len() {
            text.push('…');
        }
        let visible = columns(col, (col + width).min(end)).max(1);
        (text, pad, visible)
    }
}

impl fmt::Display for Diag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `line == 0` means "no position": the path is known but there is no
        // line to point at (a file that does not exist, say).
        let level = self.severity.as_str();
        if self.line == 0 {
            return write!(f, "{}: {level}: {}", self.path, self.message);
        }
        write!(
            f,
            "{}:{}:{}: {level}: {}",
            self.path,
            self.line,
            self.display_col(),
            self.message
        )?;
        if !self.source.is_empty() {
            let n = self.line.to_string();
            let (excerpt, pad, width) = self.excerpt();
            let gutter = " ".repeat(n.len());
            write!(
                f,
                "\n {n} | {excerpt}\n {gutter} | {}{}",
                " ".repeat(pad),
                "^".repeat(width)
            )?;
        }
        Ok(())
    }
}

/// Syntax errors of a file, and overloads missing a signature.
pub(super) fn file_diags(
    path: &Path,
    text: &str,
    parsed: &ParsedModule,
    own: &HashMap<String, Binding>,
) -> Vec<Diag> {
    // One line index for the whole file: a syntax-error-heavy file would
    // otherwise rescan the text once per diagnostic.
    let starts = line_starts(text);
    let mut out: Vec<Diag> = parsed
        .errors
        .iter()
        .map(|e| {
            make_diag_indexed(
                path,
                text,
                &starts,
                e.offset,
                e.offset,
                // A nesting limit is not a syntax mistake: the text is well formed
                // and this implementation stops. It must not be *called* a syntax
                // error either — a reader told to look for a typo will not find one,
                // and will reasonably conclude the compiler is wrong. So both the
                // prefix and the kind follow the parser's own answer.
                match e.kind {
                    cagara_syntax::ParseErrorKind::Syntax => {
                        format!("syntax error: {}", e.message)
                    }
                    cagara_syntax::ParseErrorKind::Limit => e.message.clone(),
                },
                match e.kind {
                    cagara_syntax::ParseErrorKind::Syntax => DiagKind::Syntax,
                    cagara_syntax::ParseErrorKind::Limit => DiagKind::Limit,
                },
                Vec::new(),
            )
        })
        .collect();
    // A data reader's failures are the file's diagnostics, rendered at the call
    // that named the file — the one line of this source the reader can edit.
    for (span, message) in &parsed.data_errors {
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            span.start as usize,
            span.end as usize,
            message.clone(),
            DiagKind::Other,
            Vec::new(),
        ));
    }
    let mut missing: Vec<(usize, &str)> = Vec::new();
    for (name, b) in own {
        if let Binding::Overloads(_, is) = b {
            missing.extend(
                is.iter()
                    .filter(|&&i| parsed.module.defs[i].ty.is_none())
                    .map(|&i| (i, name.as_str())),
            );
        }
    }
    missing.sort();
    for (i, name) in missing {
        let msg = format!("`{name}` is defined more than once, so each definition needs a type signature (overloading)");
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            parsed.module.defs[i].span.start as usize,
            parsed.module.defs[i].span.start as usize,
            msg,
            DiagKind::Overload,
            Vec::new(),
        ));
    }
    // An overload may replace *types*, never the number of parameters.
    //
    // A name with two arities poisons every partial application: `f .a` fits
    // the one-parameter candidate and the two-parameter one that is still
    // waiting for its second argument, so the checker reports `ambiguous use`
    // at some call site instead of the definition that caused it.
    let mut uneven: Vec<(usize, &str, usize, usize)> = Vec::new();
    for (name, b) in own {
        if let Binding::Overloads(_, is) = b {
            let mut first: Option<usize> = None;
            for &i in is {
                let Some(ty) = &parsed.module.defs[i].ty else {
                    continue;
                };
                let n = params_of(ty);
                match first {
                    None => first = Some(n),
                    Some(m) if m != n => uneven.push((i, name.as_str(), n, m)),
                    _ => {}
                }
            }
        }
    }
    // Two definitions of one name with the *same* signature: the second can
    // never be selected, so it is a mistake rather than an overload.
    let mut duplicates: Vec<(usize, &str, usize)> = Vec::new();
    for (name, b) in own {
        if let Binding::Overloads(_, is) = b {
            for (k, &i) in is.iter().enumerate() {
                let Some(ti) = &parsed.module.defs[i].ty else {
                    continue;
                };
                for &j in &is[k + 1..] {
                    let Some(tj) = &parsed.module.defs[j].ty else {
                        continue;
                    };
                    if same_signature(ti, tj) {
                        duplicates.push((j, name.as_str(), i));
                    }
                }
            }
        }
    }
    duplicates.sort();
    for (j, name, i) in duplicates {
        let first = line_at(
            &line_starts(text),
            parsed.module.defs[i].span.start as usize,
        );
        let msg = format!(
            "`{name}` has two definitions with the same signature, so this one can never be \
             chosen: every use that fits it fits the one at line {}. An overload must replace a \
             type (`int` for `float`, `maybe a` for `a`), not repeat it",
            first
        );
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            parsed.module.defs[j].span.start as usize,
            parsed.module.defs[j].span.start as usize,
            msg,
            DiagKind::Overload,
            Vec::new(),
        ));
    }
    uneven.sort();
    for (i, name, n, want) in uneven {
        let msg = format!(
            "`{name}` is overloaded with different numbers of parameters: this definition takes \
             {n}, the others take {want}. An overload may replace types, not parameters, because \
             `{name} x` must have exactly one meaning"
        );
        out.push(make_diag_indexed(
            path,
            text,
            &starts,
            parsed.module.defs[i].span.start as usize,
            parsed.module.defs[i].span.start as usize,
            msg,
            DiagKind::Overload,
            Vec::new(),
        ));
    }
    // A `---` block documents the item below it. One that trails a line of code
    // documents nothing, and it used to disappear without a word: the writer's
    // text never reached `cagara doc`, the editor's hover or the reference, and
    // nothing said so. A warning rather than an error, because the program
    // compiles and means what its types say either way.
    for (offset, len) in trailing_doc_markers(text) {
        out.push(
            make_diag_indexed(
                path,
                text,
                &starts,
                offset,
                offset + len,
                "a `---` block documents the item on the line below it; this one trails code, so \
                 nothing is documented — move it onto its own line above the definition or field"
                    .to_string(),
                DiagKind::Other,
                Vec::new(),
            )
            .as_warning(),
        );
    }
    out
}

/// The offset and length of every `---` comment that is not alone on its line.
///
/// Read from the lexer rather than by scanning lines, so a `---` inside a string
/// or a block comment cannot be mistaken for a doc marker. The line prefix before
/// the token is whitespace exactly when the marker stands on its own line, which
/// is the position that documents the item below.
pub(super) fn trailing_doc_markers(text: &str) -> Vec<(usize, usize)> {
    use cagara_syntax::lexer::{lex, Token};
    lex(text)
        .into_iter()
        .filter(|t| {
            t.kind == Token::Comment && t.text.starts_with(cagara_syntax::docs::ITEM_MARKER)
        })
        // The same rule the document model uses: a marker is trailing when
        // something that is not whitespace stands before it on its line.
        .filter(|t| !cagara_syntax::docs::starts_its_line(text, t.offset))
        .map(|t| (t.offset, t.text.len()))
        .collect()
}

/// Two signatures that are the same up to the names of their type variables.
///
/// This is the *duplicate* case, not every overlap. `sum : expr ?g ?r int -> …`
/// next to `sum : expr ?g ?r float -> …` is two different types; `asc : expr ?g ?r a ->
/// sortkey ?r` next to `asc : expr ?g ?r (maybe a) -> sortkey ?r` differs by a
/// constructor. Both are intended. Two definitions whose signatures normalize
/// to the same string are not: the second can never be chosen, because every
/// use that fits it fits the first, so the only thing it adds is a call site
/// that reports `ambiguous use`.
///
/// A stronger rule — "one signature is an instance of the other, so it is
/// dead" — is what §11.13 of the design asked for, and it is *wrong* here for
/// exactly the reason the nullable overloads work: `a` cannot be instantiated
/// with a `maybe`, so `a` does not subsume `maybe a`. Deciding that needs the
/// checker's nullability policy, which this syntactic pass does not have; the
/// duplicate rule is the part that is true either way.
pub(super) fn same_signature(a: &TypeExpr, b: &TypeExpr) -> bool {
    fn variable(name: &str, poly: bool, vars: &mut Vec<String>, out: &mut String) {
        let key = format!("{}{name}", if poly { "??" } else { "?" });
        let index = vars.iter().position(|v| v == &key).unwrap_or_else(|| {
            vars.push(key);
            vars.len() - 1
        });
        out.push_str(&format!("{}{}", if poly { "??" } else { "?" }, index));
    }
    fn normalize(t: &TypeExpr, vars: &mut Vec<String>, out: &mut String) {
        match t {
            TypeExpr::Nat(n, _) => out.push_str(&n.to_string()),
            TypeExpr::Fun(p, r) => {
                out.push('(');
                normalize(p, vars, out);
                out.push_str(" -> ");
                normalize(r, vars, out);
                out.push(')');
            }
            TypeExpr::App {
                head,
                args,
                var,
                poly,
                ..
            } => {
                if *var && args.is_empty() {
                    variable(head, *poly, vars, out);
                    return;
                }
                out.push_str(head);
                if !args.is_empty() {
                    out.push('(');
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        normalize(a, vars, out);
                    }
                    out.push(')');
                }
            }
            TypeExpr::Record { fields, tail, .. } => {
                out.push('{');
                for (i, f) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&f.name);
                    out.push_str(" = ");
                    normalize(&f.ty, vars, out);
                }
                if let Some(t) = tail {
                    out.push_str(" | ");
                    variable(t, false, vars, out);
                }
                out.push('}');
            }
            TypeExpr::Str(s, _) => {
                out.push('"');
                out.push_str(s);
                out.push('"');
            }
            TypeExpr::Error(_) => out.push('?'),
        }
    }
    let mut ka = Vec::new();
    let mut kb = Vec::new();
    let (mut sa, mut sb) = (String::new(), String::new());
    normalize(a, &mut ka, &mut sa);
    normalize(b, &mut kb, &mut sb);
    sa == sb
}

/// How many parameters a signature declares.
pub(super) fn params_of(ty: &TypeExpr) -> usize {
    match ty {
        TypeExpr::Fun(_, r) => 1 + params_of(r),
        _ => 0,
    }
}

pub(super) fn make_diag(
    path: &Path,
    text: &str,
    offset: usize,
    message: String,
    kind: DiagKind,
) -> Diag {
    make_diag_range(path, text, offset, offset, message, kind)
}

/// Build a diagnostic from a precomputed line index. Prefer this over
/// [`make_diag_range`] whenever several diagnostics share one text.
// Every argument is one field of the `Diag` below, and a caller always has all of
// them; the alternative is a builder that would let the location and the message be
// separated, which is exactly how a diagnostic ends up pointing at the wrong line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn make_diag_indexed(
    path: &Path,
    text: &str,
    starts: &[usize],
    start: usize,
    end: usize,
    message: String,
    kind: DiagKind,
    suggestions: Vec<Suggestion>,
) -> Diag {
    // An offset from a parse of a *different* text can land inside a
    // multi-byte character of this one. Snap to a boundary rather than
    // panicking: a diagnostic is not worth crashing over.
    let mut start = start.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = end.clamp(start, text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let line = line_at(starts, start);
    let line_start = starts[line - 1];
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let col = start - line_start + 1;
    // Underline up to the end of the span or of the line, whichever is first.
    let width = text[start..end.min(line_end)].chars().count();
    Diag {
        // Errors by default: every caller that does not say otherwise is
        // reporting something that fails the build. `with_severity` is how the
        // checker marks the handful that only advise.
        severity: Severity::Error,
        kind,
        suggestions,
        path: path.display().to_string(),
        line,
        col,
        message,
        source: text[line_start..line_end].trim_end().to_string(),
        width,
    }
}

impl Diag {
    /// The same diagnostic, reported as a warning instead of an error.
    pub fn as_warning(mut self) -> Self {
        self.severity = Severity::Warning;
        self
    }
}

/// [`make_diag_indexed`] for a caller with no line index: builds one per call,
/// so it is linear in the text length. Use the indexed form for repeated calls.
pub(super) fn make_diag_range(
    path: &Path,
    text: &str,
    start: usize,
    end: usize,
    message: String,
    kind: DiagKind,
) -> Diag {
    make_diag_indexed(
        path,
        text,
        &line_starts(text),
        start,
        end,
        message,
        kind,
        Vec::new(),
    )
}

impl Workspace {
    pub(super) fn rebuild_diags(&mut self) {
        self.diags = self
            .import_diags
            .iter()
            .chain(self.file_diags.iter().flatten())
            .cloned()
            .collect();
    }
}

impl Workspace {
    pub fn diag(
        &self,
        m: usize,
        offset: usize,
        message: impl Into<String>,
        kind: DiagKind,
    ) -> Diag {
        let md = &self.modules[m];
        make_diag_indexed(
            &md.path,
            &md.text,
            &md.line_starts,
            offset,
            offset,
            message.into(),
            kind,
            Vec::new(),
        )
    }
}

impl Workspace {
    /// A diagnostic underlining `span` in module `m`.
    pub fn diag_span(
        &self,
        m: usize,
        span: Span,
        message: impl Into<String>,
        kind: DiagKind,
    ) -> Diag {
        let md = &self.modules[m];
        make_diag_indexed(
            &md.path,
            &md.text,
            &md.line_starts,
            span.start as usize,
            span.end as usize,
            message.into(),
            kind,
            Vec::new(),
        )
    }
}
