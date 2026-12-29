//! What the error says when a variable gets a pointer to a new value that no variable keeps, as in
//! `let args = os.args().get(1) else { .. }`.

use super::*;
use crate::names::module_of;

/// The code of the errors for a change of a new value that nothing keeps.
pub(super) const CHANGED_TEMPORARY: &str = "changed-temporary";

impl<'a> FnChecker<'a> {
    /// The error for `let name = value`, where `value` points at something that is gone after the statement.
    pub(super) fn borrowed_temporary(&mut self, name: &Ident, mutable: bool, value: &'a Expr) -> Diagnostic {
        let code = "borrowed-temporary";
        let Some(new) = self.temporary_in(value) else {
            return Diagnostic::error("cannot borrow a temporary value", value.span)
                .with_code(code)
                .with_help("bind the value to a variable with `let` first");
        };
        if [generics::ITERATOR, generics::RECEIVER_HELD].contains(&name.name.as_str()) {
            return self.temporary_of_loop(name.span, value, new).with_code(code);
        }
        let word = if mutable { "let mut" } else { "let" };
        let keeper = self.name_for(new, false, &name.name);
        // Formatted text gives a `&str` by itself where one is wanted. A variable needs the `&`.
        let and = if matches!(new.kind, ExprKind::Format(_)) { "&" } else { "" };
        let lines = new.text_with(None).zip(value.text_with(Some((new.span, &format!("{and}{keeper}")))));
        let own = if self.is_changed(value, new) { "let mut" } else { "let" };
        let is_if = self.remaining_scopes.last().is_some_and(|scope| if_let(scope.remaining).is_some());
        let (start, end) = if is_if { ("if ", "; ..") } else { ("", "") };
        let last = |rest| format!("{start}{word} {} = {rest}{end}", name.name);
        let lines = lines.map(|(new, rest)| format!(":\n{own} {keeper} = {new}\n{}", last(rest)));
        let help = format!("keep the value in a variable first{}", lines.unwrap_or_default());
        Diagnostic::error(format!("this value is gone after this statement, but `{}` still needs it", name.name), new.span)
            .with_code(code)
            .with_primary_label("no variable keeps it")
            .with_label(name.span, "points into it")
            .with_help(help)
    }

    /// The same for a loop over what is at `over`. Nobody wrote the variable that has `held` then. The new value in it
    /// is `new`.
    fn temporary_of_loop(&mut self, over: Span, held: &'a Expr, new: &'a Expr) -> Diagnostic {
        let held = generics::as_written(held);
        let keeper = self.name_for(new, false, "");
        let own = if self.is_changed(held, new) { "let mut" } else { "let" };
        let rest = self.remaining_scopes.last().map(|scope| scope.remaining).unwrap_or_default();
        let names = rest.iter().find_map(|stmt| generics::names_of_loop(stmt, over));
        let names = names.unwrap_or_else(|| "x".to_string());
        let and = if matches!(new.kind, ExprKind::Format(_)) { "&" } else { "" };
        let lines = new.text_with(None).zip(held.text_with(Some((new.span, &format!("{and}{keeper}")))));
        let lines = lines.map(|(new, rest)| format!(":\n{own} {keeper} = {new}\nfor {names} in {rest} {{ .. }}"));
        Diagnostic::error("this value is gone before the loop starts", new.span)
            .with_primary_label("no variable keeps it")
            .with_help(format!("keep the value in a variable first{}", lines.unwrap_or_default()))
    }

