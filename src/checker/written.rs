//! Changes to what is written in the program, for the lines that a help shows.

use crate::ast::{Expr, ExprKind, Literal, UnaryOp};
use crate::span::Span;

/// Each place that changes, and what stands there then.
pub(super) type Edits = Vec<(Span, String)>;

pub(super) fn at(place: usize) -> Span {
    Span::new(place, place)
}

/// True if this was written with brackets around it.
pub(super) fn has_brackets(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Binary { left: first, .. }
        | ExprKind::Ternary { cond: first, .. }
        | ExprKind::Cast { expr: first, .. }
        | ExprKind::ElseValue { expr: first, .. }
        | ExprKind::ElseBlock { expr: first, .. } => expr.span.start < first.span.start,
        ExprKind::Unary { expr: last, .. } | ExprKind::Try(last) => last.span.end < expr.span.end,
        _ => false,
    }
}

/// True if a sign such as `*` in front of this counts for all of it.
pub(super) fn is_one(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Unary { .. }) || is_one_with_dot(expr)
}

/// True if a `.` behind this counts for all of it.
pub(super) fn is_one_with_dot(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(literal) => !matches!(literal, Literal::Int { .. } | Literal::Float { .. }),
        ExprKind::Format(_) | ExprKind::Ident(_) | ExprKind::List(_) | ExprKind::ArrayRepeat { .. } | ExprKind::Map(_) => true,
        ExprKind::Call { .. } | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::TypeArgs { .. } => true,
        _ => has_brackets(expr),
    }
}

/// Puts `before` and `after` around a value.
pub(super) fn around(value: &Expr, before: &str, after: &str) -> Edits {
    let both = [(at(value.span.start), before.to_string()), (at(value.span.end), after.to_string())];
    both.into_iter().filter(|(_, text)| !text.is_empty()).collect()
}

/// A `&&` is no two pointers, so there is a bracket between them.
fn is_double(sign: &str, value: &Expr) -> bool {
    sign == "&" && matches!(&value.kind, ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, .. }) && !has_brackets(value)
}

/// Writes `sign` in front of a value.
pub(super) fn in_front(value: &Expr, sign: &str) -> Edits {
    match (is_one(value) || matches!(value.kind, ExprKind::Literal(_))) && !is_double(sign, value) {
        true => around(value, sign, ""),
        false => around(value, &format!("{sign}("), ")"),
    }
}

/// Puts `after` behind a value, such as `.copy()` or ` as int`, and brackets around the value if it needs them there.
pub(super) fn behind(value: &Expr, before: &str, after: &str) -> Edits {
    let is_word = matches!(value.kind, ExprKind::Literal(_) | ExprKind::Cast { .. }) || is_one(value);
    match if after.starts_with('.') { is_one_with_dot(value) } else { is_word } {
        true => around(value, before, after),
        false => around(value, &format!("{before}("), &format!("){after}")),
    }
}

/// Writes `.copy()` behind a value.
pub(super) fn copied(value: &Expr) -> Edits {
    behind(value, "", ".copy()")
}

/// Writes `.copy()` behind what a `&mut` leads to.
pub(super) fn copied_from_behind(value: &Expr) -> Edits {
    match is_one(value) {
        true => around(value, "(*", ").copy()"),
        false => around(value, "(*(", ")).copy()"),
    }
}

/// Writes another `sign` for the one in `&x`, `*x` or `&mut x`, where `span` is all of it and `inner` the `x`. Brackets around
/// both aren't needed after that.
pub(super) fn with_sign(span: Span, inner: &Expr, sign: &str) -> Edits {
    let (first, last) = (Span::new(span.start, inner.span.start), Span::new(inner.span.end, span.end));
    if is_double(sign, inner) {
        return vec![(first, format!("{sign}(")), (last, ")".to_string())];
    }
    let mut change = vec![(first, sign.to_string())];
    if last.start < last.end {
        change.push((last, String::new()));
    }
    change
}

/// Takes the sign away, and gives a copy of what is behind it.
pub(super) fn copy_without_sign(span: Span, inner: &Expr) -> Edits {
    let mut change = with_sign(span, inner, "");
    change.extend(copied(inner));
    change
}

/// True for a variable or a part of one, which can still be used after this.
pub(super) fn is_place(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Ident(_) | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Unary { op: UnaryOp::Deref, .. }
    )
}

/// True for a value that is made right here, so that nothing else can use it.
pub(super) fn is_new(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Literal(_)
            | ExprKind::Format(_)
            | ExprKind::List(_)
            | ExprKind::ArrayRepeat { .. }
            | ExprKind::Map(_)
            | ExprKind::Call { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Cast { .. }
    )
}

/// `` `users[0]` ``, or "this value" for something longer.
pub(super) fn name_of(value: &Expr) -> String {
    let text = value.text_before_dot().filter(|text| text.len() < 30);
    text.map_or("this value".to_string(), |text| format!("`{text}`"))
}
