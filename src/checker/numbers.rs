//! A `&int` where an `int` is needed: `n + 1`, `if n > 3`, `let count: int = n` and `m.get("b") else 0`. The same goes for all
//! other numbers, a `bool` and a `char`.
//!
//! There, `n` is `*n`. Where nothing says that a number is needed, as in `let a = n`, it stays a pointer. And to change what a
//! `&mut int` points at, the `*` has to be written: `*n += 1`. A `&` that somebody writes in front of a number stays a mistake,
//! as in `half(&count)`: there it is one sign too many.
//!
//! The checker looks at `n` there as if it was `*n`, and notes the place in `Findings::stars`. When it is done with the
//! function, it writes each `*` into it. So what comes after the checker only ever sees `*n`, and the program is the same as
//! the one with the signs.
//!
//! Only `m.get("b") else 0` can't be written that way. It has the type of the number in `Findings::expr_types`, and
//! `coerce_if_needed` in ir.rs reads the number.

use super::quoted::Values;
use super::written::{Edits, in_front, is_place, with_sign};
use super::*;

/// The place of the first of `count` `*` in front of what is at `span`, which is also the one of the whole expression.
pub(super) fn first_star(span: Span, count: usize) -> Span {
    /// The numbers below are for the calls of `equals`, `filter` and others that the checker writes in another way.
    const STARS: usize = 16;
    span.shown().hidden(STARS + count)
}

/// Writes `count` times a `*` in front of `expr`, which was written at `span`.
pub(super) fn with_stars(expr: &mut Expr, count: usize, span: Span) {
    for n in 1..=count {
        let nothing = Expr { kind: ExprKind::Literal(Literal::None), span };
        let inner = Box::new(std::mem::replace(expr, nothing));
        *expr = Expr { kind: ExprKind::Unary { op: UnaryOp::Deref, expr: inner }, span: first_star(span, n) };
    }
}

/// The number, `bool` or `char` that a `ty` points at.
pub(super) fn number_behind(ty: &Type) -> Option<&Type> {
    let value = ty.behind_pointers();
    (matches!(ty, Type::Ref { .. }) && is_number(value)).then_some(value)
}

fn is_number(ty: &Type) -> bool {
    ty.is_numeric() || matches!(ty, Type::Bool | Type::Char)
}

/// Whether `expr` is written with a `&` or `&mut` in front.
pub(super) fn is_lent(expr: &Expr) -> bool {
    matches!(expr.kind, ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, .. })
}

/// `r` for `&r` and `&&r`.
pub(super) fn without_signs(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr } => without_signs(expr),
        _ => expr,
    }
}

/// Whether `ty` is a `&mut`. Such a pointer moves, and all others are copied.
fn can_change(ty: &Type) -> bool {
    matches!(ty, Type::Ref { mutable: true, .. })
}

/// Whether `ty` is a `&mut int`, or one to another number.
pub(super) fn is_changing_number(ty: &Type) -> bool {
    can_change(ty) && number_behind(ty).is_some()
}

/// How many pointers are in front of the value.
pub(super) fn count_pointers(ty: &Type) -> usize {
    match ty {
        Type::Ref { inner, .. } => 1 + count_pointers(inner),
        _ => 0,
    }
}

/// Whether an `actual` is read where `wanted` is needed.
pub(super) fn becomes_number(wanted: &Type, actual: &Type) -> bool {
    number_behind(actual) == Some(wanted.in_sum())
}

/// The type to expect of a number: that of the number itself, where a pointer to one is expected.
pub(super) fn as_number(expected: Option<&Type>) -> Option<&Type> {
    expected.map(|ty| number_behind(ty).unwrap_or(ty))
}

impl<'a> FnChecker<'a> {
    /// Checks one side of an operator, an index, or something else that only a number can be. A pointer to one is read there,
    /// whatever its type is.
    pub(super) fn check_number(&mut self, expr: &'a Expr, expected: Option<&Type>) -> ExprInfo {
        self.needs_number = true;
        self.check_expr(expr, expected)
    }

    /// The same for a value that can also be a text, as on both sides of `==`. See `check_read`.
    pub(super) fn check_operand(&mut self, expr: &'a Expr, expected: Option<&Type>, reads_numbers: bool) -> ExprInfo {
        self.needs_number = reads_numbers;
        self.check_read(expr, expected)
    }

    /// Reads the number behind the pointer `info`, the value of `expr`, if it `is_read`. `info` is still a place.
    pub(super) fn read_number_if(&mut self, is_read: impl FnOnce(&Type) -> bool, info: &mut ExprInfo, expr: &Expr) {
        let Some(number) = number_behind(&info.ty) else { return };
        let span = expr.span;
        if is_lent(expr) || !is_read(number) {
            // It can have been checked with another type before, to find out which version of a function to call.
            self.findings.stars.remove(&span);
            return;
        }
        self.findings.stars.insert(span, count_pointers(&info.ty));
        self.open_temp(info, true);
        *info = self.behind_pointers(info, span);
    }

