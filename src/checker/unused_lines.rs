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
    /// Another line stands before it, which is `before`. `value` is the value at the end of that line, if it is one
    /// that could go on in the next line. `has_left` is true if the code has left before this line, with `return`,
    /// `fail`, `break` or `continue`: then a `return` in front of it would never be reached either.
    Later { before: Span, value: Option<Span>, has_left: bool },
}

impl Line {
    /// The line `i` of `lines`. `has_left` is true if one of the lines before it leaves.
    pub(super) fn at(lines: &[Stmt], i: usize, has_left: bool) -> Self {
        let Some(before) = i.checked_sub(1).and_then(|i| lines.get(i)) else { return Line::First };
        let value = match &before.kind {
            StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } | StmtKind::Fail(value) => Some(value),
            StmtKind::Return(value) => value.as_ref(),
            StmtKind::Expr { expr, has_semi: false } => Some(expr),
            _ => None,
        };
        // After a `}`, an operator would not join the two lines.
        let value = value.filter(|value| !ends_with_block(value)).map(|value| value.span);
        Line::Later { before: before.span, value, has_left }
    }

    fn has_left(self) -> bool {
        matches!(self, Line::Later { has_left: true, .. })
    }
}

/// True if `expr` ends with a block in `{ }`.
fn ends_with_block(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If { .. } | ExprKind::When { .. } | ExprKind::Block(_) | ExprKind::ElseBlock { .. } => true,
        ExprKind::Closure(closure) => closure.is_block,
        _ => false,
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
/// Also where the rest of the line starts after it.
fn starts_with_operator(expr: &Expr) -> Option<(&'static str, usize)> {
    match &expr.kind {
        ExprKind::Closure(closure) if closure.params.is_empty() && !closure.is_block => {
            Some(("||", closure.body.stmts.first().map_or(closure.body.span.start, |line| line.span.start)))
        }
        ExprKind::Unary { op: UnaryOp::Neg, expr } => Some(("-", expr.span.start)),
        ExprKind::Unary { op: UnaryOp::Ref, expr } => Some(("&", expr.span.start)),
        ExprKind::Unary { op: UnaryOp::Deref, expr } => Some(("*", expr.span.start)),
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
    /// True if `=` could give `place` a new value: a variable, a field or an item of one, or `*p`. Not a call, a
    /// constant or a function.
    fn can_get_value(&self, place: &Expr) -> bool {
        match &place.kind {
            ExprKind::Ident(name) => self.lookup_var(name).is_some(),
            ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => self.can_get_value(object),
            ExprKind::Unary { op: UnaryOp::Deref, .. } => true,
            _ => false,
        }
    }

    /// The help for the name of a function alone: it was probably meant as a call.
    fn call_it(&self, expr: &Expr, ty: &Type) -> Option<String> {
        let ExprKind::Ident(name) = &expr.kind else { return None };
        let Type::Fn(f) = ty else { return None };
        if self.lookup_var(name).is_some() {
            return None;
        }
        Some(match f.params.is_empty() {
            true => format!("to call it, write `{name}()`"),
            false => format!("to call it, write its values in `( )` after `{name}`"),
        })
    }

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
        lines.contains(&expr.span) && stmts::is_assignable(self.registry, &self.return_type, ty)
    }

    /// Reports a line that is only a value which nobody uses, and says if it did. `line` says whether another line of
    /// the same block stands before it, and whether the code has left before it. The last line of an `else` block that
    /// has to give a value has an error of its own already if it ends with `;`: the block gives no value.
    pub(super) fn reject_unused_value(&mut self, expr: &Expr, info: &ExprInfo, line: Line) -> bool {
        let Some(what) = useless(expr) else { return false };
        if self.else_value_end == Some(expr.span) || expr.span.is_hidden() || info.ty.is_error() || info.diverges {
            return false;
        }
        // After a line that leaves, a `return` in front of this one would never be reached.
        let gives_back = !line.has_left() && self.is_value_of_function(expr, &info.ty);
        let operator = starts_with_operator(expr).filter(|_| !gives_back);
        if let (Some((op, rest)), Line::Later { before, value, .. }) = (operator, line) {
            let found = line_of_its_own(expr, op, rest, before, value);
            self.report(found);
            return true;
        }
        let help = match &expr.kind {
            _ if gives_back => {
                self.said_return = true;
                format!("to give it back from {}, write `return` in front of it", self.this_function())
            }
            ExprKind::Binary { op: BinaryOp::Eq, .. } if self.is_test() && !self.in_closure() => {
                "to check it, write `assert(` in front of it and `)` after it".to_string()
            }
            ExprKind::Binary { left, op: BinaryOp::Eq, .. } if self.can_get_value(left) => match simple_place(left) {
                Some(name) => format!("to give `{name}` a new value, write `=` instead of `==`"),
                None => "to give it a new value, write `=` instead of `==`".to_string(),
            },
            _ => self.call_it(expr, &info.ty).unwrap_or_else(|| "leave it out, or use it".to_string()),
        };
        let found = Diagnostic::error(format!("nothing uses this {what}"), expr.span)
            .with_code(UNUSED_VALUE)
            .with_help(help);
        self.report(found);
        true
    }
}

/// The error for a line that starts with an operator after another line: it was probably meant as the end of that one.
/// `op` is the operator, `rest` is where the line goes on after it, `before` is the line before, and `value` the value
/// at its end, if the operator could join the two.
fn line_of_its_own(expr: &Expr, op: &str, rest: usize, before: Span, value: Option<Span>) -> Diagnostic {
    let mut found = Diagnostic::error("this line does nothing", expr.span)
        .with_code(UNUSED_VALUE)
        .with_primary_label("so this is a line of its own")
        .with_help(format!("to go on with the line before, put the `{op}` at its end"));
    if before.is_hidden() {
        return found;
    }
    found = found.with_label(Span::new(before.end.saturating_sub(1), before.end), "the line ends here");
    if let Some(value) = value.filter(|value| !value.is_hidden()) {
        let end = Span::new(value.end, value.end);
        found = found.with_change(end, format!(" {op}")).with_change(Span::new(expr.span.start, rest), String::new());
    }
    found
}