    /// What to do instead of changing `expr`, which is a new value or a part of one. `then` says how it goes on once the
    /// value has a name. `None` if it has one: a part of a list, like `xs[1..]`, can't change either. With `as_str`, a
    /// `&str` has to become a `str` too.
    pub(super) fn name_it_first(
        &mut self,
        expr: &'a Expr,
        as_str: bool,
        then: impl Fn(&str) -> String,
    ) -> Option<String> {
        let mut new = expr;
        while let ExprKind::Field { object, .. } | ExprKind::Index { object, .. } = &new.kind {
            if new.is_part() {
                return None;
            }
            // `Step.Done` is a value, but `Step` is only its type.
            if self.named_type(object).is_some() {
                break;
            }
            new = object;
        }
        let name = self.name_for(new, as_str, "");
        Some(match new.text_with(None).zip(expr.text_with(Some((new.span, &name)))) {
            Some((value, rest)) => {
                let value = if as_str { format!("str({value})") } else { value };
                format!("write `let mut {name} = {value}` first, and then {}", then(&rest))
            }
            None => "store it in a `let mut` variable first".to_string(),
        })
    }

    /// Adds to the last error that the function can take the value itself, if it is about the argument `arg` for `&mut T`.
    pub(super) fn or_take_the_value(&mut self, sig: &FnSig, param: usize, arg: &Expr) {
        let (name, ty, _) = &sig.params[param];
        let (Type::Ref { mutable: true, inner }, ExprKind::Unary { op: UnaryOp::RefMut, expr: new }) = (ty, &arg.kind) else {
            return;
        };
        // A pointer into the value can't go back to the caller if the function has the value.
        let gives = [Some(&sig.return_type), sig.error_type.as_ref()].into_iter().flatten();
        if gives.into_iter().any(|ty| self.contains_borrow(ty)) || new.is_part() {
            return;
        }
        if let Some(found) = self.diagnostics.last_mut()
            && found.code == Some(CHANGED_TEMPORARY)
            && found.span == arg.span
            && let Some(help) = &mut found.help
            && !help.contains(", or let ")
        {
            let function = short(&sig.name);
            *help = format!("{help}, or let `{function}` take the value itself: `{name}: {inner}`");
        }
    }

    /// The part of `expr` that makes the new value which the result of `expr` points at.
    fn temporary_in(&mut self, expr: &'a Expr) -> Option<&'a Expr> {
        match &expr.kind {
            ExprKind::Format(_) => Some(expr),
            ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr: inside }
            | ExprKind::Field { object: inside, .. }
            | ExprKind::Index { object: inside, .. } => self.temporary_behind(inside),
            ExprKind::Try(inside) | ExprKind::ElseBlock { expr: inside, .. } => self.temporary_in(inside),
            ExprKind::ElseValue { expr: first, fallback: second }
            | ExprKind::Ternary { then_expr: first, else_expr: second, .. } => {
                self.temporary_in(first).or_else(|| self.temporary_in(second))
            }
            ExprKind::List(items) => items.iter().find_map(|item| self.temporary_in(item)),
            ExprKind::Call { callee, args } => {
                let sig = match &callee.kind {
                    ExprKind::Ident(name) => self.registry.functions.get(name),
                    _ => None,
                };
                let lent = sig.map(|sig| sig.sources_of(Gives::Result).iter().map(|s| s.param).collect::<Vec<_>>());
                let object = match &callee.kind {
                    ExprKind::Field { object, .. } => self.temporary_behind(object),
                    _ => None,
                };
                if object.is_some() {
                    return object;
                }
                let is_lent = |i: usize| lent.as_ref().is_none_or(|lent| lent.contains(&i));
                let args = args.iter().enumerate().filter(|(i, _)| is_lent(*i)).map(|(_, arg)| &arg.value);
                // A value without a pointer leads nowhere, such as the first one in `Pair(a: made().name.copy(), b: &made())`.
                // Formatted text only becomes a pointer where one is wanted, so the others come last and not never.
                let (pointers, others): (Vec<_>, Vec<_>) = args.partition(|value| {
                    let ty = self.type_of(value).0;
                    self.contains_borrow(&ty)
                });
                pointers.into_iter().chain(others).find_map(|value| self.temporary_in(value))
            }
            _ => None,
        }
    }

