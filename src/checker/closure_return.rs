//! A closure whose body stands in `{ }` gives a value only with `return`, as a function does.
//!
//! `|x| x * 2` needs none: there is only this one value. In `|x| { .. }`, the last line without a `return` is a line like
//! any other. If it has a value, somebody meant to give it back, or it is a call that is there for what it does. The place
//! of the closure tells which one:
//!
//! - It needs a value: then the `return` is missing.
//! - It needs none: then this is an ordinary line, and `is_result_of_closure` is false already.
//! - It takes both, and nothing uses the call that the closure is for, such as `spawn(|| { work() })`: nobody can get the
//!   value there, so nothing is lost.
//! - It takes both, and something uses the call: `let task = spawn(|| { work() })`. Only the author knows whether
//!   `task.wait()` should give what `work` gives, so this is an error, with both ways.
//!
//! Until the error is reported, the line counts as the value of the closure. So one missing `return` gives one error, and
//! not another one for each place that uses the closure.

use super::unused_lines::useless;
use super::written::{Edits, at};
use super::*;

/// The code of both errors. `kraken lint --fix` puts the `return` there, because the last line was the value until Kraken
/// 0.7.0. So a program does the same as before.
pub(crate) const CLOSURE_RETURN: &str = "closure-return";

impl<'a> FnChecker<'a> {
    /// Checks that a closure doesn't end with a value without a `return`. Its last line is `expr`, at `span`, which has a
    /// value and has been checked as the one of the closure.
    pub(super) fn check_is_returned(&mut self, expr: &'a Expr, span: Span) {
        // The compiler writes closures too, and nobody can change those.
        let Some(body) = self.closures.last().and_then(|c| c.block).filter(|body| !body.is_hidden()) else { return };
        let takes_both = self.open_closures.contains(&body) || self.can_give_nothing.contains(&body);
        if takes_both && self.in_unused_calls.contains(&body) || self.has_other_mistake(span) {
            return;
        }
        // A line that does nothing can only be there for its value.
        let found = match takes_both && useless(expr).is_none() {
            true => result_or_not(expr),
            false => not_returned(expr, body),
        };
        self.report(found);
    }

    /// Notes the closures in the call `expr`, which is a statement of its own, so that nobody uses what it gives.
    pub(super) fn note_unused_call(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Call { args, .. } => {
                for arg in args {
                    if let ExprKind::Closure(closure) = &arg.value.kind {
                        self.in_unused_calls.insert(closure.body.span);
                    }
                }
            }
            ExprKind::Try(inner) | ExprKind::ElseBlock { expr: inner, .. } => self.note_unused_call(inner),
            ExprKind::Ternary { then_expr, else_expr, .. } => {
                self.note_unused_call(then_expr);
                self.note_unused_call(else_expr);
            }
            _ => {}
        }
    }

    /// Whether something else is wrong in the line at `span`. That comes first. A closure in this line that has no `return`
    /// either doesn't count.
    #[cold]
    #[inline(never)]
    fn has_other_mistake(&self, span: Span) -> bool {
        let is_in = |d: &Diagnostic| span.start <= d.span.start && d.span.end <= span.end;
        self.diagnostics.iter().any(|d| is_in(d) && d.code != Some(CLOSURE_RETURN))
    }
}

/// The error for a closure that gets to its end, at the line `at`, without the value of the type `wanted`.
#[cold]
#[inline(never)]
pub(super) fn has_to_give(wanted: &Type, at: Span) -> Diagnostic {
    let message = match wanted {
        Type::Unknown => "this closure has to give a value".to_string(),
        ty => format!("this closure has to give a `{ty}`"),
    };
    Diagnostic::error(message, at).with_code("missing-return").with_help("write `return` and the value at the end")
}

/// The error for a value at the end of the block `body` that has no `return`.
#[cold]
#[inline(never)]
fn not_returned(expr: &Expr, body: Span) -> Diagnostic {
    let found = Diagnostic::error("this value isn't returned", expr.span).with_code(CLOSURE_RETURN);
    // `{ x * 2 }`: between the value and each of the two brackets, there is room for one space only.
    let (before, after) = (Span::new(body.start, expr.span.start), Span::new(expr.span.end, body.end));
    if before.end - before.start <= 2 && after.end - after.start <= 2 {
        let help = "a closure with `{ }` only gives back a value with `return`. For one value alone, leave out the `{ }`";
        return found.with_help(help).with_change(before, "").with_change(after, "");
    }
    let mut change = Edits::new();
    if !(returns_in_a_branch(expr) && in_each_branch(expr, &mut change)) {
        change = vec![(at(expr.span.start), "return ".to_string())];
    }
    let help = match change.len() {
        1 => "a closure with `{ }` only gives back a value with `return`, so write it before the value",
        _ => "a closure with `{ }` only gives back a value with `return`, so write it before each value",
    };
    change.into_iter().fold(found.with_help(help), |found, (place, text)| found.with_change(place, text))
}

/// The error for a call at the end of a closure whose value may be meant or not. There is no line to copy, because both
/// programs would be right.
#[cold]
#[inline(never)]
fn result_or_not(expr: &Expr) -> Diagnostic {
    Diagnostic::error("this closure doesn't say whether it gives back the value of its last line", expr.span)
        .with_code(CLOSURE_RETURN)
        .with_help("to give it back, write `return` before it. If nobody needs it, write `let _ =` before it")
}

/// The blocks of an `if`, a `when` or a block, if `expr` is one.
fn branches(expr: &Expr) -> Vec<&Block> {
    match &expr.kind {
        ExprKind::If { then_branch, else_branch, .. } => {
            let mut all = vec![then_branch];
            match else_branch.as_deref() {
                Some(ElseBranch::If(next)) => all.extend(branches(next)),
                Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => all.push(block),
                None => {}
            }
            all
        }
        ExprKind::When { arms, .. } => arms.iter().map(|arm| &arm.body).collect(),
        ExprKind::Block(block) => vec![block],
        _ => Vec::new(),
    }
}

/// Whether a branch of `expr` ends with a `return` already. Then one in front of the whole `if` would stand
/// before another one.
fn returns_in_a_branch(expr: &Expr) -> bool {
    branches(expr).iter().any(|block| match block.stmts.last().map(|last| &last.kind) {
        Some(StmtKind::Return(_)) => true,
        Some(StmtKind::Expr { expr, .. }) => returns_in_a_branch(expr),
        _ => false,
    })
}

/// Puts a `return` in front of the value of each branch that has none. False if one of them has no plain value at its end.
fn in_each_branch(expr: &Expr, change: &mut Edits) -> bool {
    branches(expr).iter().all(|block| match block.stmts.last().map(|last| &last.kind) {
        Some(StmtKind::Return(_) | StmtKind::Fail(_) | StmtKind::Break | StmtKind::Continue) => true,
        Some(StmtKind::Expr { expr, has_semi: false }) if !branches(expr).is_empty() => in_each_branch(expr, change),
        Some(StmtKind::Expr { expr, has_semi: false }) => {
            change.push((at(expr.span.start), "return ".to_string()));
            true
        }
        _ => false,
    })
}
