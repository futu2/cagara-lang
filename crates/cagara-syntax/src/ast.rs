//! Owned AST lowered from the lossless rowan tree. Operators are desugared
//! into applications of their operator names (`a + b` => `_+_ a b`), so the
//! core has no built-in knowledge of arithmetic or pipelines.

use crate::ops::{op_name, Ops};
use crate::{ops, parse_with, ParseError, SyntaxKind as K, SyntaxNode, SyntaxToken};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Module {
    pub imports: Vec<Import>,
    pub defs: Vec<Def>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub path: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Def {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub body: Expr,
    pub span: Span,
}

/// One `name = type` in a record type — a column of a table, or a field of a
/// signature's row.
///
/// The span is the field's own, and it is what connects a `---` block to the
/// field: a field is not an item, so its documentation is read from the text at
/// that position rather than being carried here (see [`crate::docs`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordField {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    /// `head arg...`. `var` says the head was written with the `?` sigil
    /// (`?a`), which is the *only* way to write a type variable — a bare name
    /// is always a type constructor, and a name the language does not have is
    /// an error. Before the sigil the rule was "one lowercase letter", so a
    /// one-letter typo in a `table` annotation was silently a fresh variable
    /// per use and the schema stopped constraining anything.
    App {
        head: String,
        args: Vec<TypeExpr>,
        var: bool,
        /// `??a`: a **row-polymorphic** variable, fresh at each use of the value
        /// it types. `?a` is one row shared by every use.
        poly: bool,
        span: Span,
    },
    Record {
        fields: Vec<RecordField>,
        tail: Option<String>,
        span: Span,
    },
    /// A numeric type atom: the parameters of `decimal p s`, which are the
    /// precision and the scale, both written as integers.
    Nat(u32, Span),
    /// A string literal in type position: the affix of a key mapper, as in
    /// `keyMap (prefix "u_") r`. It is read where the text still is, so the
    /// mapping is known when the query is checked.
    Str(String, Span),
    Fun(Box<TypeExpr>, Box<TypeExpr>),
    Error(Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Single,
    Left,
    Right,
}

/// Unique within one module; the checker pairs it with a file id.
pub type ExprId = u32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub id: ExprId,
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lit {
    Int(i64),
    /// Kept as source text so the AST stays `Eq` (salsa backdating).
    Float(String),
    Str(String),
    Bool(bool),
    /// The absent value: SQL `NULL`, and the unique inhabitant of
    /// `maybe a`'s bottom. A **literal**, not a prelude name: `nothing` is
    /// spelled by the language, so a program cannot redefine what it means and
    /// the compiler never has to recognise a library's template text to know a
    /// value is NULL.
    Null,
}

/// The parameter a lambda binds: its name, and the type it was annotated with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaParam {
    pub name: String,
    /// The parameter as written — `x` in `x => body`, `x : string` in
    /// `(x : string) => body`. The lambda's own span starts at the `(`, so this
    /// is what an editor makes clickable, and `let` desugaring needs it too
    /// (its lambda spans the binding's name through the end of the `let`).
    pub span: Span,
    /// `(x : string) => body`. `None` for the bare form; the checker binds a
    /// fresh variable instead.
    pub ty: Option<Box<TypeExpr>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Name(String),
    /// `(e : ty)` — the expression checked against the type rather than
    /// inferred. Inference has no other escape hatch: a definition or a lambda
    /// parameter can be annotated, but a sub-expression cannot.
    Ascribe {
        expr: Box<Expr>,
        /// Boxed like `expr`: a `TypeExpr` is larger than the whole enum's
        /// budget, and `Expr` is kept under 64 bytes (`expr_stays_small`).
        ty: Box<TypeExpr>,
    },
    Lit(Lit),
    /// `.x`, `.<x`, `.>x`
    Field(Side, String),
    /// `e.x` — module-qualified name or record projection (resolved later)
    Proj(Box<Expr>, String),
    /// Application arguments: usually one or two (operators desugar into
    /// applications), so they live behind one allocation as a boxed slice.
    App(Box<Expr>, Box<[Expr]>),
    /// `x => body`, or `(x : ty) => body`. The parameter is boxed so a lambda
    /// costs what a name does: every node carries its `kind`, and an annotation
    /// inlined here would be paid by every expression in the file.
    Lambda(Box<LambdaParam>, Box<Expr>),
    Record(Vec<(String, Expr)>),
    List(Vec<Expr>),
    /// `sql "template"` with `$1`, `$2` placeholders
    Sql(String),
    /// `case { cond => value; ... }` — a multi-way conditional. Conds and
    /// values are in source order; one cond may be `true`, which is how the
    /// final `else` is written.
    Case(Vec<(Expr, Expr)>),
    /// `primitive "name"` — typed reference to a built-in primitive
    Primitive(String),
    Error,
}

