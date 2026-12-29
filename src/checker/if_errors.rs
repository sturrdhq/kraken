//! `if let x = f() { .. } else err { .. }`: what to write if the error of `f` has no place, or if there is no error.

use super::fitting::{Fit, nothing};
use super::uses::Search;
use super::written::{Edits, around, at};
use super::*;

/// The `else` for an error that nobody uses yet. That no value came is often no mistake.
fn handler(is_not_received: bool) -> &'static str {
    if is_not_received { "else _ {}" } else { "else err { print(err) }" }
}

/// Moves the blocks of an `if` in by one step. A block on one line stays as it is.
fn moved_in(found: &Expr) -> Edits {
    let ExprKind::If { then_branch, else_branch, .. } = &found.kind else { return Vec::new() };
    let mut edits = Vec::new();
    let mut add = |block: &Block| {
        let mut end = block.span.start + 1;
        let mut has_lines = false;
        for stmt in &block.stmts {
            // More than a space is between the two if the statement is on a line of its own.
            if stmt.span.start > end + 2 {
                edits.push((at(stmt.span.start), "    ".to_string()));
                has_lines = true;
            }
            end = stmt.span.end;
        }
        if has_lines {
            edits.push((at(block.span.end - 1), "    ".to_string()));
        }
    };
    add(then_branch);
    match else_branch.as_deref() {
        Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => add(block),
        Some(ElseBranch::If(nested)) => edits.extend(moved_in(nested)),
        None => {}
    }
    edits
}

/// A value that the compiler knows before the program runs.
#[derive(PartialEq, PartialOrd)]
enum Known<'a> {
    Bool(bool),
    Number(f64),
    Text(&'a str),
    Empty,
}

/// What `expr` gives if the variable `name` has the value that `nothing` gives for its type `ty`.
fn known<'a>(expr: &'a Expr, name: &str, ty: &Type) -> Option<Known<'a>> {
    let known = |expr: &'a Expr| known(expr, name, ty);
    Some(match &expr.kind {
        ExprKind::Ident(found) if found == name => match ty {
            Type::Int(_) | Type::Float(_) => Known::Number(0.0),
            Type::Bool => Known::Bool(false),
            Type::Str | Type::StrView => Known::Text(""),
            _ => Known::Empty,
        },
        ExprKind::Literal(Literal::Int { value, .. }) => Known::Number(*value as f64),
        ExprKind::Literal(Literal::Float { value, .. }) => Known::Number(*value),
        ExprKind::Literal(Literal::Bool(value)) => Known::Bool(*value),
        ExprKind::Literal(Literal::Str(value)) => Known::Text(value),
        ExprKind::Unary { op: UnaryOp::Neg, expr } => match known(expr)? {
            Known::Number(value) => Known::Number(-value),
            _ => return None,
        },
        ExprKind::Unary { op: UnaryOp::Not, expr } => match known(expr)? {
            Known::Bool(value) => Known::Bool(!value),
            _ => return None,
        },
        ExprKind::Call { callee, args } if args.is_empty() => {
            let ExprKind::Field { object, field } = &callee.kind else { return None };
            match (known(object)?, &field.name[..]) {
                (Known::Text("") | Known::Empty, "len") => Known::Number(0.0),
                (Known::Text("") | Known::Empty, "is_empty") => Known::Bool(true),
                _ => return None,
            }
        }
        ExprKind::Binary { op, left, right } => {
            let (left, right) = (known(left), known(right));
            match op {
                // One side can be enough.
                BinaryOp::And if [&left, &right].contains(&&Some(Known::Bool(false))) => return Some(Known::Bool(false)),
                BinaryOp::Or if [&left, &right].contains(&&Some(Known::Bool(true))) => return Some(Known::Bool(true)),
                _ => {}
            }
            let (left, right) = (left?, right?);
            Known::Bool(match op {
                BinaryOp::And => left == Known::Bool(true) && right == Known::Bool(true),
                BinaryOp::Or => left == Known::Bool(true) || right == Known::Bool(true),
                BinaryOp::Eq => left == right,
                BinaryOp::NotEq => left != right,
                BinaryOp::Lt => left < right,
                BinaryOp::LtEq => left <= right,
                BinaryOp::Gt => left > right,
                BinaryOp::GtEq => left >= right,
                _ => return None,
            })
        }
        _ => return None,
    })
}

