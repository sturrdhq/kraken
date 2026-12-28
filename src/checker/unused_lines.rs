//! A line that is only a value which nobody uses. It is nearly always a mistake: `a == b` written for `a = b`, or the
//! end of a long expression on a line of its own. A line ends where its expression can end, so in
//!
//! ```text
//! let found = small(x)
//!     || is_seven(x)
//! ```
//!
//! the second line is a closure that nobody calls, and `found` is only `small(x)`. The same goes for a line that starts
//! with `-`, `&`, `*`, `(` or `[`.

use super::wording::simple_place;
use super::*;

/// What a line that is only this value makes, if it does nothing else. A call does something, also with `try`, `else`
/// or `? :` around it, and so do `if`, `when` and a block, whose own lines are checked one by one.
fn useless(expr: &Expr) -> Option<&'static str> {
    let does_something = |e: &Expr| useless(e).is_none();
    let what = match &expr.kind {
        ExprKind::Call { .. }
        | ExprKind::If { .. }
        | ExprKind::When { .. }
        | ExprKind::Block(_)
        | ExprKind::Let { .. }
        | ExprKind::ElseBlock { .. } => return None,
        ExprKind::Try(inner) => return useless(inner),
        ExprKind::ElseValue { expr, fallback } if does_something(expr) || does_something(fallback) => return None,
        ExprKind::Ternary { then_expr, else_expr, .. } if does_something(then_expr) || does_something(else_expr) => {
            return None;
        }
        // `ready && start()` runs `start()` only if `ready` is true.
        ExprKind::Binary { op: BinaryOp::And | BinaryOp::Or, right, .. } if does_something(right) => return None,
        ExprKind::Closure(_) => "closure",
        ExprKind::Binary { op, .. } => match op {
            BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                "comparison"
            }
            BinaryOp::And | BinaryOp::Or => "condition",
            _ => "calculation",
        },
        ExprKind::Unary { op: UnaryOp::Neg | UnaryOp::Not | UnaryOp::BitNot, .. }
        | ExprKind::Cast { .. }
        | ExprKind::Range { .. }
        | ExprKind::Ternary { .. } => "calculation",
        ExprKind::List(_) | ExprKind::ArrayRepeat { .. } => "list",
        ExprKind::Map(_) => "map",
        ExprKind::Literal(Literal::Str(_)) | ExprKind::Format(_) => "text",
        ExprKind::Ident(_) | ExprKind::TypeArgs { .. } => "name",
        ExprKind::Field { .. } => "field",
        ExprKind::Index { .. } => "item",
        ExprKind::Literal(_) | ExprKind::Unary { .. } | ExprKind::ElseValue { .. } => "value",
    };
    Some(what)
}

/// The operator that the line starts with, if it is one that also stands between two values. Then the line was
/// probably meant as the end of the line before.
fn starts_with_operator(expr: &Expr) -> Option<&'static str> {
    match &expr.kind {
        ExprKind::Closure(closure) if closure.params.is_empty() => Some("||"),
        ExprKind::Unary { op: UnaryOp::Neg, .. } => Some("-"),
        ExprKind::Unary { op: UnaryOp::Ref, .. } => Some("&"),
        ExprKind::Unary { op: UnaryOp::Deref, .. } => Some("*"),
        _ => None,
    }
}

impl<'a> FnChecker<'a> {
    /// Reports a line that is only a value which nobody uses, and says if it did. `after_line` is true if another line
    /// of the same block stands before it.
    pub(super) fn reject_unused_value(&mut self, expr: &Expr, info: &ExprInfo, after_line: bool) -> bool {
        let Some(what) = useless(expr) else { return false };
        if expr.span.is_hidden() || info.ty.is_error() || info.diverges {
            return false;
        }
        let help = match (&expr.kind, starts_with_operator(expr)) {
            (_, Some(op)) if after_line => {
                format!("to go on with the line before, put `{op}` at the end of it and not at the start of this line")
            }
            (ExprKind::Binary { left, op: BinaryOp::Eq, .. }, _) => match simple_place(left) {
                Some(name) => format!("to give `{name}` a new value, write `=` instead of `==`"),
                None => "to give it a new value, write `=` instead of `==`".to_string(),
            },
            _ => "leave it out, or use it".to_string(),
        };
        let found = Diagnostic::error(format!("nothing uses this {what}"), expr.span)
            .with_code("unused-value")
            .with_help(help);
        self.report(found);
        true
    }
}