/// Parse and lower a source file with the language's fixed operator table.
/// Parse errors are returned
/// alongside a best-effort module (erroneous parts become `ExprKind::Error`).
pub fn lower_source(src: &str) -> (Module, Vec<ParseError>) {
    lower_with(src, ops())
}

/// Like [`lower_source`], against an explicit operator table. Used to parse
/// the prelude while that table is still being built.
pub fn lower_with(src: &str, ops: &Ops) -> (Module, Vec<ParseError>) {
    let parse = parse_with(src, ops);
    let mut l = Lower { next: 0, ops };
    let module = l.module(&parse.syntax());
    (module, parse.errors)
}

struct Lower<'a> {
    next: ExprId,
    ops: &'a Ops,
}

fn span(n: &SyntaxNode) -> Span {
    let r = n.text_range();
    Span {
        start: r.start().into(),
        end: r.end().into(),
    }
}

fn token(n: &SyntaxNode, k: K) -> Option<crate::SyntaxToken> {
    n.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == k)
}

/// The name of a record field or row-type field.
///
/// A field name may be a reserved word (`{case = .x}`, `{sql = string}`), and
/// the parser keeps the word's own token kind rather than rewriting it. The
/// name is the text either way, so find the first token that can be one. The
/// value follows the `=`, and the shorthand `.name` is a `Field` token, which
/// the callers handle themselves.
fn field_name(n: &SyntaxNode) -> Option<String> {
    n.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| {
            matches!(
                t.kind(),
                K::Ident | K::SqlKw | K::CaseKw | K::PrimitiveKw | K::ImportKw | K::AsKw | K::LetKw
            )
        })
        .map(|t| t.text().to_string())
}