impl<'a> FnChecker<'a> {
    /// The error of `if let x = f() { .. }`, for what comes after the block. Reports it if nothing does. `ty` is what `f`
    /// gives, and `then` what the block gives, if somebody needs a value.
    pub(super) fn error_for_else(
        &mut self,
        (ty, error): (Type, ErrMeta),
        value: &Expr,
        block: &Block,
        then: Option<&Type>,
        other: Option<&ElseBranch>,
    ) -> Option<ErrMeta> {
        if other.is_some() {
            return Some(error);
        }
        let is_not_received = self.is_not_received(&error.ty);
        let failed = if is_not_received { "no value comes" } else { "it fails" };
        let line = match then {
            None => Some(format!(" {}", handler(is_not_received))),
            Some(then) => nothing(then).map(|value| format!(" else _ {{ {value} }}")),
        };
        let fit = match line {
            _ if self.is_version() || self.is_open(&error.ty) => None,
            Some(line) => Some(Fit::new(format!("say what happens if {failed}"), vec![(at(block.span.end), line)])),
            None => Some(Fit::new(format!("add `else err {{ ... }}` with the value for when {failed}"), Vec::new())),
        };
        let fallible = Type::Fallible { ok: Box::new(ty), err: Box::new(error.ty) };
        let found = self.unhandled_error_with(&fallible, value, fit);
        self.report(found);
        None
    }

    /// Reports a part after `else` that goes on as if nothing had failed.
    pub(super) fn hides_error(&mut self, other: &ElseBranch) {
        let help = "write `else err { ... }` to use the error, or `else _ { ... }` if it doesn't matter";
        let nested = match other {
            ElseBranch::If(nested) => Some((nested.span, nested)),
            ElseBranch::Block(block) => block.if_let().map(|(_, nested)| (block.span, nested)),
            ElseBranch::Named(..) => return,
        };
        let (what, span, change) = match (nested, other) {
            (Some((span, nested)), _) => {
                let mut change = moved_in(nested);
                change.push((at(span.start), "_ {\n    ".to_string()));
                change.push((at(span.end), "\n}".to_string()));
                ("`else if`", span, change)
            }
            (None, ElseBranch::Block(block)) => ("block", block.span, vec![(at(block.span.start), "_ ".to_string())]),
            (None, _) => return,
        };
        let found = Diagnostic::error(format!("this {what} goes on, but doesn't say that there was an error"), span);
        self.report(Fit::new(help, change).on(found.with_code("wrong-else")));
    }

    /// Leaves out the name in `else err { .. }`, if nothing in the block needs it.
    fn without_name(&self, name: &Ident, block: &Block) -> Option<Edits> {
        let is_used = Search::new(self.uses(), &name.name, &[]).in_stmts(&block.stmts).is_some();
        (!is_used).then(|| vec![(Span::new(name.span.start, block.span.start), String::new())])
    }

    /// Reports the name in `else err { .. }` where `what` can't fail.
    pub(super) fn no_error_for_name(&mut self, what: &str, name: &Ident, block: &Block) {
        let found = Diagnostic::error(format!("{what} can't fail, so this `else` gets no error"), name.span).with_code("no-error-here");
        let help = format!("leave out the `{}`", name.name);
        self.report(Fit::new(help, self.without_name(name, block).unwrap_or_default()).on(found));
    }

    /// Reports `if let x = f()` if `f` gives nothing, but can fail with `err`.
    pub(super) fn only_fails(&mut self, value: &Expr) {
        let found = self.gives_nothing(value);
        let call = value.text_with(None).unwrap_or_else(|| "...".to_string());
        self.report(found.with_help(format!("to do something if it fails, write `{call} else err {{ ... }}` without the `if`")));
    }

    /// Reports `if let x = f()` if `f` gives a `T?` and can also fail with `err`.
    pub(super) fn fails_or_none(&mut self, name: &Ident, value: &Expr, err: &Type, other: Option<&ElseBranch>) {
        let found = Diagnostic::error("this can give `none` and can also fail, so one `if let` isn't enough", value.span)
            .with_code("unhandled-error");
        let fit = self.error_first(name, value, err, other).unwrap_or_else(|| {
            let x = &name.name;
            let first = "handle the error first, with `let found = ... else err { ... }`";
            Fit::new(format!("{first}. Then ask for the value with `if let {x} = found {{ ... }}`"), Vec::new())
        });
        self.report(fit.on(found));
    }

