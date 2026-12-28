//! The errors for a value where a pointer to it is needed, such as `greet(ada)` for `greet(&ada)`.

use super::wording::Wanted;
use super::written::{Edits, at, copied, in_front, name_of, with_sign};
use super::*;
use crate::ast::{Node, in_block};

/// The type behind the pointer that is needed, and whether something can be changed through it.
fn pointed_at(expected: &Type) -> Option<(bool, &Type)> {
    match expected {
        Type::Optional(inner) => pointed_at(inner).filter(|_| !matches!(**inner, Type::Optional(_))),
        Type::Ref { mutable, inner } => Some((*mutable, inner)),
        Type::StrView => Some((false, &Type::Str)),
        _ => None,
    }
}

/// `User?` for a `&User?`.
fn without_pointer(expected: &Type) -> Option<String> {
    let mark = if matches!(expected, Type::Optional(_)) { "?" } else { "" };
    pointed_at(expected).map(|(_, inner)| format!("{inner}{mark}"))
}

/// The values that an `if` or a `when` can give, or the value itself.
fn choices<'e>(value: &'e Expr, all: &mut Vec<&'e Expr>) {
    let mut of_block = |block: &'e Block| {
        if let Some(Stmt { kind: StmtKind::Expr { expr: last, .. }, .. }) = block.stmts.last() {
            choices(last, all);
        }
    };
    match &value.kind {
        ExprKind::If { then_branch, else_branch, .. } => {
            of_block(then_branch);
            match else_branch.as_deref() {
                Some(ElseBranch::Block(block)) => of_block(block),
                Some(ElseBranch::If(next)) => choices(next, all),
                None => {}
            }
        }
        ExprKind::When { arms, .. } => arms.iter().for_each(|arm| of_block(&arm.body)),
        ExprKind::Ternary { then_expr, else_expr, .. } => {
            choices(then_expr, all);
            choices(else_expr, all);
        }
        _ => all.push(value),
    }
}