    /// The same for `expr.name`, `expr[i]` or `&expr`, which can also point into the value of `expr` itself.
    fn temporary_behind(&mut self, expr: &'a Expr) -> Option<&'a Expr> {
        match &expr.kind {
            ExprKind::Ident(_) | ExprKind::Literal(_) => return None,
            // What a pointer leads to isn't new either: `*v.name` stays as long as `v` does.
            ExprKind::Field { object, .. }
            | ExprKind::Index { object, .. }
            | ExprKind::Unary { op: UnaryOp::Deref, expr: object } => return self.temporary_behind(object),
            _ => {}
        }
        let (ty, _) = self.type_of(expr);
        let ty = if let Type::Optional(inner) = &ty { inner } else { &ty };
        let is_new = !matches!(ty, Type::Ref { .. } | Type::StrView | Type::Error);
        if is_new && !self.contains_borrow(ty) {
            return Some(expr);
        }
        self.temporary_in(expr).or(is_new.then_some(expr))
    }

    /// True if a method in `expr` changes the value of `new`, so that its variable has to be `mut`.
    fn is_changed(&mut self, expr: &'a Expr, new: &'a Expr) -> bool {
        let is_new = |mut expr: &Expr| {
            while let ExprKind::Field { object, .. } | ExprKind::Index { object, .. } = &expr.kind {
                expr = object;
            }
            expr.span == new.span
        };
        match &expr.kind {
            _ if expr.span == new.span => false,
            ExprKind::Call { callee, args } => {
                if let ExprKind::Field { object, field } = &callee.kind {
                    if !is_new(object) {
                        return self.is_changed(object, new) || args.iter().any(|arg| self.is_changed(&arg.value, new));
                    }
                    let (ty, _) = self.type_of(object);
                    let by_trait = self.method_by_trait(&ty, field).ok().flatten();
                    let name = by_trait.as_ref().map_or(&field.name, |found| &found.name.name);
                    return match self.registry.method(&ty, name) {
                        Some(sig) => matches!(sig.params.first(), Some((_, Type::Ref { mutable: true, .. }, ..))),
                        None => matches!(&field.name[..], "pop" | "remove" | "take"),
                    };
                }
                args.iter().any(|arg| self.is_changed(&arg.value, new))
            }
            ExprKind::Field { object: inside, .. }
            | ExprKind::Index { object: inside, .. }
            | ExprKind::Unary { expr: inside, .. }
            | ExprKind::Try(inside)
            | ExprKind::ElseBlock { expr: inside, .. } => self.is_changed(inside, new),
            ExprKind::ElseValue { expr: first, fallback: second } => {
                self.is_changed(first, new) || self.is_changed(second, new)
            }
            ExprKind::List(items) => items.iter().any(|item| self.is_changed(item, new)),
            _ => false,
        }
    }

    /// A free name for a variable that keeps the value of `new`.
    fn name_for(&mut self, new: &'a Expr, as_str: bool, taken: &str) -> String {
        let by_type = match self.type_of(new).0 {
            _ if as_str => "text",
            Type::List(_) | Type::Array(..) => "list",
            Type::Map(..) => "map",
            Type::Str => "text",
            _ => "value",
        };
        let is_function = |name: &str| self.registry.functions.keys().any(|function| short(function) == name);
        let is_free = |name: &&str| *name != taken && self.lookup_var(name).is_none() && !is_function(name);
        [by_type, "value", "owner", "kept"].into_iter().find(is_free).unwrap_or("first").to_string()
    }
}

impl Expr {
    /// `text`, which is this expression, with brackets if they are needed in front of a `.`.
    fn in_brackets(&self, text: String) -> String {
        let is_simple = matches!(
            self.kind,
            ExprKind::Ident(_) | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Call { .. }
                | ExprKind::Literal(_) | ExprKind::List(_) | ExprKind::Format(_)
        );
        if is_simple { text } else { format!("({text})") }
    }