/// The text of a string literal, with its escapes resolved.
///
/// Only `\n`, `\t`, `\\` and `\"` are escapes. Every other backslash is kept
/// verbatim, backslash and all: `"a\\b"` is `a\b`, a Windows path or a regex
/// survives as written, and a trailing `\` does not vanish. Dropping the
/// backslash instead would silently change the value — `sql "... '\\'"` used
/// to lose it and then fail to parse, and `"... 'x\\ty'"` used to turn into a
/// literal tab.
fn unescape(s: &str) -> String {
    let inner = s
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            // Not an escape the language defines: keep it as written rather
            // than guessing, so text and AST cannot disagree.
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The magnitude of `-9223372036854775808`, the one negative literal whose
/// digits do not fit in an `i64`.
///
/// Shared with the parser, which accepts these digits only directly under a
/// `-`: the two must agree or `-9223372036854775808` becomes a syntax error.
pub(crate) const I64_MIN_MAGNITUDE: &str = "9223372036854775808";

impl Lower<'_> {
    fn mk(&mut self, span: Span, kind: ExprKind) -> Expr {
        let id = self.next;
        self.next += 1;
        Expr { id, span, kind }
    }

    fn module(&mut self, root: &SyntaxNode) -> Module {
        let mut m = Module::default();
        for n in root.children() {
            match n.kind() {
                K::ImportDecl => {
                    if let Some(path) = token(&n, K::String) {
                        m.imports.push(Import {
                            path: unescape(path.text()),
                            alias: token(&n, K::Ident).map(|t| t.text().to_string()),
                            span: span(&n),
                        });
                    }
                }
                K::Definition => {
                    if let Some(d) = self.def(&n) {
                        m.defs.push(d);
                    }
                }
                K::CatalogDecl => self.catalog(&n, &mut m.defs),
                _ => {}
            }
        }
        m
    }

    /// Lower a `catalog "schema" { name = { columns } … }` into ordinary
    /// definitions.
    ///
    /// One definition per entry, of exactly the form a person would have written by
    /// hand — `name : query { … } = table "schema" "name"` — so nothing after this
    /// point needs to know the declaration existed. That is the whole design: the
    /// shorthand is a *lowering*, not a new kind of thing the checker has to reason
    /// about, and `cagara doc`, the language server's outline and the formatter's
    /// type printing all keep working without a case for it.
    ///
    /// Each generated definition's span starts at its own name, so the `---` block
    /// written above an entry documents that table and the editor can jump to it.
    fn catalog(&mut self, n: &SyntaxNode, out: &mut Vec<Def>) {
        let Some(schema) = token(n, K::String) else {
            return;
        };
        let schema = unescape(schema.text());
        for entry in n.children().filter(|c| c.kind() == K::CatalogEntry) {
            let Some(name) = token(&entry, K::Ident) else {
                continue;
            };
            let name_text = name.text().to_string();
            let span = span(&entry);
            let columns = entry
                .children()
                .find(|c| c.kind() == K::TyRecord)
                .map(|r| self.ty(&r))
                .unwrap_or(TypeExpr::Error(span));
            // `query { … }` — the row ?a table definition is declared as.
            let ty = TypeExpr::App {
                head: "query".to_string(),
                args: vec![columns],
                var: false,
                poly: false,
                span,
            };
            // `table "schema" "name"`, applied one argument at a time: the
            // primitive is curried, and building it the way the surface syntax
            // would keeps the checker's use-site bookkeeping honest.
            let table = self.mk(span, ExprKind::Name("table".to_string()));
            let schema_lit = self.mk(span, ExprKind::Lit(Lit::Str(schema.clone())));
            let applied = self.mk(span, ExprKind::App(Box::new(table), Box::new([schema_lit])));
            let name_lit = self.mk(span, ExprKind::Lit(Lit::Str(name_text.clone())));
            let body = self.mk(span, ExprKind::App(Box::new(applied), Box::new([name_lit])));
            out.push(Def {
                name: name_text,
                ty: Some(ty),
                body,
                span,
            });
        }
    }

    /// Lower one `name = body` or `name : ty = body` definition.
    fn def(&mut self, n: &SyntaxNode) -> Option<Def> {
        let name = token(n, K::Ident)?.text().to_string();
        let ty = n
            .children()
            .find(|c| c.kind() == K::TypeAnn)
            .and_then(|a| a.children().next())
            .map(|t| self.ty(&t));
        let body = match n
            .children()
            .find(|c| !matches!(c.kind(), K::TypeAnn | K::ErrorNode))
        {
            Some(b) => self.expr(&b),
            None => self.mk(span(n), ExprKind::Error),
        };
        Some(Def {
            name,
            ty,
            body,
            span: span(n),
        })
    }

    fn ty(&mut self, n: &SyntaxNode) -> TypeExpr {
        match n.kind() {
            K::TyApp => match token(n, K::Ident)
                .or_else(|| token(n, K::PolyTyVar))
                .or_else(|| token(n, K::TyVar))
            {
                Some(head) => {
                    // `?a` and `??a` keep their sigil in the token, so it is
                    // stripped here and remembered as a flag: the checker has to
                    // tell "a variable the writer named" from "a type name the
                    // language does not have", and `??a` from `?a`.
                    let text = head.text();
                    let (head, poly) = match text.strip_prefix("??") {
                        Some(rest) => (rest.to_string(), true),
                        None => (text.to_string(), false),
                    };
                    let (head, var) = match head.strip_prefix('?') {
                        Some(rest) => (rest, true),
                        None => (head.as_str(), false),
                    };
                    let head = head.to_string();
                    TypeExpr::App {
                        head,
                        poly,
                        args: n.children().map(|c| self.ty(&c)).collect(),
                        var,
                        span: span(n),
                    }
                }
                None => TypeExpr::Error(span(n)),
            },
            K::TyNat => match token(n, K::Int) {
                Some(t) => match t.text().parse::<u32>() {
                    Ok(v) => TypeExpr::Nat(v, span(n)),
                    Err(_) => TypeExpr::Error(span(n)),
                },
                None => TypeExpr::Error(span(n)),
            },
            // A string in type position, e.g. the affix of `(prefix "u_")`.
            // Decoded the same way a value-level string is.
            K::TyStr => match token(n, K::String) {
                Some(t) => TypeExpr::Str(unescape(t.text()), span(n)),
                None => TypeExpr::Error(span(n)),
            },
            K::TyRecord => {
                let fields = n
                    .children()
                    .filter(|c| c.kind() == K::TyField)
                    .filter_map(|f| {
                        let name = field_name(&f)?;
                        let ty = f.children().next().map(|t| self.ty(&t))?;
                        Some(RecordField {
                            name,
                            ty,
                            span: span(&f),
                        })
                    })
                    .collect();
                // A direct Ident or TyVar token child of the record is the
                // `| tail`. It is a TyVar (`?r`) now — the tail is a type
                // variable — so both are read and the sigil is stripped. Missing
                // the TyVar case is what closed the row: the tail became `None`,
                // and `{ id = int | ?r }` stopped accepting the caller's other
                // columns.
                let tail = token(n, K::TyVar)
                    .or_else(|| token(n, K::Ident))
                    .map(|t| t.text().trim_start_matches('?').to_string());
                TypeExpr::Record {
                    fields,
                    tail,
                    span: span(n),
                }
            }
            K::TyFun => {
                let mut cs = n.children();
                match (cs.next(), cs.next()) {
                    (Some(a), Some(b)) => {
                        TypeExpr::Fun(Box::new(self.ty(&a)), Box::new(self.ty(&b)))
                    }
                    _ => TypeExpr::Error(span(n)),
                }
            }
            K::TyParen => match n.children().next() {
                Some(c) => self.ty(&c),
                None => TypeExpr::Error(span(n)),
            },
            _ => TypeExpr::Error(span(n)),
        }
    }

    fn expr(&mut self, n: &SyntaxNode) -> Expr {
        let sp = span(n);
        let kind = match n.kind() {
            K::NameRef => match token(n, K::Ident).map(|t| t.text().to_string()) {
                Some(s) if s == "true" => ExprKind::Lit(Lit::Bool(true)),
                Some(s) if s == "false" => ExprKind::Lit(Lit::Bool(false)),
                Some(s) if s == "nothing" => ExprKind::Lit(Lit::Null),
                Some(s) => ExprKind::Name(s),
                None => ExprKind::Error,
            },
            K::Literal => {
                let t = n
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| matches!(t.kind(), K::Int | K::Float | K::String));
                match t {
                    Some(t) if t.kind() == K::Int => match t.text().parse() {
                        Ok(v) => ExprKind::Lit(Lit::Int(v)),
                        Err(_) => ExprKind::Error,
                    },
                    Some(t) if t.kind() == K::Float => {
                        ExprKind::Lit(Lit::Float(t.text().to_string()))
                    }
                    Some(t) => ExprKind::Lit(Lit::Str(unescape(t.text()))),
                    None => ExprKind::Error,
                }
            }
            K::FieldExpr => {
                let t = n
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| matches!(t.kind(), K::Field | K::LeftField | K::RightField));
                match t {
                    Some(t) if t.kind() == K::LeftField => {
                        ExprKind::Field(Side::Left, t.text()[2..].to_string())
                    }
                    Some(t) if t.kind() == K::RightField => {
                        ExprKind::Field(Side::Right, t.text()[2..].to_string())
                    }
                    Some(t) => ExprKind::Field(Side::Single, t.text()[1..].to_string()),
                    None => ExprKind::Error,
                }
            }
            K::ProjExpr => match (n.children().next(), token(n, K::Field)) {
                (Some(inner), Some(f)) => {
                    ExprKind::Proj(Box::new(self.expr(&inner)), f.text()[1..].to_string())
                }
                _ => ExprKind::Error,
            },
            K::App => {
                let mut cs: Vec<Expr> = n.children().map(|c| self.expr(&c)).collect();
                if cs.is_empty() {
                    ExprKind::Error
                } else {
                    let head = cs.remove(0);
                    ExprKind::App(Box::new(head), cs.into())
                }
            }
            K::BinExpr => {
                // The operator is whichever token the table knows; its
                // spelling decides the `_op_` name the parser desugared to.
                let op = n
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| self.ops.find(t.text()).is_some());
                let cs: Vec<SyntaxNode> = n.children().collect();
                match (op, cs.as_slice()) {
                    (Some(tok), [l, r]) => {
                        let r_ = tok.text_range();
                        let op_span = Span {
                            start: r_.start().into(),
                            end: r_.end().into(),
                        };
                        let f = self.mk(op_span, ExprKind::Name(op_name(tok.text())));
                        let (l, r) = (self.expr(l), self.expr(r));
                        ExprKind::App(Box::new(f), vec![l, r].into())
                    }
                    _ => ExprKind::Error,
                }
            }
            K::NegExpr => match n.children().next() {
                Some(c) => {
                    let inner = self.expr(&c);
                    match inner.kind {
                        // `checked_neg` rather than `-v`: negating `i64::MIN`
                        // overflows, which panicked in a debug build and
                        // wrapped silently in a release one. Doubling a minus
                        // sign on the `min` literal is the only way there, and
                        // it yields `min` again.
                        ExprKind::Lit(Lit::Int(v)) => match v.checked_neg() {
                            Some(n) => ExprKind::Lit(Lit::Int(n)),
                            None => ExprKind::Lit(Lit::Int(i64::MIN)),
                        },
                        // A literal too large for `i64`; the parser accepts its
                        // digits only here, under a `-`.
                        ExprKind::Error if c.text() == I64_MIN_MAGNITUDE => {
                            ExprKind::Lit(Lit::Int(i64::MIN))
                        }
                        ExprKind::Lit(Lit::Float(s)) => {
                            ExprKind::Lit(Lit::Float(match s.strip_prefix('-') {
                                Some(pos) => pos.to_string(),
                                None => format!("-{s}"),
                            }))
                        }
                        _ => {
                            let f = self.mk(sp, ExprKind::Name("negate".to_string()));
                            ExprKind::App(Box::new(f), vec![inner].into())
                        }
                    }
                }
                None => ExprKind::Error,
            },
            K::ParenExpr => {
                // `(e : ty)` — an ascription. The type child is skipped by the
                // plain-paren case below, so it is looked for first.
                if let Some(ann) = n.children().find(|c| c.kind() == K::TypeAnn) {
                    let ty = ann
                        .children()
                        .next()
                        .map(|t| self.ty(&t))
                        .unwrap_or(TypeExpr::Error(span(n)));
                    let inner = n.children().find(|c| c.kind() != K::TypeAnn);
                    let body = match inner {
                        Some(e) => Box::new(self.expr(&e)),
                        None => return self.mk(sp, ExprKind::Error),
                    };
                    return self.mk(
                        sp,
                        ExprKind::Ascribe {
                            expr: body,
                            ty: Box::new(ty),
                        },
                    );
                }
                match n.children().next() {
                    Some(c) => return self.expr(&c),
                    None => ExprKind::Error,
                }
            }
            K::Lambda => match (
                token(n, K::Ident),
                n.children().find(|c| c.kind() != K::TypeAnn),
            ) {
                (Some(p), Some(b)) => {
                    let range = p.text_range();
                    let param_span = Span {
                        start: range.start().into(),
                        end: range.end().into(),
                    };
                    let ty = n
                        .children()
                        .find(|c| c.kind() == K::TypeAnn)
                        .and_then(|a| a.children().next())
                        .map(|t| Box::new(self.ty(&t)));
                    let param = LambdaParam {
                        name: p.text().to_string(),
                        span: param_span,
                        ty,
                    };
                    ExprKind::Lambda(Box::new(param), Box::new(self.expr(&b)))
                }
                _ => ExprKind::Error,
            },
            K::RecordExpr => ExprKind::Record(
                n.children()
                    .filter(|c| c.kind() == K::RecordField)
                    .filter_map(|f| {
                        // `name = expr`, or the shorthand `.name`, which
                        // stands for `name = .name`.
                        if let Some(t) = token(&f, K::Field) {
                            let name = t.text()[1..].to_string();
                            let r = t.text_range();
                            let sp = Span {
                                start: r.start().into(),
                                end: r.end().into(),
                            };
                            let v = self.mk(sp, ExprKind::Field(Side::Single, name.clone()));
                            return Some((name, v));
                        }
                        let name = field_name(&f)?;
                        let v = f.children().next()?;
                        Some((name, self.expr(&v)))
                    })
                    .collect(),
            ),
            K::ListExpr => ExprKind::List(n.children().map(|c| self.expr(&c)).collect()),
            K::CaseExpr => {
                let arms = n
                    .children()
                    .filter(|c| c.kind() == K::CaseArm)
                    .map(|a| {
                        let mut cs = a.children();
                        match (cs.next(), cs.next()) {
                            (Some(c), Some(v)) => (self.expr(&c), self.expr(&v)),
                            _ => (
                                self.mk(span(&a), ExprKind::Error),
                                self.mk(span(&a), ExprKind::Error),
                            ),
                        }
                    })
                    .collect();
                ExprKind::Case(arms)
            }
            K::LetExpr => {
                // `let a = e1; b = e2 in body` is one node holding every binding,
                // and desugars to the nested form: `(a => (b => body) e2) e1`.
                // Folded from the right, so the last binding is the innermost
                // scope — `b`'s value can see `a`, and the body sees both.
                //
                // The lambda's span runs from the binding name to the end of the
                // `let`, which is exactly the local scope the LSP needs for hover,
                // go-to-definition, and completion.
                let mut bindings: Vec<(SyntaxToken, SyntaxNode)> = Vec::new();
                let mut pending: Option<SyntaxToken> = None;
                let mut body: Option<SyntaxNode> = None;
                for child in n.children_with_tokens() {
                    match child {
                        rowan::NodeOrToken::Token(t) if t.kind() == K::Ident => {
                            if t.text() != "in" {
                                pending = Some(t);
                            }
                        }
                        rowan::NodeOrToken::Token(t) if t.kind() == K::LetKw => {}
                        rowan::NodeOrToken::Node(node) => match pending.take() {
                            Some(name) => bindings.push((name, node)),
                            None => body = Some(node),
                        },
                        _ => {}
                    }
                }
                match body {
                    // No body: the parser already reported it, and there is nothing
                    // to desugar.
                    None => ExprKind::Error,
                    Some(body) => {
                        // Innermost first: the body, then each binding from the last
                        // to the first. Every wrap but the outermost is a real node;
                        // the outermost is returned as a kind for the caller to
                        // build, because that is what every other arm here does and
                        // building it twice would put the expression in the tree
                        // twice.
                        let mut inner: Option<Expr> = None;
                        let mut outer: Option<ExprKind> = None;
                        let total = bindings.len();
                        // **Reversed**: `let a = e1; b = e2 in body` is
                        // `(a => (b => body) e2) e1`, so `b`'s value is inside `a`'s
                        // scope and each binding can see the ones above it. Folding
                        // forwards would put `e1` inside `b`'s scope and leave `e2`
                        // unable to see `a`.
                        for (i, (name, value)) in bindings.into_iter().rev().enumerate() {
                            let range = name.text_range();
                            let lambda_span = Span {
                                start: range.start().into(),
                                end: sp.end,
                            };
                            let param = LambdaParam {
                                name: name.text().to_string(),
                                span: Span {
                                    start: range.start().into(),
                                    end: range.end().into(),
                                },
                                ty: None,
                            };
                            let body_expr = match inner.take() {
                                Some(e) => e,
                                None => self.expr(&body),
                            };
                            let lambda = self.mk(
                                lambda_span,
                                ExprKind::Lambda(Box::new(param), Box::new(body_expr)),
                            );
                            let value = self.expr(&value);
                            let app = ExprKind::App(Box::new(lambda), vec![value].into());
                            if i + 1 == total {
                                outer = Some(app);
                            } else {
                                inner = Some(self.mk(
                                    Span {
                                        start: range.start().into(),
                                        end: sp.end,
                                    },
                                    app,
                                ));
                            }
                        }
                        match outer {
                            Some(kind) => kind,
                            // No bindings at all: the body alone is the most useful
                            // recovery, and the parser has already reported it.
                            None => self.expr(&body).kind,
                        }
                    }
                }
            }
            K::SqlExpr => match token(n, K::String) {
                Some(t) => ExprKind::Sql(unescape(t.text())),
                None => ExprKind::Error,
            },
            K::PrimitiveExpr => match token(n, K::String) {
                Some(t) => ExprKind::Primitive(unescape(t.text())),
                None => ExprKind::Error,
            },
            _ => ExprKind::Error,
        };
        self.mk(sp, kind)
    }
}