impl FnChecker<'_> {
    /// Says why a pointer is needed here, and shows the line with the `&`. None if the types differ in more than that.
    pub(super) fn needs_reference(
        &self,
        expected: &Type,
        actual: &ExprInfo,
        value: Option<&Expr>,
        wanted: Wanted,
    ) -> Option<(String, Edits)> {
        let (mutable, inner) = pointed_at(expected)?;
        // A `&xs` of an array fits a `&[int]` too.
        let is_array = matches!((inner, &actual.ty), (Type::List(a), Type::Array(b, _)) if a == b && !mutable);
        let only_reads = mutable && matches!(&actual.ty, Type::Ref { mutable: false, inner: given } if **given == *inner);
        if actual.ty != *inner && !is_array && !only_reads {
            return None;
        }
        let sign = if mutable { "&mut " } else { "&" };
        let is_open = !self.env.is_empty();
        let Some(value) = value.filter(|value| !is_open && !value.span.is_hidden()) else {
            return (!matches!(wanted, Wanted::Return(_))).then(|| (format!("write `{}` in front of it", sign.trim()), Vec::new()));
        };
        if only_reads {
            return self.needs_mut(expected, value, wanted);
        }
        if let Wanted::Return(result) = wanted {
            return Some(self.returned(expected, inner, actual, value, (sign, result)));
        }
        let name = name_of(value);
        let why = match (wanted, mutable) {
            (Wanted::Param(_), false) => format!("the function only reads {name}, so write a `&` in front"),
            (Wanted::Param(_), true) => format!("the function changes {name}, so write `&mut` in front"),
            (_, false) => format!("a `{expected}` only points at a value, so write a `&` in front of {name}"),
            (_, true) => format!("a `{expected}` points at a value to change it, so write `&mut` in front of {name}"),
        };
        let mut all = Vec::new();
        choices(value, &mut all);
        if all.iter().any(|choice| choice.span.is_hidden()) {
            return Some((why, Vec::new()));
        }
        if !mutable {
            // Nothing keeps a value that is made here, so a pointer to it only works for the time of a call.
            let is_kept = |choice: &&Expr| is_kept(choice) || matches!(wanted, Wanted::Param(_));
            return Some(match all.iter().all(is_kept) {
                true => (why, all.into_iter().flat_map(|choice| in_front(choice, sign)).collect()),
                false => {
                    let help = format!("a `{expected}` only points at a value, so keep the value in a variable first: `let value = ...`, and write `&value` here");
                    (help, Vec::new())
                }
            });
        }
        let [value] = all[..] else { return Some((why, Vec::new())) };
        let Some(place) = &actual.place else {
            let first = format!("keep the value in a variable first: `let mut value = ...`, and write `{sign}value` here");
            return Some((format!("a `{expected}` points at a value to change it, so {first}"), Vec::new()));
        };
        if place.root.is_some_and(|id| self.is_only_read_here(id)) {
            return Some((why, Vec::new()));
        }
        if place.mutable {
            return Some((why, in_front(value, sign)));
        }
        Some(self.with_let_mut(why, place, in_front(value, sign)))
    }

    /// Adds the `mut` that is missing where the variable is made.
    fn with_let_mut(&self, why: String, place: &PlaceInfo, mut change: Edits) -> (String, Edits) {
        let Some(var) = place.root.map(|id| &self.vars[id]) else { return (why, Vec::new()) };
        let name = &var.name;
        if place.through_ref || matches!(var.ty, Type::Ref { .. }) {
            return (format!("{why}. But `{name}` is a `{}`, so nothing behind it can be changed", var.ty), Vec::new());
        }
        if !self.first_values.contains_key(&var.decl_span) {
            return (format!("{why}. For that, `{name}` has to be in a variable that can change: `let mut {name} = {name}`"), Vec::new());
        }
        change.insert(0, (at(var.decl_span.start), "mut ".to_string()));
        (format!("{why}, and make `{name}` with `let mut`"), change)
    }

    /// A `&` where a `&mut` is needed.
    fn needs_mut(&self, expected: &Type, value: &Expr, wanted: Wanted) -> Option<(String, Edits)> {
        if let Some(inner) = value.behind_ref() {
            let name = name_of(inner);
            let why = match wanted {
                Wanted::Param(_) => format!("the function changes {name}, so it needs a `&mut`"),
                _ => format!("something is changed through a `{expected}`, so it needs a `&mut`"),
            };
            let change = with_sign(value.span, inner, "&mut ");
            let id = simple_root(inner).and_then(|name| self.lookup_var(name))?;
            let root = &self.vars[id];
            let is_path = matches!(inner.kind, ExprKind::Ident(_));
            if let Wanted::Return(result) = wanted
                && !matches!(root.ty, Type::Ref { .. })
            {
                let help = format!("{name} is gone when the function ends, so give back the value itself, and not a pointer to it");
                let is_own = is_path && self.is_only_result(result);
                let of_result = vec![(result, without_pointer(expected)?)];
                let change = if is_own { [of_result, with_sign(value.span, inner, "")].concat() } else { Vec::new() };
                return Some((help, change));
            }
            if self.is_only_read_here(id) {
                return Some((why, Vec::new()));
            }
            return Some(match root.is_mut || matches!(root.ty, Type::Ref { mutable: true, .. }) {
                true => (why, change),
                false if is_path && self.first_values.contains_key(&root.decl_span) && !matches!(root.ty, Type::Ref { .. }) => {
                    let first = (at(root.decl_span.start), "mut ".to_string());
                    (format!("{why}, and `{}` has to be made with `let mut`", root.name), [vec![first], change].concat())
                }
                false => (why, Vec::new()),
            });
        }
        let ExprKind::Ident(name) = &value.kind else { return None };
        let var = &self.vars[self.lookup_var(name)?];
        let is_let = self.first_values.contains_key(&var.decl_span);
        let first = format!("`{name}` is a `{}`, so what it points at can only be read", var.ty);
        Some((if is_let { first } else { format!("{first}. To change it, take `{name}: {expected}`") }, Vec::new()))
    }

    /// Whether the type of the result at `result` can change without a mistake in another `return`.
    pub(super) fn is_only_result(&self, result: Span) -> bool {
        let mut results = 0;
        let mut look = |node: Node| {
            let is_none = |value: &Expr| matches!(value.kind, ExprKind::Literal(Literal::None));
            if let Node::Stmt(Stmt { kind: StmtKind::Return(Some(value)), .. }) = node {
                results += usize::from(!is_none(value));
            }
        };
        self.body.iter().for_each(|body| in_block(body, &mut look));
        results == 1 && result != Span::default() && !self.in_closure()
    }

    /// `return users[0]` in a function that gives back a `&User`.
    fn returned(
        &self,
        expected: &Type,
        inner: &Type,
        actual: &ExprInfo,
        value: &Expr,
        (sign, result): (&str, Span),
    ) -> (String, Edits) {
        let root = actual.place.as_ref().and_then(|place| Some((place, &self.vars[place.root?])));
        let is_of_caller = root.is_some_and(|(place, var)| {
            place.through_ref && matches!(var.ty, Type::Ref { .. }) && !self.first_values.contains_key(&var.decl_span)
        });
        if is_of_caller {
            let can_do = sign == "&" || actual.place.as_ref().is_some_and(|place| place.mutable);
            let written = if sign == "&" { "a `&`" } else { "`&mut`" };
            let why = format!("a `{expected}` only points at a value, so write {written} in front of {}", name_of(value));
            return (why, if can_do { in_front(value, sign) } else { Vec::new() });
        }
        let is_own = self.is_only_result(result);
        let help = format!("{} is gone when the function ends, so give back the value itself, and not a pointer to it", name_of(value));
        let mut change: Edits = without_pointer(expected).map(|ty| (result, ty)).into_iter().collect();
        // What is in a list or behind a pointer can't move out of it.
        let can_move = |place: &PlaceInfo| {
            place.kind == PlaceKind::DirectVar || (place.kind == PlaceKind::ThroughField && place.closer.is_none())
        };
        if !self.registry.is_auto_copy(inner) && !actual.place.as_ref().is_none_or(can_move) {
            if !self.registry.can_explicit_copy(inner) {
                return (help, Vec::new());
            }
            change.extend(copied(value));
        }
        (help, if is_own && actual.ty == *inner { change } else { Vec::new() })
    }
}

/// True for a variable or a part of one, which is still there after this statement.
fn is_kept(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Ident(_) | ExprKind::Unary { op: UnaryOp::Deref, .. } => true,
        ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => is_kept(object),
        _ => false,
    }
}

/// `users` in `users[0].name`.
fn simple_root(value: &Expr) -> Option<&str> {
    match &value.kind {
        ExprKind::Ident(name) => Some(name),
        ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => simple_root(object),
        _ => None,
    }
}