    /// How a short expression is written in front of a `.`.
    pub(super) fn text_before_dot(&self) -> Option<String> {
        self.text_with(None).map(|text| self.in_brackets(text))
    }

    /// How a short expression is written, with the `(place, name)` replaced by that name, and with `..` for what is
    /// in a block or in long formatted text. `None` for one that is too long to repeat it.
    pub(super) fn text_with(&self, new: Option<(Span, &str)>) -> Option<String> {
        if let Some((_, name)) = new.filter(|(span, _)| *span == self.span) {
            return Some(name.to_string());
        }
        let object = |expr: &Expr| expr.text_with(new).map(|text| expr.in_brackets(text));
        // After a `&`, and in front of a `.` or `[`, the new name needs no `&` of its own.
        let place = |expr: &Expr| match new.filter(|(span, _)| *span == expr.span) {
            Some((_, name)) => Some(name.trim_start_matches('&').to_string()),
            None => object(expr),
        };
        let all = |exprs: &[Expr]| exprs.iter().map(|e| e.text_with(new)).collect::<Option<Vec<_>>>();
        let end = |end: &Option<Box<Expr>>| end.as_ref().map_or(Some(String::new()), |end| end.text_with(new));
        let text = match &self.kind {
            ExprKind::Ident(name) => self.written_name(name)?,
            ExprKind::Field { object: of, field } => format!("{}.{}", place(of)?, field.name),
            ExprKind::Index { object: of, index } => format!("{}[{}]", place(of)?, index.text_with(new)?),
            ExprKind::Range { start, end: to, with_last } => {
                format!("{}{}{}", end(start)?, if *with_last { "..=" } else { ".." }, end(to)?)
            },
            ExprKind::Call { callee, args } => {
                let args = args.iter().map(|arg| {
                    let name = arg.name.as_ref().map(|name| format!("{}: ", name.name));
                    Some(format!("{}{}", name.unwrap_or_default(), arg.value.text_with(new)?))
                });
                format!("{}({})", object(callee)?, args.collect::<Option<Vec<_>>>()?.join(", "))
            }
            ExprKind::Format(parts) => {
                let parts = parts.iter().map(|part| match part {
                    FormatPart::Text(text) => plain_text(text).map(str::to_string),
                    FormatPart::Value { expr, spec } => {
                        let spec = spec.as_ref().map(|(spec, _)| spec.to_string()).unwrap_or_default();
                        Some(format!("{{{}{spec}}}", expr.text_with(new)?))
                    }
                });
                let text = parts.collect::<Option<String>>().filter(|text| text.chars().count() <= 40);
                format!("f\"{}\"", text.as_deref().unwrap_or(".."))
            }
            ExprKind::List(items) => format!("[{}]", all(items)?.join(", ")),
            ExprKind::Unary { op: UnaryOp::Ref, expr } => format!("&{}", place(expr)?),
            ExprKind::Try(expr) => format!("try {}", object(expr)?),
            ExprKind::ElseValue { expr, fallback } => format!("{} else {}", object(expr)?, object(fallback)?),
            ExprKind::ElseBlock { expr, binding, .. } => {
                let binding = binding.as_ref().map(|name| format!("{} ", name.name));
                format!("{} else {}{{ .. }}", object(expr)?, binding.unwrap_or_default())
            }
            _ => self.short_text()?,
        };
        (text.chars().count() <= 70).then_some(text)
    }

    fn written_name(&self, full: &str) -> Option<String> {
        name_with_length(full, self.span.end - self.span.start)
    }
}

/// The name of something as it is written where it takes this many bytes: a function of `std/os` can be `args` or `os.args`.
/// `None` if it has another name there, from an `import` with `as`.
pub(super) fn name_with_length(full: &str, length: usize) -> Option<String> {
    let name = short(full);
    let module = module_of(full);
    let with_module = format!("{}.{name}", module.rsplit('/').next().unwrap_or(module));
    [name.to_string(), with_module].into_iter().find(|text| text.len() == length)
}