#[cfg(test)]
mod tests {
    // Test code may assert with `unwrap`, `expect`, and indexing: a panic
    // here is a failing test, not a broken compiler.
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn expr_stays_small() {
        // Every AST node carries `kind`, so its size is paid by every node,
        // not just applications. This pins the storage choice for `App`'s
        // arguments: inline arrays (smallvec) would triple every node.
        eprintln!("size_of::<Expr>() = {}", std::mem::size_of::<Expr>());
        assert!(std::mem::size_of::<Expr>() <= 64);
    }

    fn body(src: &str) -> ExprKind {
        let (m, errs) = lower_source(src);
        assert!(errs.is_empty(), "{errs:?}");
        m.defs.into_iter().next().unwrap().body.kind
    }

    /// A definition's span still starts at its name, not at the doc block:
    /// diagnostics, hover, and go-to-definition all point at `name`, and a
    /// commented definition would otherwise get a stray leading position.
    #[test]
    fn a_doc_block_does_not_move_the_definition_span() {
        let src = "--- Docs.\nmain = 1\n";
        let (m, _) = lower_source(src);
        let start = m.defs[0].span.start as usize;
        assert_eq!(&src[start..start + 4], "main");
    }

    fn name(e: &Expr) -> &str {
        match &e.kind {
            ExprKind::Name(n) => n,
            k => panic!("expected name, got {k:?}"),
        }
    }

