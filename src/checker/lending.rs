//! The errors for a value where a pointer to it is needed, such as `greet(ada)` for `greet(&ada)`.

use super::numbers::number_behind;
use super::wording::Wanted;
use super::stmts::is_assignable;
use super::written::{Edits, at, copied, in_front, is_place, name_of, with_sign};
use super::*;
use crate::ast::{Node, in_block};

/// Where a variable gets its value from, if that is a part of something else.
pub(super) struct TakenFrom<'a> {
    pub(super) value: &'a Expr,
    /// Everything that can use the variable.
    pub(super) body: &'a Block,
    pub(super) origin: Origin<'a>,
}

pub(super) enum Origin<'a> {
    /// The first name of two, as in `for i, x in xs`.
    Loop(Option<&'a Ident>),
    IfLet,
    When,
}

/// The type behind the pointer that is needed, and whether something can be changed through it.
pub(super) fn pointed_at(expected: &Type) -> Option<(bool, &Type)> {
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
                Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => of_block(block),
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
        if let Wanted::Else(end) = wanted
            && !mutable
            && self.registry.is_auto_copy(inner)
        {
            let help = format!("before the `else` is a `{expected}`, which only points at the value, so add `.copy()` to get the `{inner}` itself");
            return Some((help, vec![(at(end), ".copy()".to_string())]));
        }
        if let ExprKind::Unary { op: UnaryOp::Deref, expr: pointer } = &value.kind
            && (!mutable || actual.place.as_ref().is_some_and(|place| place.mutable))
        {
            let help = "the `*` reads the value, and a pointer to it is needed here, so leave out the `*`";
            return Some((help.to_string(), with_sign(value.span, pointer, "")));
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
        Some(self.with_let_mut(why, place, value, in_front(value, sign)))
    }

    /// Whether `r = value` was meant as `*r = value`: `r` is a `&mut User`, and the value is a `User`.
    pub(super) fn is_meant_behind(&self, target: &Type, given: &Type, value: &Expr) -> bool {
        let Type::Ref { mutable: true, inner } = target else { return false };
        let is_literal = match &value.kind {
            ExprKind::Literal(Literal::Int { .. }) => inner.is_int(),
            ExprKind::Literal(Literal::Float { .. }) => matches!(**inner, Type::Float(_)),
            _ => false,
        };
        let is_text = **inner == Type::Str && *given == Type::StrView;
        let is_read = matches!(given, Type::Ref { mutable: false, inner: read } if read == inner);
        !given.is_error() && (is_literal || is_text || is_read || is_assignable(self.registry, inner, given))
    }

    /// Shows the assignment of `value` to `target` with a `*` in front, and with a copy if the value is needed again.
    pub(super) fn with_star(&self, found: Diagnostic, target: &Expr, ty: &Type, given: &Type, value: &Expr) -> Diagnostic {
        let copy = (", and give it a copy", copied(value));
        let is_there = matches!(ty, Type::Ref { inner, .. } if matches!(**inner, Type::Ref { .. }) && **inner == *given);
        let (and, more) = match given {
            // With `q: &mut &int`, the `&b` in `q = &b` is what is needed.
            _ if is_there => ("", Vec::new()),
            // `*n = other` reads the number.
            _ if number_behind(given).is_some() => ("", Vec::new()),
            Type::Ref { mutable: false, .. } if self.registry.is_auto_copy(given.behind_pointers()) => (" of both", in_front(value, "*")),
            Type::Ref { mutable: false, .. } => copy,
            Type::StrView if gives_only_quoted(value) => ("", Vec::new()),
            Type::StrView => copy,
            _ if is_place(value) && !self.registry.is_auto_copy(given) && !self.is_last_use(value) => copy,
            _ => ("", Vec::new()),
        };
        let own = given.behind_pointers();
        let is_gone = and.contains("copy") && !self.registry.can_explicit_copy(own);
        let and = if is_gone { format!(". A `{own}` can't be copied, so it has to be given away there") } else { and.to_string() };
        let help = format!("to change what {} points at, write a `*` in front{and}", name_of(target));
        let is_shown = self.env.is_empty() && !target.span.is_hidden() && !is_gone;
        let change = if is_shown { [in_front(target, "*"), more].concat() } else { Vec::new() };
        Diagnostic { help: Some(help), change, ..found }
    }

    /// The error for `r = value` that was meant as `*r = value`.
    pub(super) fn changes_behind(&self, target: &Expr, ty: &Type, given: &Type, value: &Expr) -> Diagnostic {
        let found = Diagnostic::error(format!("type mismatch: expected `{ty}`, found `{given}`"), value.span).with_code("type-mismatch");
        match self.points_elsewhere(target, ty, given, value) {
            Some(help) => found.with_help(help),
            None => self.with_star(found, target, ty, given, value),
        }
    }

    /// What `p = &b` can mean if `p` is a `&mut`: that `p` has to point at `b`, or that a copy of `b` has to go where it points.
    fn points_elsewhere(&self, target: &Expr, ty: &Type, given: &Type, value: &Expr) -> Option<String> {
        // With `q: &mut &int`, the `&b` in `q = &b` is what is needed.
        if matches!(ty, Type::Ref { inner, .. } if **inner == *given) {
            return None;
        }
        let mut all = Vec::new();
        choices(value, &mut all);
        let places: Vec<&Expr> = all.into_iter().filter_map(Expr::behind_ref).collect();
        // Nothing can be changed through a pointer to a part of a list, and nobody keeps a new value.
        if places.is_empty() || places.iter().any(|place| place.is_part() || !is_place(place)) {
            return None;
        }
        let name = target.text_before_dot()?;
        let var = match &target.kind {
            ExprKind::Ident(name) => self.lookup_var(name).map(|id| &self.vars[id]).filter(|var| !var.is_mut),
            _ => None,
        };
        let first = match var {
            Some(var) if self.first_values.contains_key(&var.decl_span) => format!(", and make `{name}` with `let mut`"),
            Some(_) => format!(", and `let mut {name} = {name}` before it"),
            None => String::new(),
        };
        let own = given.behind_pointers();
        let place = places[0].text_before_dot().filter(|_| places.len() == 1);
        let (at, new) = match &place {
            Some(place) => (format!("`{place}`, write `&mut {place}`"), place.clone()),
            None => ("one of these, write `&mut` for each `&`".to_string(), "...".to_string()),
        };
        let change = match self.registry.is_auto_copy(own) {
            true => format!("write `*{name} = {new}`"),
            false if !self.registry.can_explicit_copy(own) => format!("write a `*` in front of `{name}`, and give a value away there"),
            false if place.is_none() => format!("write `*{name} = {new}`, with a copy"),
            false => format!("write `*{name} = {new}.copy()`"),
        };
        Some(format!("to let `{name}` point at {at}{first}. To change what `{name}` points at, {change}"))
    }

    /// What `a = b` can mean if both are a `&mut`, and what `r = 5` needs if `r` is a `&mut int?`.
    pub(super) fn two_pointers(&self, target: &Expr, ty: &Type, given: &Type, value: &Expr) -> Option<String> {
        let ExprKind::Ident(name) = &target.kind else { return None };
        let own = format!("To let `{name}` point at something else, write `let mut {name} = {name}` first");
        match ty {
            Type::Ref { mutable: true, inner } if ty == given => {
                let there = value.text_before_dot()?;
                let there = if self.registry.is_auto_copy(inner) { format!("*{there}") } else { format!("(*{there}).copy()") };
                Some(format!("to change what `{name}` points at, write `*{name} = {there}`. {own}"))
            }
            Type::Optional(pointer) => {
                let Type::Ref { mutable: true, inner } = &**pointer else { return None };
                let whole = Type::Optional(inner.clone());
                let is_none = matches!(value.kind, ExprKind::Literal(Literal::None));
                if !is_none && !self.is_meant_behind(pointer, given, value) {
                    return None;
                }
                let better = Type::make_ref(true, whole.clone());
                let first = format!("a `{ty}` is a pointer that can be `none`. If the `{whole}` behind a pointer has to change, use the type `{better}`");
                let new = if is_none { "none".to_string() } else { value.text_before_dot().unwrap_or("...".to_string()) };
                Some(format!("{first}, and write `*{name} = {new}`{}", if is_none { format!(". {own}") } else { String::new() }))
            }
            _ => None,
        }
    }

    /// The error for `m[key] = value` with a value where `m` has pointers. The key can be a new one.
    pub(super) fn points_or_changes(&self, target: &Expr, ty: &Type, given: &Type, value: &Expr) -> Diagnostic {
        let (place, new) = (name_of(target), value.text_before_dot().filter(|_| is_place(value)));
        let new = new.map_or("let it point at a variable with `&mut`".to_string(), |text| format!("write `&mut {text}` to let it point at `{text}`"));
        let old = target.text_before_dot().map_or("a `*` in front".to_string(), |text| format!("`*{text} = ...`"));
        Diagnostic::error(format!("type mismatch: expected `{ty}`, found `{given}`"), value.span)
            .with_code("type-mismatch")
            .with_help(format!("{place} is a pointer. To change what it points at, write {old}, or {new}"))
    }

    /// Whether a `&mut` in front of `value` can mean that somebody wants to change `value` itself there.
    pub(super) fn can_be_meant(&self, value: &Expr, wanted: Wanted) -> bool {
        let root = simple_root(value).and_then(|name| self.lookup_var(name));
        match wanted {
            // The function has no pointer to it, so it can't change it.
            Wanted::Param(_) => false,
            Wanted::Here | Wanted::Else(_) => true,
            // What belongs to the function is gone after it.
            Wanted::Return(_) => root.is_some_and(|id| matches!(self.vars[id].ty, Type::Ref { .. })),
        }
    }

    /// The two things that `let u: User = &mut team.lead` can mean.
    pub(super) fn copy_or_original(&self, expected: &Type, value: &Expr, wanted: Wanted) -> String {
        let (name, ty) = (name_of(value), Type::make_ref(true, expected.clone()));
        let copy = match value.text_before_dot() {
            Some(text) if self.registry.is_auto_copy(expected) => Some(format!("`{text}`")),
            Some(text) if self.registry.can_explicit_copy(expected) => Some(format!("`{text}.copy()`")),
            _ => None,
        };
        let (gives, original) = match wanted {
            Wanted::Return(_) => ("give back", format!("make the result a `{ty}` if whoever calls has to change {name} itself")),
            _ => ("write", format!("use the type `{ty}` here to change {name} itself")),
        };
        let start = format!("`{expected}` is a value of its own, and `&mut` points at {name} itself");
        match copy {
            Some(copy) => format!("{start}. For a copy, {gives} {copy}, or {original}"),
            None => format!("{start}. So {original}"),
        }
    }

    /// The type of a variable, a field or an item, without checking it again.
    fn type_of_place(&self, value: &Expr) -> Option<Type> {
        match &value.kind {
            ExprKind::Ident(name) => Some(self.vars[self.lookup_var(name)?].ty.clone()),
            ExprKind::Field { object, field } => match self.type_of_place(object)?.behind_pointers() {
                Type::Struct(name) => {
                    let fields = &self.registry.structs.get(name)?.fields;
                    fields.iter().find(|(name, ..)| *name == field.name).map(|(_, ty, _)| ty.clone())
                }
                _ => None,
            },
            ExprKind::Index { object, .. } => match self.type_of_place(object)?.behind_pointers() {
                Type::List(item) | Type::Array(item, _) | Type::Map(_, item) => Some((**item).clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether there is a `&` after the variable at the front of `value`, as in `held.users` with `users: &[User]`.
    fn has_read_inside(&self, value: &Expr) -> bool {
        match &value.kind {
            ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => {
                matches!(self.type_of_place(value), Some(Type::Ref { mutable: false, .. })) || self.has_read_inside(object)
            }
            _ => false,
        }
    }

    /// Whether the variable `id` is a `&` that no `&mut` in a loop, an `if let` or a `when` can replace.
    fn is_from_read(&self, id: VarId) -> bool {
        if !matches!(self.vars[id].ty, Type::Ref { mutable: false, .. }) {
            return false;
        }
        let Some(TakenFrom { value, .. }) = self.taken_from.get(&self.vars[id].decl_span) else { return true };
        let value = value.behind_ref().unwrap_or(value);
        let root = simple_root(value).and_then(|name| self.lookup_var(name));
        self.has_read_inside(value) || root.is_none_or(|root| root == id || self.is_from_read(root))
    }

    /// How to change what a loop, an `if let` or a `when` takes the variable `id` from. `value` is a pointer into it, or the
    /// target of an assignment. Without a `value`, only a part of the variable changes. A copy is only meant if something
    /// reads it afterwards, and then the help says both.
    pub(super) fn needs_source(&self, id: VarId, value: Option<&Expr>, is_target: bool) -> Option<(String, Edits)> {
        let var = &self.vars[id];
        let name = &var.name;
        let TakenFrom { value: whole, body, origin } = self.taken_from.get(&var.decl_span)?;
        let from = whole.behind_ref().unwrap_or(whole);
        let text = from.text_before_dot()?;
        let root = self.lookup_var(simple_root(from)?).filter(|root| *root != id)?;
        let source = &self.vars[root];
        let is_all = matches!(from.kind, ExprKind::Ident(_));
        let is_own = !matches!(var.ty, Type::Ref { .. });
        let own = match origin {
            _ if !is_own => String::new(),
            Origin::IfLet => format!(". To change only `{name}`, write `if let mut {name} = {text}`"),
            _ => format!(". To change only a copy, write `let mut {name} = {name}` first"),
        };
        if from.is_part() {
            let help = format!("`{name}` comes from `{text}`, and a part of a list can only be read. To change the items, go over their numbers, and change them through the list itself{own}");
            return Some((help, Vec::new()));
        }
        // The items can be pointers themselves, as in `[&ada, &ben]`.
        let holds_reads = match self.type_of_place(from).as_ref().map(Type::behind_pointers) {
            Some(Type::List(item) | Type::Array(item, _) | Type::Map(_, item) | Type::Optional(item)) => {
                matches!(**item, Type::Ref { mutable: false, .. } | Type::StrView)
            }
            _ => false,
        };
        if holds_reads && !is_target {
            let help = format!("`{name}` comes from `{text}`, and there is a `&` in it, which can only be read{own}");
            return Some((help, Vec::new()));
        }
        if self.has_read_inside(from) || self.is_from_read(root) {
            let help = format!("`{name}` comes from `{text}`, and a `&` can only be read, so nothing in it can be changed{own}");
            return Some((help, Vec::new()));
        }
        // In a loop in a loop, the outer one has to change too.
        let outer = match source.ty {
            Type::Ref { mutable: false, .. } => Some(self.needs_source(root, Some(whole), false)?),
            _ => None,
        };
        // A loop or a `when` over a `&mut` needs no other sign.
        let sign = match is_all && matches!(source.ty, Type::Ref { .. }) {
            true if matches!(origin, Origin::IfLet) => "&mut *",
            true => "",
            false => "&mut ",
        };
        let (what, how) = match origin {
            Origin::Loop(first) => {
                let first = first.map_or(String::new(), |first| format!("{}, ", first.name));
                ("the values in", format!("loop with `for {first}{name} in {sign}{text}`"))
            }
            Origin::IfLet => ("what is in", format!("write `if let {name} = {sign}{text}`")),
            Origin::When => ("what is in", format!("write `when {sign}{text}`")),
        };
        if self.is_param(root) && !matches!(source.ty, Type::Ref { .. }) {
            let ty = Type::make_ref(true, source.ty.clone());
            let how = match origin {
                Origin::IfLet if is_all => format!(", and write `if let {name} = &mut *{text}`"),
                _ if is_all => String::new(),
                _ => format!(", and {how}"),
            };
            return Some((format!("to change {what} `{text}`, take `{}: {ty}`{how}{own}", source.name), Vec::new()));
        }
        let (mut help, mut change) = match &outer {
            Some((help, change)) if sign.is_empty() => (help.clone(), change.clone()),
            Some((help, change)) => (format!("{help}, and {how}"), change.clone()),
            None => (format!("to change {what} `{text}`, {how}"), Vec::new()),
        };
        let is_outer_sure = outer.is_none() || !change.is_empty();
        if !source.is_mut && !matches!(source.ty, Type::Ref { .. }) {
            if !self.first_values.contains_key(&source.decl_span) {
                return None;
            }
            change.push((at(source.decl_span.start), "mut ".to_string()));
            help = format!("{help}, and make `{}` with `let mut`", source.name);
        }
        let (mut uses, mut parts, mut others) = (0, 0, 0);
        let is_name = |value: &Expr| matches!(&value.kind, ExprKind::Ident(used) if used == name);
        in_block(body, &mut |node| match node {
            Node::Expr(value @ Expr { kind: ExprKind::Ident(used), .. }) => {
                uses += usize::from(is_name(value));
                others += usize::from(*used == source.name);
            }
            Node::Expr(Expr { kind: ExprKind::Field { object, .. } | ExprKind::Index { object, .. }, .. }) => parts += usize::from(is_name(object)),
            _ => {}
        });
        // A pointer isn't a copy, and `user.name` reads the same through a `&mut`.
        let is_itself = value.is_some_and(|value| is_name(value.behind_ref().unwrap_or(value)));
        let is_clear = if is_own { uses == 1 } else { uses - parts == usize::from(is_itself) };
        let is_sure = is_outer_sure && is_clear && others == 0 && !matches!(origin, Origin::When) && self.env.is_empty();
        if !is_sure || self.is_only_read_here(root) || whole.span.is_hidden() || value.is_some_and(|value| value.span.is_hidden()) {
            let ty = Type::make_ref(true, var.ty.behind_pointers().clone());
            let is_plain = self.registry.is_auto_copy(var.ty.behind_pointers());
            let read = if is_plain { format!(", and `*{name}` is its value") } else { String::new() };
            return Some((format!("{help}. Then `{name}` is a `{ty}`{read}{own}"), Vec::new()));
        }
        // The outer one has already made a `&mut` of everything but an `if let row`.
        if outer.is_none() || sign == "&mut *" {
            change.extend(match whole.behind_ref() {
                Some(from) => with_sign(whole.span, from, sign),
                None => in_front(whole, sign),
            });
        }
        let Some(value) = value else { return Some((help, change)) };
        match (value.behind_ref(), &value.behind_ref().unwrap_or(value).kind) {
            _ if is_target => change.extend(in_front(value, "*")),
            (None, ExprKind::Ident(_)) => {}
            (Some(inner), ExprKind::Ident(_)) => change.extend(with_sign(value.span, inner, "")),
            (Some(inner), _) => change.extend(with_sign(value.span, inner, "&mut ")),
            (None, _) => change.extend(in_front(value, "&mut ")),
        }
        Some((help, change))
    }

    /// Whether this is a parameter of the function, and not one of a closure in it.
    pub(super) fn is_param(&self, id: VarId) -> bool {
        self.vars[id].declared_depth <= 1 && !self.first_values.contains_key(&self.vars[id].decl_span)
    }

    /// Adds the `mut` that is missing where the variable is made.
    fn with_let_mut(&self, why: String, place: &PlaceInfo, value: &Expr, mut change: Edits) -> (String, Edits) {
        let Some((id, var)) = place.root.map(|id| (id, &self.vars[id])) else { return (why, Vec::new()) };
        if let Some(help) = self.needs_source(id, Some(value), false) {
            return help;
        }
        let name = &var.name;
        if place.through_ref || matches!(var.ty, Type::Ref { .. }) {
            return (format!("{why}. But `{name}` is a `{}`, so nothing behind it can be changed", var.ty), Vec::new());
        }
        if self.is_param(id) {
            let ty = Type::make_ref(true, var.ty.clone());
            let help = match name.as_str() {
                "self" => "`self` can't change here. Take `&mut self` for that".to_string(),
                _ => format!("`{name}` is a parameter, so it can't change. Take `{name}: {ty}` to change the value of whoever calls, or write `let mut {name} = {name}` first to change only this one"),
            };
            return (help, Vec::new());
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
            if !matches!(wanted, Wanted::Return(_))
                && let Some(help) = self.needs_source(id, Some(value), false)
            {
                return Some(help);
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
        let id = self.lookup_var(name)?;
        if let Some(help) = self.needs_source(id, Some(value), false) {
            return Some(help);
        }
        let var = &self.vars[id];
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
