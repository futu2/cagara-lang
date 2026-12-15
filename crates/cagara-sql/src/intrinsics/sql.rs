//! Small sqlglot expression builders shared by the intrinsic lowerings.

use super::*;

pub(super) fn func(name: &str, args: Vec<Expr>) -> Expr {
    Expr::Function {
        name: name.into(),
        args,
        distinct: false,
        filter: None,
        over: None,
        order_by: vec![],
        within_group: false,
    }
}

/// A bare keyword argument such as `DAY` in `DATEADD(DAY, n, x)`.
pub(super) fn kw(word: &str) -> Expr {
    Expr::Column {
        table: None,
        name: word.into(),
        quote_style: QuoteStyle::None,
        table_quote_style: QuoteStyle::None,
    }
}

pub(super) fn s(v: &str) -> Expr {
    Expr::StringLiteral(v.into())
}

pub(super) fn n(v: &str) -> Expr {
    Expr::Number(v.into())
}

pub(super) fn bin(l: Expr, op: BinaryOperator, r: Expr) -> Expr {
    Expr::BinaryOp {
        left: Box::new(l),
        op,
        right: Box::new(r),
    }
}

pub(super) fn neg(e: Expr) -> Expr {
    Expr::UnaryOp {
        op: UnaryOperator::Minus,
        expr: Box::new(atomic(e)),
    }
}

pub(super) fn cast(e: Expr, data_type: DataType) -> Expr {
    Expr::Cast {
        expr: Box::new(atomic(e)),
        data_type,
    }
}

pub(super) fn case(cond: Expr, then: Expr, otherwise: Expr) -> Expr {
    Expr::Case {
        operand: None,
        when_clauses: vec![(cond, then)],
        else_clause: Some(Box::new(otherwise)),
    }
}