    #[test]
    fn comparison_desugars_to_operator_app() {
        let ExprKind::App(f, args) = body("adult = .age >= 18") else {
            panic!()
        };
        assert_eq!(name(&f), "_>=_");
        assert_eq!(args[0].kind, ExprKind::Field(Side::Single, "age".into()));
        assert_eq!(args[1].kind, ExprKind::Lit(Lit::Int(18)));
    }

    #[test]
    fn pipeline_and_join_fields() {
        let ExprKind::App(f, args) = body("r = orders & innerJoin users (.<user_id == .>id)")
        else {
            panic!()
        };
        assert_eq!(name(&f), "_&_");
        let ExprKind::App(g, gargs) = &args[1].kind else {
            panic!()
        };
        assert_eq!(name(g), "innerJoin");
        let ExprKind::App(eq, sides) = &gargs[1].kind else {
            panic!()
        };
        assert_eq!(name(eq), "_==_");
        assert_eq!(sides[0].kind, ExprKind::Field(Side::Left, "user_id".into()));
        assert_eq!(sides[1].kind, ExprKind::Field(Side::Right, "id".into()));
    }

    #[test]
    fn diamond_is_right_associative() {
        let ExprKind::App(f, args) = body("s = .a ++ .b ++ .c") else {
            panic!()
        };
        assert_eq!(name(&f), "_++_");
        assert_eq!(args[0].kind, ExprKind::Field(Side::Single, "a".into()));
        let ExprKind::App(g, _) = &args[1].kind else {
            panic!("expected .b ++ .c on the right")
        };
        assert_eq!(name(g), "_++_");
        // `<` and `<>` stay distinct.
        let ExprKind::App(lt, _) = body("p = .a < .b") else {
            panic!()
        };
        assert_eq!(name(&lt), "_<_");
    }