    /// The lines for `fails_or_none`.
    fn error_first(&self, name: &Ident, value: &Expr, err: &Type, other: Option<&ElseBranch>) -> Option<Fit> {
        if self.is_version() || self.is_open(err) {
            return None;
        }
        if self.error_type.as_ref() == Some(err) {
            let mut change = match other {
                Some(ElseBranch::Named(name, block)) => self.without_name(name, block)?,
                _ => Vec::new(),
            };
            change.extend(around(value, "try ", ""));
            return Some(Fit::new(format!("give the error to whoever calls {} {}", self.this_function(), fitting::TO_CALLER), change));
        }
        // The new line has to be right in front of the whole statement, and it has to leave.
        let (stmt, after) = self.remaining_scopes.last()?.remaining.split_first()?;
        let StmtKind::Expr { expr: Expr { kind: ExprKind::If { cond, then_branch, .. }, .. }, .. } = &stmt.kind else { return None };
        let ExprKind::Let { value: found, mutable, ty: None, .. } = &cond.kind else { return None };
        if found.span != value.span || self.return_type != Type::Void || self.in_closure() {
            return None;
        }
        let is_free = |free: &&str| *free != name.name && self.lookup_var(free).is_none();
        let first = ["found", "result", "value"].into_iter().find(is_free)?;
        let mut leave = "err { print(err); return }".to_string();
        let mut change = Vec::new();
        if let Some(ElseBranch::Named(error, block)) = other {
            let whole = vec![(Span::new(then_branch.span.end, block.span.end), String::new())];
            change = match (self.without_name(error, block), &block.stmts[..]) {
                (Some(_), []) => {
                    leave = "_ { return }".to_string();
                    whole
                }
                (Some(change), _) => change,
                // The block for the error moves into the new line.
                (None, [Stmt { kind: StmtKind::Expr { expr, .. }, .. }]) => {
                    // A `..` stands for something that is too long to repeat it.
                    let text = expr.text_with(None).filter(|text| !text.contains(".."))?;
                    leave = format!("{} {{ {text}; return }}", error.name);
                    whole
                }
                _ => return None,
            };
        }
        let mutable = if *mutable { "mut " } else { "" };
        change.push((Span::new(stmt.span.start, value.span.start), format!("let {first} = ")));
        change.push((at(value.span.end), format!(" else {leave}\nif let {mutable}{} = {first}", name.name)));
        let more = if after.is_empty() { "" } else { ". With this, the rest of the function doesn't run after an error" };
        Some(Fit::new(format!("handle the error first, then ask for the value{more}"), change))
    }

    /// What to write for `if let x = f(); x > 5 { .. }`, if `else 0` behind the call isn't right there.
    pub(super) fn before_condition(&self, ok: &Type, err: &Type, value: &Expr) -> Option<Fit> {
        let (first, nested) = if_let(self.remaining_scopes.last()?.remaining)?;
        let (StmtKind::Let { name, value: whole, .. }, ExprKind::If { cond, then_branch, else_branch }) = (&first.kind, &nested.kind) else {
            return None;
        };
        if whole.span != value.span || matches!(ok, Type::Optional(_) | Type::Void) {
            return None;
        }
        let x = &name.name;
        if else_branch.is_some() {
            let first = match value.text_with(None) {
                Some(call) => format!("let {x} = {call} else ..."),
                None => format!("let {x} = ... else ..."),
            };
            let why = "the `else` here could mean that the call failed, or that the condition is false";
            return Some(Fit::new(format!("handle the error before the `if`, with `{first}`, because {why}"), Vec::new()));
        }
        let stays_out = nothing(ok).is_some() && known(cond, x, ok) == Some(Known::Bool(false));
        if stays_out && !self.is_not_received(err) {
            return None;
        }
        let mut change = moved_in(nested);
        change.push((Span::new(value.span.end, cond.span.start), " {\n    if ".to_string()));
        change.push((at(then_branch.span.end), format!("\n}} {}", handler(self.is_not_received(err)))));
        Some(Fit::new(format!("ask for the condition inside, because there is no `{x}` if the call fails"), change))
    }
}
