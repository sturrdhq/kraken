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
    /// Another line stands before it, which is `before`. `join` says whether this line could be the end of that one.
    /// `has_left` is true if the code has left before this line, with `return`, `fail`, `break` or `continue`: then a
    /// `return` in front of it would never be reached either.
    Later { before: Span, join: Join, has_left: bool },
}

/// Whether a line that starts with an operator could be the end of the line before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Join {
    /// No: the line before is a value alone, `break`, `continue`, `return` alone or a loop. Joining them would give
    /// something that does nothing either, such as `print(a) - b`.
    No,
    /// Yes, but its value ends with `}`, so there are no lines to copy.
    Words,
    /// Yes, at the end of this value.
    Lines(Span),
}

impl Line {
    /// The line `i` of `lines`. `has_left` is true if one of the lines before it leaves.
    pub(super) fn at(lines: &[Stmt], i: usize, has_left: bool) -> Self {
        let Some(before) = i.checked_sub(1).and_then(|i| lines.get(i)) else { return Line::First };
        let value = match &before.kind {
            StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } | StmtKind::Fail(value) => Some(value),
            StmtKind::Return(value) => value.as_ref(),
            // A value alone only goes on if it is the end of the line before it itself, as `|| b` after `|| a`.
            StmtKind::Expr { expr, has_semi: false } if starts_with_operator(expr).is_some() => Some(expr),
            _ => None,
        };
        let join = match value {
            None => Join::No,
            // After a `}`, an operator would not join the two lines.
            Some(value) if ends_with_block(value) => Join::Words,
            Some(value) => Join::Lines(value.span),
        };
        Line::Later { before: before.span, join, has_left }
    }

    pub(super) fn has_left(self) -> bool {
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
pub(super) fn useless(expr: &Expr) -> Option<&'static str> {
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
/// probably meant as the end of the line before. Also where the operator stands, and where the rest of the line starts
/// after it. In `- b * 2` the `-` belongs to `b` only, so the first value of a calculation counts.
fn starts_with_operator(expr: &Expr) -> Option<(&'static str, usize, usize)> {
    match &expr.kind {
        ExprKind::Closure(closure) if closure.params.is_empty() && !closure.is_block => {
            let rest = closure.body.stmts.first().map_or(closure.body.span.start, |line| line.span.start);
            Some(("||", expr.span.start, rest))
        }
        ExprKind::Unary { op: UnaryOp::Neg, expr: inner } => Some(("-", expr.span.start, inner.span.start)),
        ExprKind::Unary { op: UnaryOp::Ref, expr: inner } => Some(("&", expr.span.start, inner.span.start)),
        ExprKind::Unary { op: UnaryOp::Deref, expr: inner } => Some(("*", expr.span.start, inner.span.start)),
        ExprKind::Binary { left: first, .. }
        | ExprKind::Cast { expr: first, .. }
        | ExprKind::Ternary { cond: first, .. }
        | ExprKind::ElseValue { expr: first, .. } => starts_with_operator(first),
        ExprKind::Range { start: Some(first), .. } => starts_with_operator(first),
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
                    ElseBranch::Block(block) | ElseBranch::Named(_, block) => {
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
        // A function of a module has the module in its name, as `std/sync.yield_now` for `sync.yield_now`, and the
        // module can have another name here. Its own name is the same everywhere.
        let own = name.rsplit(['/', '.', ':']).next().unwrap_or(name);
        Some(match (f.params.is_empty(), own == name) {
            (true, true) => format!("to call it, write `{name}()`"),
            (true, false) => format!("to call it, write `()` after `{own}`"),
            (false, _) => format!("to call it, write its values in `( )` after `{own}`"),
        })
    }

    /// True if the line `expr` is a place where the function gets to its end, so that the error that a `return` is
    /// missing can point at it: with `return` in front, if the value fits, and else with a `return` after it.
    fn is_end_of_function(&self, expr: &Expr) -> bool {
        if self.in_closure() || self.return_type == Type::Void || self.return_type.is_error() {
            return false;
        }
        let mut lines = Vec::new();
        if let Some(body) = self.body {
            last_lines(body, &mut lines);
        }
        lines.contains(&expr.span)
    }

    /// Where the operator is if the line `expr` starts with one and gets the error that it does nothing, as the end of
    /// the line before. The same as in `reject_unused_value`, as far as it is known before the line is checked.
    pub(super) fn line_operator(&self, expr: &Expr, line: Line) -> Option<usize> {
        let can_join = matches!(line, Line::Later { join, .. } if join != Join::No);
        let is_reported = useless(expr).is_some() && self.else_value_end != Some(expr.span) && !expr.span.is_hidden();
        let kept = !line.has_left() && self.is_end_of_function(expr);
        let (_, at, _) = starts_with_operator(expr)?;
        (can_join && is_reported && !kept).then_some(at)
    }

    /// The closure of `let ok = a` and then `|| b` on a line of its own, which gets the error that it does nothing:
    /// what it can't take along doesn't count, because it was meant as the end of a condition. The rest of its body is
    /// checked as usual.
    pub(super) fn check_closure_of_line(&mut self, closure: &'a Closure, expected: Option<&Type>, at: Span) -> ExprInfo {
        let before = self.diagnostics.len();
        let info = self.check_kept_closure(closure, expected, at);
        let new = self.diagnostics.split_off(before);
        let is_kept = |found: &Diagnostic| {
            matches!(found.code, Some("borrow-in-task" | "move-through-pointer" | "closure-moves" | "closure-gives" | "closure-changes-copy"))
        };
        self.diagnostics.extend(new.into_iter().filter(|found| !is_kept(found)));
        if !info.ty.is_error() || self.diagnostics.len() > before {
            return info;
        }
        // Something that the line does nothing with.
        ExprInfo { ty: Type::Void, ..ExprInfo::error() }
    }

    /// Reports a line that is only a value which nobody uses, and says if it did. `line` says whether another line of
    /// the same block stands before it, and whether the code has left before it. The last line of an `else` block that
    /// has to give a value has an error of its own already if it ends with `;`: the block gives no value.
    pub(super) fn reject_unused_value(&mut self, expr: &Expr, info: &ExprInfo, line: Line) -> bool {
        let Some(what) = useless(expr) else { return false };
        if self.else_value_end == Some(expr.span) || expr.span.is_hidden() || info.ty.is_error() || info.diverges {
            return false;
        }
        // A value that the function could give back gets the error that a `return` is missing, at the end of the
        // function, with `return` in front of it. If the function can't get to its end, that error doesn't come, and
        // then this one does: `check_body` decides. After a line that leaves, a `return` would never be reached.
        let kept = !line.has_left() && self.is_end_of_function(expr);
        let operator = starts_with_operator(expr).filter(|_| !kept);
        if let (Some((op, at, rest)), Line::Later { before, join, .. }) = (operator, line)
            && join != Join::No
        {
            let found = line_of_its_own(expr, op, Span::new(at, rest), before, join);
            self.report(found);
            return true;
        }
        let help = match &expr.kind {
            _ if self.is_test() && !self.in_closure() && is_check(expr, &info.ty) => {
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
        // The line goes through the rest of the checks, which write down what it gives for that error.
        if kept {
            self.kept_values.push(found);
            return false;
        }
        self.report(found);
        true
    }
}

/// True if a line with this value in a test was probably meant as a check: a comparison, a condition or `!a`.
fn is_check(expr: &Expr, ty: &Type) -> bool {
    *ty == Type::Bool
        && match &expr.kind {
            ExprKind::Binary { op, .. } => matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::NotEq
                    | BinaryOp::Lt
                    | BinaryOp::LtEq
                    | BinaryOp::Gt
                    | BinaryOp::GtEq
                    | BinaryOp::And
                    | BinaryOp::Or
            ),
            ExprKind::Unary { op: UnaryOp::Not, .. } => true,
            _ => false,
        }
}

/// The error for a line that starts with an operator after another line: it was probably meant as the end of that one.
/// `op` is the operator, `sign` is it and the spaces after it, `before` is the line before, and `join` says where the
/// operator would go there.
fn line_of_its_own(expr: &Expr, op: &str, sign: Span, before: Span, join: Join) -> Diagnostic {
    let mut found = Diagnostic::error("this line does nothing", expr.span)
        .with_code(UNUSED_VALUE)
        .with_primary_label("so this is a line of its own")
        .with_help(format!("to go on with the line before, put the `{op}` at its end"));
    if before.is_hidden() {
        return found;
    }
    found = found.with_label(Span::new(before.end.saturating_sub(1), before.end), "the line ends here");
    if let Join::Lines(value) = join
        && !value.is_hidden()
    {
        let end = Span::new(value.end, value.end);
        found = found.with_change(end, format!(" {op}")).with_change(sign, String::new());
    }
    found
}

/// Leaves out the lines to copy if the line before ends with `;`: the operator would come in front of it. Only the text
/// of the file shows that. `source` gives the text of the file with a place, and where in the program it starts.
pub(crate) fn without_semicolon<'s>(error: &mut Diagnostic, source: impl Fn(usize) -> (&'s str, usize)) {
    let Some((end, _)) = error.change.first().filter(|_| error.code == Some(UNUSED_VALUE)) else { return };
    let (text, start) = source(end.start);
    let after = text.get(end.start.saturating_sub(start)..).unwrap_or_default();
    if after.trim_start_matches([' ', '\t']).starts_with(';') {
        error.change.clear();
    }
}