    #[test]
    fn imports_types_literals() {
        let (m, errs) = lower_source(
            "import \"schema.cagara\" as s\nu : query { id = int | ?r } = s.users\nt = true\nn = -3\n",
        );
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(m.imports[0].path, "schema.cagara");
        assert_eq!(m.imports[0].alias.as_deref(), Some("s"));
        let Some(TypeExpr::App { head, args, .. }) = &m.defs[0].ty else {
            panic!()
        };
        assert_eq!(head, "query");
        let TypeExpr::Record { fields, tail, .. } = &args[0] else {
            panic!()
        };
        assert_eq!(fields[0].name, "id");
        assert_eq!(tail.as_deref(), Some("r"));
        assert!(matches!(&m.defs[0].body.kind, ExprKind::Proj(_, f) if f == "users"));
        assert_eq!(m.defs[1].body.kind, ExprKind::Lit(Lit::Bool(true)));
        assert_eq!(m.defs[2].body.kind, ExprKind::Lit(Lit::Int(-3)));
    }

    #[test]
    fn records_lambdas_sql() {
        let (m, errs) = lower_source(
            "p = { id = .id, label = upper .name }\nf = x => x\nup : expr ?g ?r string -> expr ?g ?r string = sql \"UPPER($1)\"\n",
        );
        assert!(errs.is_empty(), "{errs:?}");
        let ExprKind::Record(fs) = &m.defs[0].body.kind else {
            panic!()
        };
        assert_eq!(
            fs.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(),
            ["id", "label"]
        );
        assert!(matches!(&m.defs[1].body.kind, ExprKind::Lambda(p, _) if p.name == "x"));
        assert!(
            matches!(&m.defs[1].body.kind, ExprKind::Lambda(p, _) if p.ty.is_none()),
            "a bare parameter carries no annotation"
        );
        assert_eq!(m.defs[2].body.kind, ExprKind::Sql("UPPER($1)".into()));
    }