    /// Makes the values from `before` numbers if the one after them is a number, as in `known ? n : 0` and `[n, 0]`. `ty` is
    /// their type so far. True if they did. A `&mut int` has moved away by then, so it needs a `*`.
    pub(super) fn follow_number(&mut self, ty: &mut Type, next: &Type, before: impl FnOnce() -> Values<'a>) -> bool {
        let Some(number) = number_behind(ty) else { return false };
        if number != next.in_sum() {
            return false;
        }
        let (number, count) = (number.clone(), count_pointers(ty));
        let Values { others, branches, .. } = before();
        if others.iter().any(|other| is_lent(other)) {
            return false;
        }
        if can_change(ty) {
            self.needs_star(ty, &number, &others);
            *ty = number;
            return true;
        }
        self.findings.expr_types.extend(branches.into_iter().map(|place| (place, number.clone())));
        for other in others {
            self.findings.stars.insert(other.span, count);
        }
        *ty = number;
        true
    }

    /// Reports `[n, 0]` with a `n: &mut int`. `pointers` are all values before the number.
    #[cold]
    fn needs_star(&mut self, ty: &Type, number: &Type, pointers: &[&Expr]) {
        let Some(first) = pointers.first() else { return };
        let found = Diagnostic::error(format!("type mismatch: expected `{number}`, found `{ty}`"), first.span)
            .with_code("type-mismatch")
            .with_note(format!("the number after it can't make a number of a `{ty}`"))
            .with_help("read the number with a `*`");
        let stars = "*".repeat(count_pointers(ty));
        let change = pointers.iter().flat_map(|pointer| in_front(pointer, &stars));
        self.report(change.fold(found, |found, (place, text)| found.with_change(place, text)));
    }

    /// For `value else fallback` at `span`, where `value` is a pointer to a number and the fallback is a number: all of it is
    /// a number then. `unwrapped` is the value without the `else`.
    pub(super) fn follow_fallback(&mut self, unwrapped: &mut ExprInfo, fallback: &Type, span: Span) {
        let number = number_behind(&unwrapped.ty).filter(|number| *number == fallback && !can_change(&unwrapped.ty));
        let Some(number) = number.cloned() else {
            // It can have been a number in an earlier check. Any other type here is a note from a call, for its argument.
            if self.findings.expr_types.get(&span).is_some_and(is_number) {
                self.findings.expr_types.remove(&span);
            }
            return;
        };
        self.findings.expr_types.insert(span, number.clone());
        *unwrapped = ExprInfo { diverges: unwrapped.diverges, ..ExprInfo::primitive(number) };
    }

    /// For `if let x: int = value`, where `info` is what is in `value`, a pointer to a number: `x` is the number.
    pub(super) fn read_unwrapped(&mut self, wanted: &Type, info: &mut ExprInfo) {
        if becomes_number(wanted, &info.ty) {
            let number = wanted.in_sum().clone();
            *info = ExprInfo { diverges: info.diverges, ..ExprInfo::primitive(number) };
        }
    }

    /// Adds the help for `best = 5` or `best += 1` after `let mut best = &xs[0]`, where a `given` number goes where a pointer to
    /// one is. The same for a parameter `best: &int`. None if this is something else.
    pub(super) fn own_number(&self, target: &Expr, value: &Expr, given: &Type) -> Option<(String, Edits)> {
        let ExprKind::Ident(name) = &target.kind else { return None };
        let id = self.lookup_var(name)?;
        let var = &self.vars[id];
        if can_change(&var.ty) || number_behind(&var.ty) != Some(given) {
            return None;
        }
        if self.is_param(id) {
            let help = format!("`{name}` only points at a value. For a value of its own, write `let mut {name}: {given} = {name}` first");
            return Some((help, Vec::new()));
        }
        let first = *self.first_values.get(&var.decl_span)?;
        let points = match value.text_before_dot().filter(|_| is_place(value)) {
            Some(text) => format!("to let `{name}` point at `{text}`, write `&{text}`"),
            None => format!("`{name}` only points at a value"),
        };
        // In generic code, other versions have other types.
        if !self.env.is_empty() {
            return Some((format!("{points}. For a value of its own, give it a type without a `&`"), Vec::new()));
        }
        let mut change = match self.with_type.get(&var.decl_span) {
            Some(ty) => vec![(*ty, given.to_string())],
            None => vec![(Span::new(var.decl_span.end, var.decl_span.end), format!(": {given}"))],
        };
        for other in Values::of([first]).others {
            if let Some(inner) = other.behind_ref() {
                change.extend(with_sign(other.span, inner, ""));
            }
        }
        Some((format!("{points}. For a value of its own, give `{name}` the type `{given}`"), change))
    }

    /// The help for `*n += 1` after `let old = n`, where `n` is a `&mut int` that moved into `old` at `moved_at`.
    pub(super) fn number_before(&self, name: &str, ty: &Type, moved_at: Span) -> Option<String> {
        let number = number_behind(ty).filter(|_| can_change(ty))?;
        let (at, _) = self.first_values.iter().find(|(_, value)| value.span == moved_at)?;
        let new = self.vars.iter().find(|var| var.decl_span == *at)?;
        let (word, new) = (if new.is_mut { "let mut" } else { "let" }, &new.name);
        Some(format!("`{new}` has the pointer now. To keep only the value from before, write `{word} {new}: {number} = {name}`"))
    }
}
