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

/// The code of the error for a line that is only a value which nobody uses.
const UNUSED_VALUE: &str = "unused-value";

/// Where in its block the line stands that is checked now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Line {
    /// The first line, or one that isn't in a block.
    #[default]
    First,
    /// Another line stands before it.
    Later,
    /// The last line of an `else` block, with other lines before it or not.
    LastOfElse,
}

impl Line {
    /// The line `i` of a block with `len` lines.
    pub(super) fn at(i: usize) -> Self {
        if i > 0 { Line::Later } else { Line::First }
    }
}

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
        // `none` alone has an error of its own, which knows that a `return` may be missing.
        ExprKind::Literal(Literal::None) => return None,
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

/// The lines that would give the value of a function with the body `block`, if they had a `return`: its last line, and
/// if that is an `if`, a `when` or a block, their own last lines.
fn last_lines(block: &Block, out: &mut Vec<Span>) {
    let Some(Stmt { kind: StmtKind::Expr { expr, .. }, .. }) = block.stmts.last() else {
        return;
    };
    out.push(expr.span);
    match &expr.kind {
        ExprKind::If { then_branch, else_branch, .. } => {
            last_lines(then_branch, out);
            let mut next = else_branch.as_deref();
            while let Some(branch) = next {
                next = match branch {
                    ElseBranch::Block(block) => {
                        last_lines(block, out);
                        None
                    }
                    ElseBranch::If(Expr { kind: ExprKind::If { then_branch, else_branch, .. }, .. }) => {
                        last_lines(then_branch, out);
                        else_branch.as_deref()
                    }
                    ElseBranch::If(_) => None,
                };
            }
        }
        ExprKind::When { arms, .. } => arms.iter().for_each(|arm| last_lines(&arm.body, out)),
        ExprKind::Block(block) => last_lines(block, out),
        _ => {}
    }
}

impl<'a> FnChecker<'a> {
    /// True if the line `expr` with a value of the type `ty` would give the value of the function, with a `return` in
    /// front of it.
    fn is_value_of_function(&self, expr: &Expr, ty: &Type) -> bool {
        if self.in_closure() || self.return_type == Type::Void || self.return_type.is_error() {
            return false;
        }
        let mut lines = Vec::new();
        if let Some(body) = self.body {
            last_lines(body, &mut lines);
        }
        lines.contains(&expr.span) && stmts::is_assignable(&self.registry, &self.return_type, ty)
    }

    /// Reports a line that is only a value which nobody uses, and says if it did. `after_line` is true if another line
    /// of the same block stands before it. The last line of an `else` block has an error of its own already: the block
    /// has to end with `return`, `fail`, `break` or `continue`.
    pub(super) fn reject_unused_value(&mut self, expr: &Expr, info: &ExprInfo, line: Line) -> bool {
        let Some(what) = useless(expr) else { return false };
        let after_line = line != Line::First;
        if line == Line::LastOfElse || expr.span.is_hidden() || info.ty.is_error() || info.diverges {
            return false;
        }
        let help = match (&expr.kind, starts_with_operator(expr)) {
            _ if self.is_value_of_function(expr, &info.ty) => {
                self.said_return = true;
                format!("to give it back from {}, write `return` in front of it", self.this_function())
            }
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
            .with_code(UNUSED_VALUE)
            .with_help(help);
        self.report(found);
        true
    }
}