    /// A parameter's span is the parameter, not the lambda's first token.
    ///
    /// `(x : string) => body` starts at `(`, so the lambda's own span cannot say
    /// where the name is; the parameter carries its own for editors to use.
    #[test]
    fn a_parameter_carries_its_own_span_and_annotation() {
        let src = "f = (x : string) => x\n";
        let (m, errs) = lower_source(src);
        assert!(errs.is_empty(), "{errs:?}");
        let ExprKind::Lambda(p, _) = &m.defs[0].body.kind else {
            panic!("`f` is not a lambda")
        };
        assert_eq!(p.name, "x");
        let start = p.span.start as usize;
        assert_eq!(&src[start..start + 1], "x");
        assert!(matches!(p.ty.as_deref(), Some(TypeExpr::App { head, .. }) if head == "string"));
        // The `let` desugaring builds a parameter too, and it must keep the
        // binding's own position.
        let src = "g = let y = 1 in y\n";
        let (m, _) = lower_source(src);
        let ExprKind::App(f, _) = &m.defs[0].body.kind else {
            panic!("`let` should desugar to an application")
        };
        let ExprKind::Lambda(p, _) = &f.kind else {
            panic!("the applied value should be a lambda")
        };
        let start = p.span.start as usize;
        assert_eq!(&src[start..start + 1], "y");
        assert!(p.ty.is_none());
    }

    #[test]
    fn negative_literals() {
        assert_eq!(
            body("x = -9223372036854775808"),
            ExprKind::Lit(Lit::Int(i64::MIN))
        );
        assert_eq!(body("x = - -1.5"), ExprKind::Lit(Lit::Float("1.5".into())));
        assert_eq!(body("x = -1.5"), ExprKind::Lit(Lit::Float("-1.5".into())));
    }

    /// Negating `i64::MIN` overflows. It used to panic in a debug build and
    /// wrap silently in a release one, so a doubled minus sign on the `min`
    /// literal aborted the compiler.
    #[test]
    fn negating_the_min_literal_does_not_overflow() {
        // `-(-2^63)` is `+2^63`, which is not an `i64`. Clamping back to
        // `min` keeps the lowering total and the value representable.
        assert_eq!(
            body("x = - -9223372036854775808"),
            ExprKind::Lit(Lit::Int(i64::MIN))
        );
    }

