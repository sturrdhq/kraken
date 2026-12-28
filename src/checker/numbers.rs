//! A `&int` where an `int` is needed: `n + 1`, `if n > 3`, `let count: int = n` and `m.get("b") else 0`. The same goes for all
//! other numbers, a `bool` and a `char`.
//!
//! There, `n` is `*n`. Where nothing says that a number is needed, as in `let a = n`, it stays a pointer. And to change what a
//! `&mut int` points at, the `*` has to be written: `*n += 1`. A `&` that somebody writes in front of a number stays a mistake,
//! as in `half(&count)`: there it is one sign too many.
//!
//! The checker looks at `n` there as if it was `*n`, and notes the place in `Findings::stars`. When it is done with the
//! function, it writes each of these signs into it. So what comes after the checker only ever sees `*n`, and the program is
//! the same as the one with the signs.

use super::quoted::Values;
use super::written::is_place;
use super::*;

/// The signs that are written into a function in front of its numbers. See `Findings`.
#[derive(Default)]
pub(super) struct Signs {
    /// How many `*` are in front of each of these expressions.
    pub stars: HashMap<Span, usize>,
    /// The `0` in `m.get("b") else 0`. All of that is `*(m.get("b") else &0)`.
    pub lent: HashMap<Span, usize>,
}

impl Signs {
    pub(super) fn is_empty(&self) -> bool {
        self.stars.is_empty() && self.lent.is_empty()
    }

    /// Writes the signs of `expr` in front of it.
    pub(super) fn write(&self, expr: &mut Expr) {
        let span = expr.span;
        if let Some(count) = self.stars.get(&span) {
            with_signs(expr, UnaryOp::Deref, *count, span);
        }
        if let Some(count) = self.lent.get(&span) {
            with_signs(expr, UnaryOp::Ref, *count, span);
        }
    }
}

/// The place of the first of `count` signs in front of what is at `span`, which is also the one of the whole expression.
pub(super) fn first_sign(span: Span, op: UnaryOp, count: usize) -> Span {
    /// The numbers below are for the calls of `equals`, `filter` and others that the checker writes in another way.
    const SIGNS: usize = 16;
    span.shown().hidden(SIGNS + 2 * count + usize::from(op == UnaryOp::Ref))
}

/// Writes `count` times the sign `op` in front of `expr`, which was written at `span`.
pub(super) fn with_signs(expr: &mut Expr, op: UnaryOp, count: usize, span: Span) {
    for n in 1..=count {
        let nothing = Expr { kind: ExprKind::Literal(Literal::None), span };
        let inner = Box::new(std::mem::replace(expr, nothing));
        *expr = Expr { kind: ExprKind::Unary { op, expr: inner }, span: first_sign(span, op, n) };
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

/// Whether `ty` is a `&mut`. Such a pointer moves, and all others are copied.
fn can_change(ty: &Type) -> bool {
    matches!(ty, Type::Ref { mutable: true, .. })
}

/// How many pointers are in front of the value.
fn count_pointers(ty: &Type) -> usize {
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
            self.findings.signs.stars.remove(&span);
            return;
        }
        self.findings.signs.stars.insert(span, count_pointers(&info.ty));
        self.open_temp(info, true);
        *info = self.behind_pointers(info, span);
    }

    /// Makes the values from `before` numbers if the one after them is a number, as in `known ? n : 0` and `[n, 0]`. `ty` is
    /// their type so far. True if they did. A `&mut int` has moved away by then, so it stays a pointer.
    pub(super) fn follow_number(&mut self, ty: &mut Type, next: &Type, before: impl FnOnce() -> Values) -> bool {
        let Some(number) = number_behind(ty).filter(|_| !can_change(ty)) else { return false };
        if number != next.in_sum() {
            return false;
        }
        let (number, count) = (number.clone(), count_pointers(ty));
        let Values { others, branches, has_lent, .. } = before();
        if has_lent {
            return false;
        }
        self.findings.expr_types.extend(branches.into_iter().map(|place| (place, number.clone())));
        for place in others {
            self.findings.signs.stars.insert(place, count);
        }
        *ty = number;
        true
    }

    /// For `value else fallback` at `span`, where `value` is a pointer to a number and the fallback is a number: all of it is
    /// a number then. `unwrapped` is the value without the `else`. True if it did.
    pub(super) fn follow_fallback(&mut self, unwrapped: &mut ExprInfo, fallback: &Type, last: &Expr, span: Span) -> bool {
        let number = number_behind(&unwrapped.ty).filter(|number| *number == fallback && !can_change(&unwrapped.ty));
        let Some(number) = number.cloned() else {
            self.findings.signs.lent.remove(&last.span);
            return false;
        };
        let count = count_pointers(&unwrapped.ty);
        self.findings.signs.lent.insert(last.span, count);
        self.findings.signs.stars.insert(span, count);
        *unwrapped = ExprInfo { diverges: unwrapped.diverges, ..ExprInfo::primitive(number) };
        true
    }

    /// The help for `best = 5` or `best += 1` after `let mut best = &xs[0]`: a `given` number goes where a pointer to one is.
    pub(super) fn own_number(&self, target: &Expr, value: &Expr, given: &Type) -> Option<String> {
        let ExprKind::Ident(name) = &target.kind else { return None };
        let var = &self.vars[self.lookup_var(name)?];
        if can_change(&var.ty) || number_behind(&var.ty) != Some(given) {
            return None;
        }
        let first = self.first_values.get(&var.decl_span)?;
        let first = first.behind_ref().unwrap_or(first).text_before_dot()?;
        let own = format!("`let mut {name}: {given} = {first}`");
        Some(match value.text_before_dot().filter(|_| is_place(value)) {
            Some(text) => {
                format!("to let `{name}` point at `{text}`, write `&{text}`. For a number of its own, make it with {own}")
            }
            None => format!("`{name}` only points at a value. For a value of its own, make it with {own}"),
        })
    }

    /// The help for `*n += 1` after `let old = n`, where `n` is a `&mut int` that moved into `old` at `moved_at`.
    pub(super) fn number_before(&self, name: &str, ty: &Type, moved_at: Span) -> Option<String> {
        let number = number_behind(ty).filter(|_| can_change(ty))?;
        let (at, _) = self.first_values.iter().find(|(_, value)| value.span == moved_at)?;
        let new = self.vars.iter().find(|var| var.decl_span == *at)?;
        let (word, new) = (if new.mutable { "let mut" } else { "let" }, &new.name);
        Some(format!("`{new}` has the pointer now. To keep only the value from before, write `{word} {new}: {number} = {name}`"))
    }
}