    /// A backslash that is not part of a defined escape has to survive: it is
    /// how a Windows path, a regex, or a SQL string template is written.
    /// Dropping it silently changed the value (`"a\zb"` became `"azb"`), and
    /// a trailing backslash disappeared completely.
    #[test]
    fn undefined_escapes_keep_their_backslash() {
        fn s(src: &str) -> String {
            match body(src) {
                ExprKind::Lit(Lit::Str(v)) => v,
                o => panic!("not a string: {o:?}"),
            }
        }
        // The defined escapes still resolve.
        assert_eq!(s(r#"x = "a\nb""#), "a\nb");
        assert_eq!(s(r#"x = "a\tb""#), "a\tb");
        assert_eq!(s(r#"x = "a\\b""#), r"a\b");
        assert_eq!(s(r#"x = "a\"b""#), "a\"b");
        // An undefined escape keeps both characters instead of losing one.
        assert_eq!(s(r#"x = "a\zb""#), r"a\zb");
        // `\t` is a defined escape, so a single backslash before `t` is a tab;
        // `\\t` is a literal backslash followed by `t`.
        assert_eq!(s(r#"x = "C:\tmp""#), "C:\tmp");
        assert_eq!(s(r#"x = "C:\\tmp""#), r"C:\tmp");
        // The text `"tail\"` is not a trailing backslash, it is an escaped
        // quote that leaves the literal open — the lexer reports that. A
        // backslash at the end needs the escape spelling.
        let (_, errs) = lower_source("x = \"tail\\\"\n");
        assert!(!errs.is_empty(), "an escaped quote must not close a string");
        assert_eq!(s(r#"x = "a\\""#), r"a\");
        // The same unescaping serves `sql` templates, so a literal backslash
        // reaches the backend as one rather than vanishing.
        let (m, _) = lower_source(
            "f : expr ?g ?r string -> expr ?g ?r string = sql \"REPLACE($1, '\\')\"\n",
        );
        assert_eq!(
            m.defs[0].body.kind,
            ExprKind::Sql(r"REPLACE($1, '\')".into())
        );
    }
}

/// `catalog "schema" { … }` — a module's tables, declared once.
#[cfg(test)]
mod catalog_tests {
    // Test code may assert with `unwrap`, `expect`, and indexing: a panic here is a
    // failing test, not a broken compiler.
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    /// Each entry becomes an ordinary table definition.
    ///
    /// That is the whole design: the shorthand lowers to what a person would have
    /// written, so the checker, `cagara doc`, the language server and the formatter
    /// need no case for it. The test asserts the lowered *shape* rather than the
    /// feature, because the shape is what everything downstream depends on.
    #[test]
    fn a_catalog_entry_becomes_a_table_definition() {
        let src = "catalog \"public\" {\n  users = { id = int, name = string },\n  \
                   orders = { id = int }\n}\n";
        let (m, errors) = lower_source(src);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(m.defs.len(), 2, "{:?}", m.defs);
        assert_eq!(m.defs[0].name, "users");
        assert_eq!(m.defs[1].name, "orders");
        // The declared type is `query { … }`, the row ?a table is declared as.
        let TypeExpr::App { head, args, .. } = m.defs[0].ty.as_ref().expect("a type") else {
            panic!("expected a type application: {:?}", m.defs[0].ty);
        };
        assert_eq!(head, "query");
        let TypeExpr::Record { fields, .. } = &args[0] else {
            panic!("expected a record: {:?}", args[0]);
        };
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["id", "name"]);
        // The body is `table "public" "users"`, applied one argument at a time.
        let ExprKind::App(f, args) = &m.defs[0].body.kind else {
            panic!("expected an application: {:?}", m.defs[0].body.kind);
        };
        assert_eq!(args.len(), 1);
        assert!(matches!(&args[0].kind, ExprKind::Lit(Lit::Str(s)) if s == "users"));
        let ExprKind::App(inner, first) = &f.kind else {
            panic!("expected a curried application: {:?}", f.kind);
        };
        assert!(matches!(&first[0].kind, ExprKind::Lit(Lit::Str(s)) if s == "public"));
        assert!(matches!(&inner.kind, ExprKind::Name(n) if n == "table"));
    }

    /// A `---` block above an entry documents that entry.
    ///
    /// The generated definition's span starts at the entry's name, which is what
    /// connects the two — the same rule every other definition uses.
    #[test]
    fn an_entrys_doc_block_reaches_its_definition() {
        let src = "catalog \"s\" {\n  --- The users.\n  users = { id = int }\n}\n";
        let (m, errors) = lower_source(src);
        assert!(errors.is_empty(), "{errors:?}");
        let doc = crate::docs::item_doc(src, m.defs[0].span.start as usize);
        assert_eq!(doc.as_deref(), Some("The users."));
    }

    /// The entries are definitions in source order, so a query may use them.
    #[test]
    fn entries_keep_their_order() {
        let src = "catalog \"s\" {\n  a = { x = int },\n  b = { x = int },\n  \
                   c = { x = int }\n}\n";
        let (m, _) = lower_source(src);
        let names: Vec<&str> = m.defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
    }
}
