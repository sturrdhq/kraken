use super::answers::{DataAt, Leaf};
use super::borrows::View;
use super::defaults::is_put_in;
use super::limits::STORE_BY_LIMIT;
use super::own_names::Used;
use super::short_json;
use super::*;
use crate::names::{module_of, name_before};
use crate::types::{GET_OR_INSERT, STRING};

/// Whether formatted text has to become a `&str` to fit the type that is expected of it.
pub(crate) fn wants_view(mut expected: Option<&Type>) -> bool {
    while let Some(Type::Optional(inner)) = expected {
        expected = Some(inner);
    }
    expected == Some(&Type::StrView)
}

/// None if formatted text can show a value of this type. Otherwise, what to do instead.
fn not_text(ty: &Type) -> Option<&'static str> {
    let is_optional = matches!(ty.behind_pointers(), Type::Optional(_));
    is_optional.then_some("it can be `none`: write `{x else ...}`, or handle the `none` first")
}

/// The name that a built-in type has in `TypeRegistry::impls`: `i64` for `int`.
pub(super) fn built_in_owner(name: &str) -> Option<&'static str> {
    let int = IntType::from_name(name).map(IntType::as_str);
    let number = int.or_else(|| FloatType::from_name(name).map(FloatType::as_str));
    number.or_else(|| ["bool", "char", "str"].into_iter().find(|known| *known == name))
}

impl FnChecker<'_> {
    /// The name in `TypeRegistry::impls` of the built-in type that this names: `i64` for `int`, or for a `T` that is
    /// an `int` here. None if no `impl` gives it any functions.
    pub(super) fn built_in_named(&self, object: &Expr) -> Option<String> {
        let ExprKind::Ident(name) = &object.kind else {
            return None;
        };
        let owner = match self.env.get(name) {
            _ if self.registry.impls.is_empty() || self.lookup_var(name).is_some() => None,
            Some(Type::Struct(_) | Type::Enum(_) | Type::Ref { .. } | Type::StrView) => None,
            Some(ty) => TypeRegistry::owner_name(ty),
            None => built_in_owner(name),
        };
        owner.filter(|owner| self.registry.impls.contains_key(*owner)).map(str::to_string)
    }
}

/// The type of the value that a function which only moves puts into its first parameter, or takes as another one.
fn moved_type(sig: &FnSig, param: usize) -> &Type {
    match &sig.params[param].1 {
        Type::Ref { inner, .. } if param == 0 => inner,
        ty => ty,
    }
}

/// How a message names a function value that is called: `f` or `route.handler`.
fn value_name(callee: &Expr) -> Option<String> {
    match &callee.kind {
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::Field { object, field } => {
            let object = value_name(object).map_or(String::new(), |name| format!("{name}."));
            Some(format!("{object}{}", field.name))
        }
        _ => None,
    }
}

impl<'a> FnChecker<'a> {
    // -------------------------------------------------------------------------
    // Calls, constructors, built-ins, and methods
    // -------------------------------------------------------------------------

    #[inline(never)]
    pub(super) fn check_call(
        &mut self,
        callee: &'a Expr,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        if let ExprKind::Closure(closure) = &callee.kind
            && span.is_hidden()
        {
            return self.check_closure_here(callee, closure, args, expected);
        }

        // The types in `first[int](xs)`, if there are any.
        let (callee, types) = self.split_callee(callee);

        // The library's `show`, `show_item` and `shown` add to the text that such a function makes.
        if let ExprKind::Ident(name) = &callee.kind
            && name.starts_with("std/traits::show")
            && !self.is_own_string()
        {
            let found = Diagnostic::error("this can only be used in the `string` of an `impl Debug`", callee.span);
            self.report(found.with_code("only-in-string"));
            self.check_args(args);
            return ExprInfo::error();
        }

        if let ExprKind::Field { object, field } = &callee.kind {
            // `Shape.area(&circle)`
            if let ExprKind::Ident(name) = &object.kind
                && self.registry.traits.contains_key(name)
                && self.lookup_var(name).is_none()
            {
                return self.check_trait_call((object, name), field, types.is_some(), args, expected, span);
            }
            // 1. A function on a type, `User.create("Ada")`, or an enum variant, `Shape.Circle(3.0)`
            if let Some(named) = self.named_type(object) {
                let name = match named {
                    Named::Type(name) => Some(name),
                    Named::Generic(name) => self.infer_type(&name, Some(field), args, expected, object.span),
                    Named::NotReady => {
                        self.check_args(args);
                        None
                    }
                };
                return match name {
                    Some(name) => self.check_type_member_call(&name, field, types, args, expected, span),
                    None => ExprInfo::error(),
                };
            }
            // `int.name()`, from an `impl` for a built-in type
            let owner = self.built_in_named(object).filter(|owner| !self.is_of_language(owner, field));
            if let Some(owner) = owner {
                match self.by_trait(&owner, field) {
                    Ok(Some(_)) => {
                        self.findings.names.insert(object.span, owner.clone());
                        return self.check_type_member_call(&owner, field, types, args, expected, span);
                    }
                    Ok(None) => {}
                    Err(problem) => {
                        problem.into_iter().for_each(|found| self.report(*found));
                        self.check_args(args);
                        return ExprInfo::error();
                    }
                }
            }
            // 2. `char.from(n)` and `str.from_utf8(bytes)`
            if let ExprKind::Ident(name) = &object.kind
                && let Some(op) = TextOp::of_type(name)
                && self.lookup_var(name).is_none()
            {
                let sig = op.sig();
                if sig.name == format!("{name}.{}", field.name) && types.is_none() {
                    // `str.from_utf8(bytes)` takes over a list of its own, and copies from a `&[u8]`.
                    if op == TextOp::FromUtf8
                        && let [CallArg { value, .. }] = args
                    {
                        let given = self.type_of(value).0;
                        self.findings.expr_types.insert(value.span, given.clone());
                        return self.check_user_fn_call(&op.for_argument(&given).sig(), None, args, span);
                    }
                    return self.check_user_fn_call(&sig, None, args, span);
                }
                let message = format!("`{name}` only has the function `{}({})`", sig.name, sig.params[0].0);
                self.mistake("argument-form", message, field.span);
                self.check_args(args);
                return ExprInfo::error();
            }
            // 3. Method call: `receiver.method(args...)`
            return self.check_method_call(callee, (object, field), types, args, expected, span);
        }

        // 4. A struct constructor: `User(name: ..., age: ...)` or `Stack[int](items: [])`
        let is_enum = |me: &Self, name: &str| {
            me.registry.enums.contains_key(name)
                || matches!(me.templates.types.get(name), Some(Item::Enum(_)))
        };
        match self.named_type(callee) {
            Some(Named::Type(name) | Named::Generic(name)) if is_enum(self, &name) => {}
            Some(Named::Type(name)) => return self.check_struct_ctor(&name, args, span),
            Some(Named::Generic(name)) => {
                return match self.infer_type(&name, None, args, expected, callee.span) {
                    Some(name) => self.check_struct_ctor(&name, args, span),
                    None => ExprInfo::error(),
                };
            }
            Some(Named::NotReady) => {
                self.check_args(args);
                return ExprInfo::error();
            }
            None => {}
        }

        // 5. A function value: `f(2)`, `handlers[i](&req)` or `pick("x")(2)`
        let fname = match &callee.kind {
            ExprKind::Ident(name) if self.lookup_var(name).is_none() => name,
            _ if self.has_types_in_brackets(callee) => {
                self.not_generic(callee);
                self.check_args(args);
                return ExprInfo::error();
            }
            _ => {
                let mut value = self.check_expr(callee, None);
                self.needs_value(&mut value, callee);
                return self.check_value_call(callee, &value, args, span);
            }
        };

        // 6. The name of a function, built-in or not

        // Built-in `print(...)` (locks earlier args' borrows across later args)
        if fname == "print" {
            let lock_start = self.held();
            for arg in args {
                if arg.name.is_some() {
                    self.mistake("argument-form", "`print` does not take named arguments", arg.span);
                }
                let mut info = self.check_expr(&arg.value, None);
                self.needs_value(&mut info, &arg.value);
                self.reject_open_none(&info.ty, arg.span, NONE_NEEDS_TYPE);
                self.show(&arg.value, &info.ty);
                self.lock_read_value(&info, true, arg.span);
            }
            self.unlock_to(lock_start);
            return ExprInfo::void();
        }

        // Built-in `str(view)` -> owned `str`
        if fname == "str" {
            if args.len() != 1 || args[0].name.is_some() {
                self.mistake("argument-form", "`str(...)` expects 1 positional `&str` argument", span);
                return ExprInfo::error();
            }
            let mut arg_info = self.check_expr(&args[0].value, Some(&Type::StrView));
            self.needs_value(&mut arg_info, &args[0].value);
            if !arg_info.ty.is_error() && arg_info.ty != Type::StrView && arg_info.ty != Type::Str {
                self.mistake(
                    "operand-type",
                    format!("`str(...)` expects `&str`, found `{}`", arg_info.ty),
                    args[0].span,
                );
            }
            return ExprInfo {
                ty: Type::Str,
                ..ExprInfo::error()
            };
        }

        // Built-in `read_file(path: &str) -> str fails &str` (static error message, `err_depth = 0`)
        if fname == "read_file" {
            if args.len() != 1 || args[0].name.is_some() {
                self.mistake("argument-form", "`read_file(...)` expects 1 positional `&str` argument", span);
                return ExprInfo::error();
            }
            let mut arg_info = self.check_expr(&args[0].value, Some(&Type::StrView));
            self.needs_value(&mut arg_info, &args[0].value);
            if !arg_info.ty.is_error() && arg_info.ty != Type::StrView {
                self.mistake(
                    "operand-type",
                    format!("`read_file` expects `&str`, found `{}`", arg_info.ty),
                    args[0].span,
                );
            }
            return ExprInfo {
                ty: Type::Fallible {
                    ok: Box::new(Type::Str),
                    err: Box::new(Type::StrView),
                },
                ..ExprInfo::error()
            };
        }

        if fname == BUILTIN_ASSERT {
            return self.check_assert_call(args, span);
        }

        if fname == REPORTED {
            self.check_args(args);
            return ExprInfo::error();
        }

        let is_declared = self.templates.functions.contains_key(fname) || self.registry.functions.contains_key(fname);
        if fname == REPLACE || fname == "replace" && !is_declared {
            return self.check_replace(args, span);
        }
        if fname == SAME_PLACE || fname == "same_place" && !is_declared {
            return self.check_same_place(args, span);
        }

        // User function call (shadows built-in `assert` if declared or imported)
        if self.templates.functions.contains_key(fname) {
            let mut fname = fname.as_str();
            if let ("std/sync::catch_panic", None, [arg, more @ ..]) = (fname, &types, args)
                && let ExprKind::Closure(closure) = &arg.value.kind
            {
                if let [value, ..] = more {
                    let found = Diagnostic::error("a closure can use this value where it is", value.span)
                        .with_code("argument-count")
                        .with_help("write only `sync.catch_panic(|| ..)`");
                    self.report(found);
                    return ExprInfo::error();
                }
                return self.check_caught_closure(closure, arg.value.span, callee.span);
            }
            if let ("std/sync::catch_panic", None, Some(function)) = (fname, &types, args.first())
                && !self.has_result(&function.value)
            {
                fname = generics::CATCH_PANIC_ONLY;
            }
            if let ("std/sync::spawn" | "std/sync::spawn_os", [arg]) = (fname, args)
                && let ExprKind::Closure(closure) = &arg.value.kind
            {
                if let Some(problem) = types.as_ref().and_then(|types| generics::wrong_count(fname, 1, types.len())) {
                    self.report(Diagnostic::error(problem, callee.span).with_code("type-argument-count"));
                    return ExprInfo::error();
                }
                let gives = match types.as_ref().and_then(|types| types.first()) {
                    Some(written) => Some(self.written_result(written, true)),
                    None => expected.and_then(|ty| self.registry.result_of_task(ty.in_sum())).cloned(),
                };
                return self.check_spawned_closure(closure, arg.value.span, gives, span, callee.span);
            }
            let name = Ident::new(fname, callee.span);
            // What stands in the brackets has to be what the function or the tasks give.
            let written = match types.as_deref() {
                Some(written) if generics::starts_task(fname) || fname == generics::WAIT_EACH => {
                    self.written_types_of(written, true)
                }
                _ => None,
            };
            let fits = |result: &Type| types.is_none() || written.as_deref() == Some(std::slice::from_ref(result));
            if let (true, [function]) = (generics::starts_task(fname), args) {
                match self.type_of(&function.value).0 {
                    Type::Fn(f) if f.params.is_empty() => {
                        if fits(&results(&f)) {
                            return self.check_spawn(&f, args, span, &name);
                        }
                    }
                    ty if ty.is_error() => {}
                    ty => {
                        self.report(cannot_start(fname, &ty, &function.value));
                        return ExprInfo::error();
                    }
                }
            }
            if let (generics::WAIT_EACH, [tasks]) = (fname, args)
                && let Type::List(task) = self.type_of(&tasks.value).0
                && let Some(gives) = self.registry.result_of_task(&task).filter(|gives| fits(gives))
            {
                let gives = (gives.results().count(), gives);
                let form = match gives {
                    (0, _) => "_only",
                    (1, Type::Fallible { .. }) => "_only_or_fail",
                    (_, Type::Fallible { .. }) => "_or_fail",
                    _ => "",
                };
                let name = Ident::new(format!("{fname}{form}"), callee.span);
                let sig = match form {
                    "_only" => Some(self.hidden_form(&name.name, name.span)),
                    _ => self.function_version(&name.name, None, None, false, args, expected, &name, span),
                };
                return match sig {
                    Some(sig) => self.check_user_fn_call(&sig, None, args, span),
                    None => ExprInfo::error(),
                };
            }
            let sig = self.function_version(fname, None, types.as_deref(), false, args, expected, &name, span);
            let Some(sig) = sig else {
                return ExprInfo::error();
            };
            return self.check_user_fn_call(&sig, None, args, span);
        }
        let registry = self.registry;
        if let Some(sig) = registry.functions.get(fname) {
            if registry.c_functions.contains(fname) {
                if self.cant_go_to_c(sig, args) {
                    return ExprInfo::error();
                }
                let given = self.c_call(sig, args);
                let before = self.diagnostics.len();
                let result = self.check_user_fn_call(&given, None, args, span);
                if self.diagnostics.len() == before {
                    self.check_given_to_c(sig, args);
                }
                return result;
            }
            return self.check_user_fn_call(sig, None, args, span);
        }

        if fname == "assert" {
            return self.check_assert_call(args, span);
        }

        let found = self.unknown_call(fname, args, callee.span, span);
        self.report(found);
        self.check_args(args);
        ExprInfo::error()
    }

    /// Checks `sync.spawn(f)` and `sync.spawn_os(f)`. Its result is a task with the result of `f`. As a statement, nobody
    /// can wait for it, so if `f` gives nothing, there is no need for a place to put a result.
    fn check_spawn(&mut self, f: &FnType, args: &'a [CallArg], span: Span, name: &Ident) -> ExprInfo {
        let result = results(f);
        let sig = if result == Type::Void && self.statement == Some(span) {
            Some(self.hidden_form(&format!("{}_only", name.name), name.span))
        } else {
            let sig = self.version_for_result(&name.name, result, name);
            if sig.is_none() {
                self.check_args(args);
            }
            sig
        };
        match sig {
            Some(sig) => self.check_user_fn_call(&sig, None, args, span),
            None => ExprInfo::error(),
        }
    }

    /// Calls the function `key` of the library instead of the one that is written at `call`.
    pub(super) fn hidden_form(&mut self, key: &str, call: Span) -> FnSig {
        self.findings.calls.insert(call, key.to_string());
        self.findings.names.insert(call, key.to_string());
        self.registry.functions[key].clone()
    }

    /// Whether a function that is given as a value has a result.
    fn has_result(&mut self, function: &'a Expr) -> bool {
        if let ExprKind::Ident(name) = &function.kind
            && self.lookup_var(name).is_none()
            && let Some(t) = self.templates.functions.get(name)
        {
            return t.decl.return_type.is_some();
        }
        match self.type_of(function).0 {
            Type::Fn(f) => f.return_type != Type::Void,
            _ => true,
        }
    }

    /// Checks built-in `assert(cond: bool)` and `assert(cond: bool, msg: &str)`.
    /// Short-circuits `msg` so it is only evaluated when `cond` is false.
    fn check_assert_call(&mut self, args: &'a [CallArg], span: Span) -> ExprInfo {
        if args.is_empty() || args.len() > 2 {
            let found = Diagnostic::error(format!("`assert` takes 1 or 2 arguments, found {}", args.len()), span);
            let help = "write what has to be true, and if you like a text for when it isn't: `assert(n > 0, \"n is too small\")`";
            self.report(found.with_code("argument-form").with_help(help));
            self.check_args(args);
            return ExprInfo::void();
        }
        for arg in args {
            if arg.name.is_some() {
                self.mistake("argument-form", "`assert` does not take named arguments", arg.span);
            }
        }
        let mut cond_info = self.check_expr(&args[0].value, Some(&Type::Bool));
        self.needs_value(&mut cond_info, &args[0].value);
        if !cond_info.ty.is_error() && !cond_info.ty.is_never() && cond_info.ty != Type::Bool {
            let found = self.condition_error("`assert` condition", &cond_info.ty, &args[0].value);
            self.report(found.with_code("operand-type"));
        }
        if let Some(msg_arg) = args.get(1) {
            let base_len = self.vars.len();
            let before_msg = self.snapshot_vars();
            let mut msg_info = self.check_expr(&msg_arg.value, Some(&Type::StrView));
            self.needs_value(&mut msg_info, &msg_arg.value);
            let is_text = msg_info.ty == Type::StrView
                || msg_info.ty == Type::Str
                || matches!(&msg_info.ty, Type::Ref { inner, .. } if **inner == Type::Str);
            if !msg_info.ty.is_error() && !msg_info.ty.is_never() && !is_text {
                self.mistake(
                    "operand-type",
                    format!("`assert` message must be `&str` or `str`, found `{}`", msg_info.ty),
                    msg_arg.span,
                );
            }
            let after_msg = self.snapshot_vars();
            // Failure branch panics (diverges), so continuation after `assert` keeps pre-msg state.
            self.merge_two_branches(base_len, before_msg, false, after_msg, true);
        }
        if cond_info.diverges {
            return ExprInfo::never();
        }
        ExprInfo::void()
    }

    /// Checks the built-in `replace(&mut place, value)`, which gives back what was in the place before.
    fn check_replace(&mut self, args: &'a [CallArg], span: Span) -> ExprInfo {
        if args.len() != 2 || args.iter().any(|a| a.name.is_some()) {
            self.wrong_arguments("replace(place, value)", args, span);
            self.check_args(args);
            return ExprInfo::error();
        }
        let place = &args[0].value;
        match self.type_of(place).0 {
            Type::Ref { mutable: true, inner } => self.check_user_fn_call(&FnSig::replace(*inner), None, args, span),
            ty => {
                let is_wrong = self.check_args(args);
                if !is_wrong && !ty.is_error() {
                    self.mistake(
                        "operand-type",
                        format!("first argument to `replace` must be a `&mut` borrow, found `{ty}`"),
                        place.span,
                    );
                }
                ExprInfo::error()
            }
        }
    }

    /// `same_place(a, b)`: whether two pointers lead to the same place in memory.
    fn check_same_place(&mut self, args: &'a [CallArg], span: Span) -> ExprInfo {
        if args.len() != 2 || args.iter().any(|a| a.name.is_some()) {
            self.mistake("argument-form", "`same_place(a, b)` takes two pointers", span);
            self.check_args(args);
            return ExprInfo::error();
        }
        let first = &args[0].value;
        match self.type_of(first).0 {
            Type::Ref { inner, .. } => self.check_user_fn_call(&FnSig::same_place(*inner), None, args, span),
            Type::StrView => self.check_user_fn_call(&FnSig::same_place(Type::Str), None, args, span),
            ty => {
                let is_wrong = self.check_args(args);
                if !is_wrong && !ty.is_error() {
                    let found = Diagnostic::error(format!("`same_place` takes two pointers, found `{ty}`"), first.span)
                        .with_code("operand-type")
                        .with_note("a copy of a value has a place of its own, so only a pointer can say where a value is")
                        .with_help("write `&` in front of both");
                    self.report(found);
                }
                ExprInfo::error()
            }
        }
    }

    /// What the result of `replace` borrows: what the old value held. Unlike the result of a declared
    /// function, it is known to be moved out, so the place itself isn't locked any longer.
    fn replaced_borrows(&mut self, sig: &FnSig, place: &Expr, infos: &[ExprInfo], span: Span) -> ResultBorrows {
        if let ExprKind::Unary { op: UnaryOp::RefMut, expr } = &place.kind
            && let ExprKind::Ident(name) = &expr.kind
            && let Some(id) = self.lookup_var(name)
            && self.contains_borrow(&sig.return_type)
        {
            // Nothing of the old value stays in a variable that gets a new one.
            let var = &mut self.vars[id];
            return ResultBorrows {
                depth: var.value_depth,
                write_depth: var.write_depth,
                borrows: std::mem::take(&mut var.holds_borrows),
            };
        }
        let info = &infos[0];
        let is_known = self.is_known_pointer(&sig.params[0].1, info)
            && info.borrowed_vars.iter().any(|b| !b.from_mut_reborrow && !b.flat);
        if !is_known {
            return self.result_borrows(sig, Gives::Result, infos, span);
        }
        let (borrows, depth, write_depth) = self.collect_content_borrows(&info.borrowed_vars, None, info.value_depth, false);
        ResultBorrows { depth, write_depth, borrows }
    }

    /// Keeps a value that `print` or formatted text reads alive until all the others are ready too.
    fn lock_read_value(&mut self, info: &ExprInfo, in_call: bool, span: Span) {
        let mut entries = info.borrowed_vars.clone();
        // `print(j, eat(j))`: `j` is read in place.
        if let Some(p) = &info.place {
            if !self.registry.is_auto_copy(&info.ty) {
                entries.extend(self.derive_place_borrows(p, false, true, false, span));
            } else if matches!(info.ty, Type::Ref { .. })
                && let Some(target) = p.root
            {
                entries.push(BorrowEntry {
                    target,
                    fields: p.fields.clone(),
                    deep: p.deep,
                    flat: true,
                    from_mut_reborrow: p.deref_of_mut_var,
                    through: false,
                    several: false,
                    came_in: None,
                    in_new: 0,
                    new_value: None,
                    held_in: None,
                    only_mut: false,
                    assumed: None,
                    mutable: false,
                    span,
                });
            }
        }
        entries.into_iter().for_each(|entry| self.lock(entry, in_call));
    }

    /// True in the `string` of an `impl Debug`.
    fn is_own_string(&self) -> bool {
        let is_own = |(owner, name): (&str, &str)| self.registry.own_string(owner) == Some(name);
        self.fn_name.split_once('.').is_some_and(is_own)
    }

    /// Notes that the program shows `value`, which has the type `ty`. A function that shows `self` would call itself.
    fn show(&mut self, value: &Expr, ty: &Type) {
        let mut inner = value;
        while let ExprKind::Unary { op: UnaryOp::Deref | UnaryOp::Ref | UnaryOp::RefMut, expr } = &inner.kind {
            inner = expr;
        }
        if self.is_own_string() && matches!(&inner.kind, ExprKind::Ident(name) if name == "self") {
            let found = Diagnostic::error("`string` shows `self`, so it calls itself forever", value.span)
                .with_code("endless-string")
                .with_help("show the fields: `{self.x}`");
            self.report(found);
            return;
        }
        self.use_strings(ty, value.span);
    }

    /// Checks `f"{name} is {age}"`. Its values are only read. The result is a new `str`, or a pointer
    /// to it where a `&str` is wanted: `log(f"...")` is short for `log(&f"...")`.
    #[inline(never)]
    pub(super) fn check_format(&mut self, parts: &'a [FormatPart], expected: Option<&Type>, all: Span) -> ExprInfo {
        let lock_start = self.held();
        for part in parts {
            let FormatPart::Value { expr: value, spec } = part else {
                continue;
            };
            let mut info = self.check_expr(value, None);
            self.needs_value(&mut info, value);
            // What `:.2` needs says more about a type parameter.
            let is_param =
                matches!(info.ty.behind_pointers(), Type::Struct(name) if self.registry.stand_ins.contains(name));
            if let Some(advice) = not_text(&info.ty).filter(|_| !is_param || spec.is_none()) {
                let found = Diagnostic::error(format!("cannot format `{}` in formatted text", info.ty), value.span)
                    .with_code("cannot-format")
                    .with_help(advice);
                self.report(found);
            } else if let Some((spec, spec_span)) = *spec {
                let inner_ty = info.ty.behind_pointers();
                if !inner_ty.is_error() && !inner_ty.is_never() {
                    match spec {
                        FormatSpec::FloatPrecision(_) => {
                            if !matches!(inner_ty, Type::Float(_)) {
                                self.mistake(
                                    "operand-type",
                                    format!(
                                        "format specifier `{spec}` requires a floating-point value, found `{}`",
                                        info.ty
                                    ),
                                    spec_span,
                                );
                            }
                        }
                        FormatSpec::ZeroPadDec(_) | FormatSpec::Hex { .. } => {
                            if !inner_ty.is_int() {
                                self.mistake(
                                    "operand-type",
                                    format!("format specifier `{spec}` requires an integer value, found `{}`", info.ty),
                                    spec_span,
                                );
                            }
                        }
                    }
                }
            }
            self.show(value, &info.ty);
            self.lock_read_value(&info, false, value.span);
        }
        self.unlock_to(lock_start);
        let text = ExprInfo::primitive(Type::Str);
        if !wants_view(expected) {
            return text;
        }
        ExprInfo {
            ty: Type::StrView,
            value_depth: self.block_depth + 1,
            beyond_depth: Some(0),
            borrowed_vars: self.to_new_value(&text, false, all),
            ..ExprInfo::error()
        }
    }

    /// True if the brackets at the end of `callee` hold types, as in `add[int](1)`. After a variable or
    /// a field they hold an index: `handlers[i](1)`.
    fn has_types_in_brackets(&mut self, callee: &'a Expr) -> bool {
        match bracket_types(callee).map(|(inner, _)| &inner.kind) {
            Some(ExprKind::Ident(name)) => self.lookup_var(name).is_none(),
            Some(ExprKind::Field { object, field }) => !self.is_plain_field(object, &field.name),
            _ => false,
        }
    }

    /// Reports types in brackets after something that isn't generic, such as `nope[int](x)`.
    fn not_generic(&mut self, callee: &'a Expr) {
        let Some((inner, _)) = bracket_types(callee) else {
            return;
        };
        let name = match &inner.kind {
            ExprKind::Ident(name)
                if !is_builtin_function(name)
                    && name != "assert"
                    && name != BUILTIN_ASSERT
                    && !["replace", REPLACE, "same_place", SAME_PLACE].contains(&&**name)
                    && !self.registry.functions.contains_key(name) =>
            {
                let found = self.unknown_function(name, inner.span);
                self.report(found);
                return;
            }
            ExprKind::Ident(name) => name,
            ExprKind::Field { object, .. } if self.unknown_name(object) => return,
            ExprKind::Field { object, field } => {
                if let Some(owner) = self.type_without(object, &field.name) {
                    let value = ExprInfo { ty: Type::Struct(owner), ..ExprInfo::error() };
                    let found = self.no_method(&value, object, field);
                    self.report(found);
                    return;
                }
                &field.name
            }
            _ => return,
        };
        self.report(Diagnostic::error(not_generic(name), callee.span).with_code("not-generic"));
    }

    /// Checks a call of the function value that `callee` gives. The function type says as much about
    /// it as a signature does about a function.
    fn check_value_call(&mut self, callee: &'a Expr, value: &ExprInfo, args: &'a [CallArg], span: Span) -> ExprInfo {
        let ty = &value.ty;
        let name = value_name(callee);
        if !ty.is_error()
            && let Some(f) = ty.as_fn()
        {
            if args.iter().all(|a| a.name.is_none()) {
                self.findings.expr_types.insert(callee.span, ty.clone());
                let mut sig = f.to_sig(&name.unwrap_or_else(|| ty.to_string()));
                sig.is_closure = ty.behind_pointers_to_closure().is_some() || !value.borrowed_vars.is_empty();
                if let Some((mutable, f)) = ty.behind_pointers_to_closure() {
                    let sig = with_closure(sig, Type::make_ref(mutable, Type::Fn(Box::new(f.clone()))));
                    return self.check_user_fn_call(&sig, Some((callee, value.clone())), args, span);
                }
                return self.check_user_fn_call(&sig, None, args, span);
            }
            self.mistake("argument-form", "the arguments of a function value have no names", span);
        } else if matches!(ty, Type::Optional(inner) if inner.as_fn().is_some()) {
            let found = self.optional_used(OptionalUse::Itself("call"), callee, ty, callee.span);
            self.report(found);
        } else if !ty.is_error() {
            let variable = match &callee.kind {
                ExprKind::Ident(name) => self.lookup_var(name).map(|id| &self.vars[id]),
                _ => None,
            };
            let what = match variable {
                Some(var) => format!("`{}` has type `{ty}` and", var.name),
                None => format!("value of type `{ty}`"),
            };
            let found = Diagnostic::error(format!("{what} cannot be called"), callee.span)
                .with_code("not-callable")
                .with_label(variable.map_or(Span::default(), |var| var.decl_span), "declared here");
            self.report(found);
        }
        self.check_args(args);
        ExprInfo::error()
    }

    /// Checks a call of a built-in `method` that only reads its object, which is in `place`, and takes no `args`.
    #[inline(never)]
    fn reads_alone(&mut self, method: &Ident, args: &[CallArg], place: Option<&PlaceInfo>, object: Span, span: Span) {
        if !args.is_empty() {
            self.mistake("argument-form", format!("`.{}()` takes no arguments", method.name), span);
        }
        if let Some(place) = place {
            self.check_place_not_locked(place, false, "use", object);
        }
    }

    /// Reports that `object` has no `method`.
    #[cold]
    #[inline(never)]
    fn has_no_method(&mut self, value: &ExprInfo, object: &Expr, method: &Ident) -> ExprInfo {
        let found = self.no_method(value, object, method);
        self.report(found);
        ExprInfo::error()
    }

    /// Reports a name that is neither a variable nor a type. Returns false for anything else.
    pub(super) fn unknown_name(&mut self, expr: &Expr) -> bool {
        let ExprKind::Ident(name) = &expr.kind else {
            return false;
        };
        let known = self.lookup_var(name).is_some()
            || self.env.contains_key(name)
            || self.registry.is_type_name(name)
            || self.registry.generic_types.contains_key(name);
        if !known {
            let found = self.unknown_variable(name, expr.span, false);
            self.report(found);
        }
        !known
    }

    /// Checks `User.create("Ada")` or `Shape.Circle(3.0)`, where `name` is a struct or enum.
    fn check_type_member_call(
        &mut self,
        name: &str,
        member: &Ident,
        types: Option<Vec<TypeExpr>>,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let is_enum = self.registry.enums.contains_key(name);
        let by_trait = match self.which_from(name, member, args).map_or_else(|| self.by_trait(name, member), Ok) {
            Ok(found) => found,
            Err(problem) => {
                problem.into_iter().for_each(|found| self.report(*found));
                self.check_args(args);
                return ExprInfo::error();
            }
        };
        self.use_function(name, member, &by_trait);
        let asked = &member.name;
        let member = match &by_trait {
            Some(found) => &found.name,
            None => member,
        };
        let declared = &member.name;
        if by_trait.is_none()
            && let Some(problem) = self.registry.private_member(&self.fn_name, name, member, true)
        {
            self.report(problem);
        }
        let has_self = || takes_self(asked, member.span);
        let no_types = || Diagnostic::error(not_generic(declared), member.span).with_code("not-generic");
        let problem = if let Some(template) = self.method_template(name, declared) {
            if self.templates.functions[&template].decl.has_self {
                has_self()
            } else {
                let sig =
                    self.function_version(&template, Some(name), types.as_deref(), false, args, expected, member, span);
                return match sig {
                    Some(sig) => self.check_user_fn_call(&sig, None, args, span),
                    None => ExprInfo::error(),
                };
            }
        } else {
            let registry = self.registry;
            match registry.functions.get(&format!("{name}.{declared}")) {
                Some(sig) if sig.has_self => has_self(),
                Some(_) if types.is_some() => no_types(),
                Some(sig) => {
                    let reported = self.diagnostics.len();
                    let info = self.check_user_fn_call(sig, None, args, span);
                    self.name_for_finished_text(sig, member.span, reported);
                    return info;
                }
                None if is_enum && types.is_some() => no_types(),
                None if is_enum => return self.check_enum_ctor(name, member, args, span),
                None => self.no_function(name, member),
            }
        };
        self.report(problem);
        self.check_args(args);
        ExprInfo::error()
    }

    /// The full name of a function that is called, with its old name if that one is written between the places in `at`.
    fn as_called(&self, sig: &FnSig, at: std::ops::Range<usize>) -> String {
        let name = sig.name.trim_start_matches(':');
        let is_there = |now: &str| {
            let mut names = self.findings.names.iter();
            names.any(|(span, name)| at.contains(&span.start) && name == now)
        };
        match name.rsplit_once('.').and_then(|(owner, now)| Some((owner, now, name_before(now)?))) {
            Some((owner, now, old)) if is_there(now) => format!("{owner}.{old}"),
            _ => name.to_string(),
        }
    }

    /// Checks a call to a declared function. For `object.method(...)`, `receiver` is the object and
    /// what was found out about it, and fills the `self` parameter.
    pub(super) fn check_user_fn_call(
        &mut self,
        sig: &FnSig,
        receiver: Option<(&'a Expr, ExprInfo)>,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        self.findings.reached.push(sig.places.name);
        let self_count = usize::from(receiver.is_some());
        if self.has_default(&sig.params[self_count..]) {
            let params: Vec<(&str, Span)> = sig.params[self_count..].iter().map(|(name, _, place)| (name.as_str(), *place)).collect();
            let start = receiver.as_ref().map_or(span.start, |(object, _)| object.span.end);
            let name = self.as_called(sig, start..args.first().map_or(span.end, |arg| arg.span.start));
            if self.leaves_out_params(&name, &params, args, span) {
                return ExprInfo::error();
            }
        }
        if args.len() + self_count != sig.params.len() {
            let start = receiver.as_ref().map_or(span.start, |(object, _)| object.span.end);
            self.report_made(|this| {
                let takes = count(sig.params.len() - self_count, "argument");
                let name = this.as_called(sig, start..args.first().map_or(span.end, |arg| arg.span.start));
                let message = format!("`{name}` takes {takes}, found {}", args.len());
                let found = Diagnostic::error(message, span).with_code("argument-count");
                let place = sig.places.name;
                if place == Span::default() { found } else { found.with_label(place, "defined here") }
            });
            self.check_args(args);
            return ExprInfo::error();
        }

        if sig.error_type.is_some() || sig.return_type == Type::Void {
            self.callees.insert(span, sig.places);
        }

        let mut arg_infos: Vec<ExprInfo> = Vec::with_capacity(sig.params.len());
        let lock_start = self.held();
        let arg_span = |i: usize| match i.checked_sub(self_count) {
            Some(j) => args[j].span,
            None => receiver.as_ref().map_or(span, |(object, _)| object.span),
        };
        let arg_spans: Vec<Span> = (0..sig.params.len()).map(arg_span).collect();

        // What C can change through a pointer.
        let is_in_c = self.registry.c_functions.contains(&sig.name);
        let is_address = |ty: &Type| is_in_c && matches!(ty, Type::Ref { mutable: true, .. });

        let mut object_root = None;
        // The fields of one value never lead to the same data if something can change it. So `x.a.add(x.b)` can't go wrong.
        let object = receiver.as_ref().and_then(|(object, _)| field_path(object));
        let is_apart = |arg: &CallArg| object.as_ref().zip(field_path(&arg.value)).is_some_and(|(a, b)| are_apart(a, &b));
        let apart: Vec<bool> = args.iter().map(is_apart).collect();
        if let Some((object, recv)) = receiver {
            object_root = recv.place.as_ref().and_then(|place| place.root);
            arg_infos.push(self.check_receiver(sig, object, recv));
        }

        let can_edit = !sig.name.contains('[') && module_of(&sig.name) == module_of(&self.fn_name);
        let leaves_out = args.iter().any(|arg| is_put_in(arg.value.span));
        for (arg, (pname, pty, pspan)) in args.iter().zip(&sig.params[self_count..]) {
            if let Some(n) = &arg.name
                && !is_name_of(&n.name, pname)
            {
                self.mistake(
                    "argument-form",
                    format!("argument name `{}` does not match parameter `{pname}`", n.name),
                    n.span,
                );
            }
            let errors = self.diagnostics.len();
            let mut info = match self.finished_branches(sig, pty, &arg.value) {
                Some(info) => info,
                None if self.json_without_sign(pty, &arg.value) => ExprInfo::primitive(short_json::json()),
                None => self.check_expr(&arg.value, Some(pty)),
            };
            if can_edit && self.diagnostics.len() > errors {
                self.or_take_the_value(sig, arg_infos.len(), &arg.value);
            }
            self.needs_value(&mut info, &arg.value);
            // The key of a map with `str` keys. If the map only reads it, like in `m.get(key)`, it can be a `str` too.
            let owns_keys = |map: &Type| matches!(map.behind_pointers(), Type::Map(key, _) if **key == Type::Str);
            let is_own_key = sig.name == GET_OR_INSERT && pname == "key" && owns_keys(&sig.params[0].1);
            if is_own_key && *pty == Type::StrView && info.ty == Type::Str {
                let borrowed_vars = self.key_borrows(&info, arg.value.span);
                info = ExprInfo { ty: Type::StrView, borrowed_vars, place: None, ..info };
            }
            self.refuse_finished_text(sig, pty, &mut info, &arg.value);
            let errors = self.diagnostics.len();
            // After a mistake, `info` has no type any more.
            let given = leaves_out.then(|| info.ty.clone());
            let wanted = if short_json::is_written(span) { Wanted::Here } else { Wanted::Param(*pspan) };
            self.check_type_for(pty, &mut info, &arg.value, wanted);
            if let Some(given) = given.filter(|_| self.diagnostics.len() > errors) {
                self.or_with_name(&sig.params[arg_infos.len()..], &args[arg_infos.len() - self_count..], &given);
            }

            // Reborrow `&mut T` arguments when passed to a `&mut T` or `&T` (or `&str`) parameter,
            // so `show(u); edit(u)` and `edit(u); edit(u)` work cleanly without consuming `u`!
            let reborrow_mut_param: Option<bool> = match (pty, &info.ty) {
                (
                    Type::Ref {
                        mutable: p_mut,
                        inner: p_in,
                    },
                    Type::Ref {
                        mutable: true,
                        inner: a_in,
                    },
                ) if info.place.is_some() && (p_in == a_in || !p_mut && is_view(pty)) => Some(*p_mut),
                (
                    Type::StrView,
                    Type::Ref {
                        mutable: true,
                        inner: a_in,
                    },
                ) if **a_in == Type::Str && info.place.is_some() => Some(false),
                _ => None,
            };

            if let Some(p_mut) = reborrow_mut_param {
                let place = info.place.as_ref().unwrap();
                if p_mut && place.through_immutable_ref {
                    let found = self.cannot_change(Change::Borrow, Some(place), arg.value.span);
                    self.report(found);
                }
                self.check_place_not_locked(
                    place,
                    p_mut,
                    if p_mut { "mutably borrow" } else { "borrow" },
                    arg.value.span,
                );
                let pointee_flat = match &info.ty {
                    Type::Ref { inner, .. } => !self.contains_borrow(inner),
                    _ => true,
                };
                if let Some(r) = place.root {
                    push_borrow_unique(
                        &mut info.borrowed_vars,
                        BorrowEntry {
                            target: r,
                            fields: place.fields.clone(),
                            deep: place.deep,
                            flat: pointee_flat,
                            from_mut_reborrow: place.kind == PlaceKind::DirectVar && !place.through_ref,
                            through: true,
                            several: false,
                            came_in: None,
                            in_new: 0,
                            new_value: None,
                            held_in: None,
                            only_mut: false,
                            assumed: None,
                            mutable: p_mut,
                            span: arg.value.span,
                        },
                    );
                }
                for b in self.pointers_passed(place, arg.value.span) {
                    push_borrow_unique(&mut info.borrowed_vars, b);
                }
                // Downgrade locks pushed during the call if freezing `&mut T` -> `&T`.
                if !p_mut {
                    for b in &mut info.borrowed_vars {
                        b.mutable = false;
                    }
                }
            } else if !(self.registry.is_c_value(&info.ty) && self.registry.c_functions.contains(&sig.name)) {
                // C gets a copy of a struct, as in every call in C, so that one stays here.
                if is_own_key { self.give_key_away(&info, &arg.value) } else { self.consume_value(&info, arg.value.span) }
            }

            // Lock all borrows held by this argument for the evaluation of all subsequent arguments!
            // Catches `f(&xs[0], grow(&mut xs))`, `f(&x, consume(x))`, `swap(&mut x, &mut x)`.
            if is_address(pty) {
                self.hold_address(&info);
            } else {
                self.hold_argument(&info);
            }

            arg_infos.push(info);
        }

        self.unlock_to(lock_start);
        for i in (0..arg_infos.len()).filter(|&i| is_address(&sig.params[i].1)) {
            self.check_address_alone(i, &arg_infos, &arg_spans, all_args(args));
        }
        // A method that takes its object holds it like any other argument.
        if self_count == 1 && matches!(sig.params[0].1, Type::Ref { .. } | Type::StrView) {
            self.check_receiver_conflicts(sig, &arg_infos, &arg_spans, &apart);
            let moving: Vec<&[BorrowEntry]> = arg_infos.iter().map(|arg| &arg.borrowed_vars[..]).collect();
            self.check_no_new_pointer(object_root, &arg_infos[0].borrowed_vars, &moving, false, all_args(args));
        }

        let ret_ty = match &sig.error_type {
            Some(err_ty) => Type::Fallible {
                ok: Box::new(sig.return_type.clone()),
                err: Box::new(err_ty.clone()),
            },
            None => sig.return_type.clone(),
        };

        // `replace` gives back what was there before it stores the new value.
        let replaced = (sig.name == REPLACE).then(|| self.replaced_borrows(sig, &args[0].value, &arg_infos, span));
        // For others, what the call stored comes first: the result can be one of the things it stored.
        for i in 0..sig.params.len() {
            self.record_call_stores(sig, i, &arg_infos, &arg_spans, span);
        }
        if sig.never_returns() {
            return ExprInfo::never();
        }
        let ok = replaced.unwrap_or_else(|| self.result_borrows(sig, Gives::Result, &arg_infos, span));
        let err = self.result_borrows(sig, Gives::Error, &arg_infos, span);
        self.note_lent(sig, Gives::Result, &ok.borrows, span);
        if can_edit {
            self.note_choices(sig, &arg_infos, span);
        }
        self.note_lent(sig, Gives::Error, &err.borrows, span);

        ExprInfo {
            ty: ret_ty,
            value_depth: ok.depth,
            write_depth: ok.write_depth,
            err_depth: err.depth,
            err_borrows: err.borrows,
            borrowed_vars: ok.borrows,
            place: None,
            diverges: false,
            beyond_depth: None,
            gives: None,
            temp: None,
        }
    }

    /// Works out what the `self` parameter gets when `object.method(...)` is called.
    ///
    /// `&self` and `&mut self` borrow the object, so the call reads as if `&` or `&mut` had been
    /// written. The object can still be read while the other arguments are worked out, which is
    /// what makes `cart.add(cart.total())` work.
    pub(super) fn check_receiver(&mut self, sig: &FnSig, object: &'a Expr, recv: ExprInfo) -> ExprInfo {
        let span = object.span;
        let method = sig.name.rsplit('.').next().unwrap_or(&sig.name);
        let self_ty = sig.params[0].1.clone();
        let mutable = matches!(self_ty, Type::Ref { mutable: true, .. });
        if !matches!(self_ty, Type::Ref { .. } | Type::StrView) {
            // `self` by value: the method takes the object.
            if matches!(recv.ty, Type::Ref { .. }) {
                let is_task = self.registry.result_of_task(recv.ty.behind_pointers()).is_some();
                let copy = match is_task {
                    true => Some("`sync.wait_each(tasks)` waits for all tasks in a list"),
                    false => self.can_copy_out(&recv.ty).then_some("copy it first with `.copy()`"),
                };
                let found = Diagnostic::error(format!("`.{method}()` takes `self` by value, not a borrow"), span)
                    .with_code("self-by-value")
                    .with_some_help(copy);
                self.report(found);
                return ExprInfo::error();
            }
            let mut recv = recv;
            self.keep_temp(&mut recv);
            self.materialize_place_value(&mut recv);
            self.consume_value(&recv, span);
            self.hold_argument(&recv);
            return recv;
        }

        // A `&T` can be passed along as it is. For a `&&T`, the method gets the pointer behind it, as with `(*x).len()`.
        let is_one_pointer = |ty: &Type| matches!(ty, Type::Ref { mutable: false, inner } if !matches!(**inner, Type::Ref { .. } | Type::StrView));
        if !mutable && is_one_pointer(&recv.ty) {
            if let Some(p) = &recv.place {
                self.check_place_not_locked(p, false, "use", span);
            }
            let mut recv = recv;
            self.materialize_place_value(&mut recv);
            self.lock_for_call(&recv.borrowed_vars);
            return ExprInfo {
                ty: self_ty,
                ..recv
            };
        }

        let behind = self.behind_pointers(&recv, span);
        let place = behind.place.clone();
        if behind.ty == Type::StrView {
            // Text that `object` only points at.
            if mutable {
                let found = Diagnostic::error(format!("cannot call `.{method}()` on `&str`"), span)
                    .with_code("read-only-text")
                    .with_help("make an owned `str` first with `str(...)`");
                self.report(found);
            }
            if let Some(p) = &place {
                self.check_place_not_locked(p, false, "use", span);
            }
            let (depth, borrowed_vars) = self.receiver_borrow_info(&behind, &place, true, span);
            self.lock_for_call(&borrowed_vars);
            return ExprInfo {
                ty: self_ty,
                beyond_depth: Some(depth),
                value_depth: depth,
                borrowed_vars,
                ..ExprInfo::error()
            };
        }
        let flat = match &self_ty {
            Type::Ref { inner, .. } => !self.contains_borrow(inner),
            _ => true,
        };
        // A new value goes away after the statement, so a built-in method without a result does nothing for it.
        // What a method stores in it isn't followed, so it must not be able to hold a borrow.
        let is_lost = sig.places.name == Span::default() && sig.return_type == Type::Void;
        let can_change_new = !is_lost && !self.contains_borrow(self_ty.behind_pointers());
        let Some(p) = &place else {
            if mutable && !can_change_new {
                let found = self.cannot_change(Change::Call(method), None, span);
                self.report(found);
            }
            let borrowed_vars = self.to_new_value(&recv, mutable, span);
            self.lock_for_call(&borrowed_vars);
            return ExprInfo {
                ty: self_ty,
                beyond_depth: Some(recv.value_depth),
                value_depth: self.block_depth + 1,
                borrowed_vars,
                ..ExprInfo::error()
            };
        };

        if mutable && !p.mutable && !(p.is_temporary() && can_change_new) {
            let found = self.cannot_change(Change::Call(method), Some(p), span);
            // A generic method can be fine with other types.
            let code = if p.through_immutable_ref { "read-only-borrow" } else { "receiver-not-mutable" };
            self.report(found.with_code(code));
        }
        let action = if mutable { "mutably borrow" } else { "borrow" };
        self.check_place_not_locked(p, mutable, action, span);
        let mut borrowed_vars = self.derive_place_borrows(p, mutable, flat, false, span);
        if !p.through_ref && p.root.is_none() {
            let inside = self.to_new_value(&ExprInfo { ty: behind.ty.clone(), ..recv.clone() }, mutable, span);
            self.lock_for_call(&inside);
            borrowed_vars.extend(inside);
        }
        // The arguments can still read the object, but not change it.
        self.push_two_phase_read_locks(p, span);
        let beyond = self.place_content_depth(p, &recv);
        ExprInfo {
            ty: self_ty,
            beyond_depth: Some(beyond),
            value_depth: if flat { p.place_depth } else { p.place_depth.max(beyond) },
            write_depth: if mutable { p.write_depth } else { usize::MAX },
            borrowed_vars,
            ..ExprInfo::error()
        }
    }

    /// Keeps `borrows` locked until the call's arguments have all been worked out.
    pub(super) fn lock_for_call(&mut self, borrows: &[BorrowEntry]) {
        for b in borrows {
            self.lock(b.clone(), true);
        }
    }

    /// Keeps an argument, or a part of a new value, until the others have been worked out as well.
    pub(super) fn hold_argument(&mut self, info: &ExprInfo) {
        if self.registry.closing_of(&info.ty) == Closing::Stores {
            self.waiting.push(ClosingValue::new(info));
        }
        self.lock_for_call(&info.borrowed_vars);
    }

    /// The same for a `&mut T` that goes to C. Only the address is needed until C runs, so the arguments after it can
    /// still read the data: `fill(&mut xs, xs.len())`. But nothing may move it. `check_address_alone` does the rest.
    fn hold_address(&mut self, info: &ExprInfo) {
        for b in &info.borrowed_vars {
            if matches!(self.vars[b.target].ty, Type::Ref { .. }) {
                self.pinned.push(b.target);
            }
            self.lock(BorrowEntry { mutable: false, ..b.clone() }, true);
        }
    }

    /// What is held now. `unlock_to` lets go of everything that comes after it.
    pub(super) fn held(&self) -> Held {
        Held {
            locks: self.scoped_locks.len(),
            waiting: self.waiting.len(),
            pinned: self.pinned.len(),
        }
    }

    pub(super) fn unlock_to(&mut self, before: Held) {
        self.scoped_locks.truncate(before.locks);
        self.waiting.truncate(before.waiting);
        self.pinned.truncate(before.pinned);
    }

    /// The object was only locked for reading while the arguments were worked out. Once the method
    /// runs, no argument may still borrow something that `self` can change.
    /// `apart` says which arguments are in another field than the object.
    fn check_receiver_conflicts(&mut self, sig: &FnSig, infos: &[ExprInfo], spans: &[Span], apart: &[bool]) {
        for (j, info) in infos.iter().enumerate().skip(1).filter(|(j, _)| !apart[j - 1]) {
            let clash = infos[0].borrowed_vars.iter().find_map(|a| {
                let clashes = |b: &BorrowEntry| {
                    b.hits(a.target, &a.fields)
                        && (a.mutable || b.mutable)
                        && match self.stand_in_param(a.target) {
                            Some(param) => {
                                let changes = self.types_at_borrow(a);
                                // What a `&` in the parameter points at can't change through it.
                                let reached = self.registry.types_behind_mut(self.param_ty(param), &b.fields);
                                !reached.is_empty()
                                    && changes.iter().any(|t| self.registry.can_point_into(&info.ty, t))
                            }
                            None => self.registry.can_point_into(&info.ty, &self.vars[a.target].ty),
                        }
                };
                info.borrowed_vars.iter().any(clashes).then_some(a.target)
            });
            if let Some(target) = clash {
                let method = sig.name.rsplit('.').next().unwrap_or(&sig.name);
                let name = &self.vars[target].name;
                let message = format!("cannot borrow `{name}` while `.{method}()` mutably borrows it");
                let found = Diagnostic::error(message, spans[j])
                    .with_code("receiver-borrow")
                    .with_label(spans[0], format!("mutably borrowed by `.{method}()`"));
                self.report(found);
            }
        }
    }

    /// What a value of type `holder` can borrow through `source`, and how long that lives. `None` if the
    /// types rule it out. `sources` are the types of everything the value is made from, or empty if it is
    /// added to a value that was there.
    pub(super) fn borrows_through(
        &self,
        holder: &Type,
        source: &Source,
        sources: &[Type],
        span: Span,
    ) -> Option<(usize, Vec<BorrowEntry>)> {
        let Source { param_ty, path, info, is_taken, .. } = *source;
        // The function can also give the closure itself back.
        if let Some(gives) = info.gives.as_ref().filter(|_| !self.registry.holds_closure(holder))
            && let Some((_, f)) = param_ty.as_closure()
        {
            return self.borrows_given(holder, gives, f, span);
        }
        let at_path = self.types_at(param_ty, path);
        let possible = |t: &Type| {
            self.points_into(holder, t) || self.output_can_borrow_from(holder, t)
        };
        if !at_path.iter().any(possible) {
            return None;
        }
        let points_at_own = !is_taken && at_path.iter().any(|t| self.points_into(holder, t));
        let mut borrows = Vec::new();
        let mut depth = info.value_depth;
        let (own, behind) = source.reach.get_or_init(|| {
            let own = self.argument_data(param_ty, path, info);
            let behind = self.data_behind(param_ty, &own);
            (own, behind)
        });
        if self.is_known_pointer(param_ty, info) {
            if points_at_own {
                borrows.extend(own.iter().cloned());
            } else {
                // A `&Parser` whose own memory the holder can't point into only passes on what the
                // parser itself borrows, which can live longer than the parser.
                depth = self.depth_behind(info);
                if at_path.iter().any(|t| self.leads_beyond(holder, t)) {
                    borrows.extend(own.iter().cloned().map(BorrowEntry::lock_only));
                }
            }
        } else {
            // A pointer to a new value, or to a part of one, leads to everything that value points at.
            let to_new = own.iter().any(|b| b.in_new > 0) && self.points_on_the_way(holder, &at_path, is_taken);
            borrows.extend(own.iter().filter_map(|b| match b.in_new > 0 {
                true if to_new => Some(b.clone()),
                // If it holds this at all, then without a new value in between.
                true => self.borrow_or_lock(holder, &BorrowEntry { in_new: 0, ..b.clone() }),
                false => self.borrow_or_lock(holder, b),
            }));
            if matches!(param_ty, Type::Ref { .. }) && !points_at_own {
                depth = match own.iter().any(|b| b.in_new > 0) {
                    true => self.depth_behind(info),
                    false => info.beyond_depth.unwrap_or(depth),
                };
            }
        }
        let direct = if self.is_known_pointer(param_ty, info) {
            at_path
        } else {
            let pointees = at_path.iter().map(|t| self.direct_pointees(t));
            pointees.flat_map(|found| found.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>()).collect()
        };
        if direct.iter().any(|t| self.can_split(t, holder)) {
            borrows.iter_mut().for_each(|b| b.several = true);
        }
        // A `&` that goes through a `&mut` gets a borrow of its own: where it is stored later, the way to
        // its data has to stay locked.
        let is_beside = |types: &[Type]| types.iter().any(|t| self.view_beside(holder, t, sources));
        let view = |b: &BorrowEntry| BorrowEntry { mutable: false, several: false, ..b.clone() };
        // If the result has a `&mut` to all of it, there is no `&` to it as well.
        let is_only_mut = |types: &[Type]| !types.iter().any(|t| self.view_of(holder, t, sources)) && !is_beside(types);
        let only_mut = is_only_mut(&direct);
        borrows.iter_mut().for_each(|b| b.only_mut = only_mut);
        if is_beside(&direct) {
            let views: Vec<BorrowEntry> = borrows.iter().map(view).collect();
            borrows.extend(views);
        }
        for Reached { borrow, .. } in behind {
            let types = self.types_at_borrow(borrow);
            let mut borrow = borrow.clone();
            borrow.several |= types.iter().any(|t| self.can_split(t, holder));
            let Some(mut kept) = self.borrow_or_lock(holder, &borrow) else {
                continue;
            };
            kept.only_mut = is_only_mut(&types);
            borrows.extend(is_beside(&types).then(|| view(&kept)));
            borrows.push(kept);
        }
        // A parameter's data is locked through the parameter itself.
        borrows.retain(|b| !b.from_mut_reborrow || self.stand_in_param(b.target).is_none());
        let mut out = Vec::new();
        let came_in = Some(Rc::new(holder.clone()));
        for b in borrows {
            let came_in = came_in.clone();
            push_borrow_unique(&mut out, BorrowEntry { deep: true, came_in, held_in: None, span, ..b });
        }
        self.add_views(holder, &mut out);
        Some((depth, out))
    }

    /// The same for an argument that is a new closure of the type `f`. For the function, it is as if it had the values that the
    /// closure `gives`, and more than once.
    fn borrows_given(&self, holder: &Type, gives: &closures::Gives, f: &FnType, span: Span) -> Option<(usize, Vec<BorrowEntry>)> {
        let value = ExprInfo {
            value_depth: gives.depth,
            write_depth: gives.write_depth,
            borrowed_vars: gives.borrows.clone(),
            ..ExprInfo::error()
        };
        let mut found: Option<(usize, Vec<BorrowEntry>)> = None;
        for ty in [Some(&f.return_type), f.error_type.as_ref()].into_iter().flatten() {
            let source = Source { param_ty: ty, path: &[], info: &value, is_taken: false, reach: OnceCell::new() };
            // Without the types of all sources, no `&mut` in the result counts as the only pointer to its data.
            if let Some((depth, borrows)) = self.borrows_through(holder, &source, &[], span) {
                let (known_depth, known) = found.get_or_insert_default();
                *known_depth = depth.max(*known_depth);
                borrows.into_iter().for_each(|b| push_borrow_unique(known, b));
            }
        }
        if let Some((_, borrows)) = found.as_mut().filter(|_| self.keeps_several_pointers(holder)) {
            borrows.iter_mut().for_each(|b| b.several = true);
        }
        found
    }

    /// True if a pointer kept in a `holder` could point at a value with pointers in it, somewhere on the way
    /// through `types` to the data at the end. With `is_taken`, not at `types` themselves.
    fn points_on_the_way(&self, holder: &Type, types: &[Type], is_taken: bool) -> bool {
        let pointees = self.direct_pointees(holder);
        let with_pointers = pointees.iter().filter(|(_, t)| self.contains_borrow(t));
        let pointers: Vec<Type> = with_pointers.map(|(_, t)| Type::make_ref(false, t.clone())).collect();
        if pointers.is_empty() {
            return false;
        }
        let mut on_the_way: Vec<Type> = types.to_vec();
        let mut next = 0;
        while let Some(ty) = on_the_way.get(next) {
            if !(is_taken && next < types.len()) && pointers.iter().any(|p| self.points_into(p, ty)) {
                return true;
            }
            for (_, behind) in self.direct_pointees(ty).iter() {
                if !on_the_way.contains(behind) {
                    on_the_way.push(behind.clone());
                }
            }
            next += 1;
        }
        false
    }

    /// True if `info` is a pointer to stored data, so its borrows say exactly where it points. For a
    /// pointer to a temporary value they say what is inside that value.
    pub(super) fn is_known_pointer(&self, param_ty: &Type, info: &ExprInfo) -> bool {
        matches!(param_ty, Type::Ref { .. } | Type::StrView)
            && info.value_depth <= self.block_depth
            && !info.borrowed_vars.iter().any(|b| b.in_new > 0)
    }

    /// The data an argument gives access to directly: what a pointer points at (or the field `path`
    /// of it), and what the pointers in any other value point at.
    pub(super) fn argument_data(&self, param_ty: &Type, path: &[String], info: &ExprInfo) -> Vec<BorrowEntry> {
        // The borrows of `w.r` can belong to other fields of `w`, so they can't be narrowed.
        let exact = self.is_known_pointer(param_ty, info)
            && info.place.as_ref().is_none_or(|p| p.kind == PlaceKind::DirectVar);
        let borrows = info.borrowed_vars.iter();
        borrows
            .map(|b| if exact { self.sub_borrow(b, path, false, false, b.mutable, b.span) } else { b.clone() })
            .collect()
    }

    /// How long the data lives that the data behind a pointer borrows.
    pub(super) fn depth_behind(&self, info: &ExprInfo) -> usize {
        if let Some(depth) = info.beyond_depth {
            return depth;
        }
        if info.borrowed_vars.iter().any(|b| b.in_new > 0) {
            return self.collect_content_borrows(&info.borrowed_vars, None, info.value_depth, false).1;
        }
        let targets = info.borrowed_vars.iter().filter(|b| !b.from_mut_reborrow);
        let depths = targets.map(|b| self.vars[b.target].value_depth);
        depths.max().unwrap_or(info.value_depth)
    }

    /// Everything that can be reached by following pointers kept in `start`, which are the borrows of a
    /// value of type `param`.
    pub(super) fn data_behind(&self, param: &Type, start: &[BorrowEntry]) -> Vec<Reached> {
        let mut out: Vec<Reached> = Vec::new();
        let mut found_at: Vec<Rc<DataAt>> = Vec::new();
        // Whether a `&` leads to the data. An entry that is mutable can stand for a `&` too: a call that
        // returns `Reader(text: &h.text, words: &mut h.words)` only says that it can change `h`.
        if cfg!(debug_assertions) && !self.has_data_behind_locks(param, start) {
            self.without_data.borrow_mut().get_or_insert_with(|| format!("{start:?}"));
        }
        let own_leaves = self.leaves_of(param);
        let is_lent = |b: &BorrowEntry| {
            let data = self.data_at(b);
            let mut shared = own_leaves.iter().filter(|leaf| leaf.is_shared);
            !b.through && (!b.mutable || shared.any(|leaf| self.fits(*leaf, &data)))
        };
        let first = |b: &BorrowEntry| {
            let only_mut = b.only_mut || matches!(self.view_kept_in(std::slice::from_ref(param), b), Some(View::None));
            (BorrowEntry { only_mut: only_mut && b.mutable, ..b.clone() }, is_lent(b))
        };
        let mut waiting: Vec<(BorrowEntry, bool)> = start.iter().map(first).collect();
        while let Some((b, is_lent)) = waiting.pop() {
            let depth = self.vars[b.target].value_depth;
            let of_caller = self.stand_in_param(b.target);
            // What a parameter pointed at when the function was called. No other variable has this.
            let from_caller = self.stand_in_of(b.target);
            let holders = self.types_at_borrow(&b);
            let leaves: Vec<Leaf> = holders.iter().flat_map(|t| self.leaves_of(t).to_vec()).collect();
            // The pointers in there that a value of type `param` leads to.
            let led: Option<Vec<_>> = holders.iter().map(|t| self.leaves_reached(param, t)).collect();
            for (i, mut borrow) in self.content_of(&b).into_iter().enumerate() {
                borrow.deep = true;
                // Whoever goes through a `&` can make a `&` to everything behind it.
                borrow.only_mut &= b.only_mut && !is_lent;
                let known = out.iter().position(|r| same_borrow_entry(&r.borrow, &borrow));
                if known.is_none() {
                    found_at.push(self.data_at(&borrow));
                }
                let data = &found_at[known.unwrap_or(out.len())];
                let is_led = || {
                    let mut led = led.iter().flatten().flat_map(|leaves| leaves.iter());
                    led.any(|leaf| self.fits(*leaf, data) || self.goes_through(*leaf, data))
                };
                // The first entry of a parameter stands for everything the caller put there. But a `&` to
                // what is behind a `&mut` there is new: nobody can read that while the `&mut` is in use, so
                // this function lent it out. And if the data isn't in `b` itself, the other pointers in `b`
                // can't be reached.
                let is_new = match of_caller {
                    Some(id) => i > 0 || is_lent && self.can_change_through(id, &borrow.fields),
                    None => Some(borrow.target) != from_caller,
                };
                let is_new = is_new && (led.is_none() || is_led());
                // If a `&mut` to it can be kept there, and if a `&` can. A lock on the way to the data says
                // nothing about the pointer itself.
                let mut fits = leaves.iter().filter(|leaf| self.fits(**leaf, data));
                // The same is true for the lock that comes with a `&mut`.
                let can_change = borrow.mutable && fits.clone().any(|leaf| !leaf.is_shared);
                let is_mut = can_change && borrow.points_at_target();
                let has_view = is_lent || fits.any(|leaf| leaf.is_shared);
                let is_view = !can_change || has_view;
                let kept_by = is_new.then_some(b.target);
                let is_mut = is_new && is_mut;
                if is_new {
                    // Two variables can't keep the same `&mut`, and no `&` to the same data next to one.
                    // So these are two pointers.
                    let others = out.iter_mut().filter(|r| r.kept_by.is_some_and(|id| id != b.target));
                    let others = others.filter(|r| r.is_mut || is_mut);
                    others.for_each(|r| mark_two_pointers(&mut r.borrow, &mut borrow));
                }
                // What is behind it has to be looked at again if there is a new way to it.
                let is_seen = |r: &Reached| !is_new || r.is_new && (r.is_view || !is_view);
                if !known.is_some_and(|known| is_seen(&out[known])) {
                    waiting.push((borrow.clone(), is_new && is_view));
                }
                match known {
                    Some(known) => {
                        let seen = &mut out[known];
                        seen.borrow.add_pointers(&borrow);
                        seen.kept_by = seen.kept_by.or(kept_by);
                        seen.is_mut |= is_mut;
                        seen.is_view |= is_view;
                        seen.has_view |= has_view;
                        seen.is_new |= is_new;
                    }
                    None => out.push(Reached { borrow, kept_by, is_mut, is_view, has_view, depth, is_new }),
                }
            }
        }
        out
    }

    /// What `what` can borrow from through the argument `info` for `source`.
    fn source<'s>(&self, sig: &'s FnSig, what: Gives, source: &'s FromSource, info: &'s ExprInfo) -> Source<'s> {
        Source {
            param_ty: &sig.params[source.param].1,
            path: &source.fields,
            info,
            is_taken: self.is_taken_out(sig, what, source),
            reach: OnceCell::new(),
        }
    }

    /// What a call's result (or error) borrows.
    pub(super) fn result_borrows(&self, sig: &FnSig, what: Gives, infos: &[ExprInfo], span: Span) -> ResultBorrows {
        let mut out = ResultBorrows::default();
        let Some(ty) = sig.type_of(what) else {
            return out;
        };
        let all_sources = sig.sources_of(what);
        let types = all_sources.iter().map(|s| self.types_at(&sig.params[s.param].1, &s.fields));
        let types: Vec<Type> = types.flat_map(|found| found.to_vec()).collect();
        for source in &all_sources {
            let info = &infos[source.param];
            let through = self.source(sig, what, source, info);
            let found = self.borrows_through(ty, &through, &types, span);
            if let Some((depth, borrows)) = found {
                let (_, _, behind) = self.collect_content_borrows(&info.borrowed_vars, None, info.value_depth, false);
                out.depth = out.depth.max(depth);
                out.write_depth = out.write_depth.min(info.write_depth).min(behind);
                combine_borrows(&mut out.borrows, borrows);
            }
        }
        out
    }

    /// Remembers what the result of a call would borrow from with each `from` that its function could have but doesn't.
    pub(super) fn note_choices(&mut self, sig: &FnSig, infos: &[ExprInfo], span: Span) {
        let ty = &sig.return_type;
        if sig.return_from.is_some() || !self.contains_borrow(ty) {
            return;
        }
        let lends = |of: &Type| self.output_can_borrow_from(ty, of);
        let mut sources = Vec::new();
        for source in sig.result_sources(None) {
            let param = &sig.params[source.param].1;
            if let Type::Struct(owner) = param.behind_pointers()
                && let Some(def) = self.registry.structs.get(owner)
            {
                let fields = def.fields.iter().filter(|(_, of, _)| self.contains_borrow(of) && lends(of));
                sources.extend(fields.map(|(name, ..)| FromSource { param: source.param, fields: vec![name.clone()] }));
            }
            if lends(param) {
                sources.push(source);
            }
        }
        if sources.len() < 2 {
            return;
        }
        let mut with_from = sig.clone();
        let mut from = Vec::new();
        for source in sources {
            let name = sig.source_name(source.param, &source.fields);
            with_from.return_from = Some(vec![source]);
            from.push((name, self.result_borrows(&with_from, Gives::Result, infos, span).borrows));
        }
        let name = sig.name.rsplit(['.', ':']).next().unwrap_or(&sig.name).to_string();
        self.choices.insert(span, Choices { name, ty: ty.clone(), from });
    }

    /// Records what a call may have stored through one of its `&mut` arguments: borrows from the
    /// parameters named in its `from`, and borrows moved between the argument's own targets.
    pub(super) fn record_call_stores(
        &mut self,
        sig: &FnSig,
        param: usize,
        infos: &[ExprInfo],
        spans: &[Span],
        span: Span,
    ) {
        let stores = self.stores_in(&sig.params[param].1);
        if !stores.iter().any(|u| self.contains_borrow(u)) {
            return;
        }
        let keeps_views = self.can_keep_views(sig, param).then_some(span);
        let mut targets = self.reachable_mut_targets(&infos[param]);
        self.can_be_moved_in(&targets, keeps_views);
        let only_moves = self.only_moves(sig, param);
        if only_moves {
            // The new value goes into the place itself, and not behind the pointers that are kept there.
            let place = moved_type(sig, param);
            targets.retain(|t| self.types_at_borrow(t).iter().any(|ty| self.registry.holds_inline(ty, place)));
        }
        if !only_moves && !self.has_only_own_pointers(&sig.params[param].1, &infos[param], &targets) {
            self.share_borrows_between(&sig.name, &sig.params[param].1, &infos[param], &targets, keeps_views, spans[param]);
        }

        let limits = targets.iter().map(|t| self.write_limit(t.target));
        let max_depth = limits.fold(infos[param].write_depth, usize::min);
        for source in &sig.store_sources(param) {
            let info = &infos[source.param];
            let from = spans[source.param];
            let mut through = self.source(sig, Gives::Stored(param), source, info);
            for u in stores.iter() {
                let found = self.borrows_through(u, &through, &[], span);
                let Some((depth, borrows)) = found else {
                    continue;
                };
                let by_limit = self.is_store_by_limit(u, &sig.params[source.param].1);
                if by_limit {
                    self.findings.lent_by_limits.extend([span, from].into_iter().filter(|at| *at != Span::default()));
                }
                if depth > max_depth {
                    let target = targets.first().map(|t| t.target);
                    let target = target.or_else(|| infos[param].place.as_ref().and_then(|p| p.root));
                    let label = target.map_or("parameter", |id| self.vars[id].name.as_str());
                    let call = sig.name.trim_start_matches(':');
                    let message = format!("`{call}` may store a shorter-lived borrow into `{label}`");
                    let code = if by_limit { STORE_BY_LIMIT } else { "short-lived-store" };
                    let found = Diagnostic::error(message, from).with_code(code);
                    let found = self.explain_short_life(found, target, max_depth, info);
                    self.report(found);
                }
                if max_depth == 0 {
                    self.keep_borrows_for_caller(&borrows);
                }
            }
            for t in &targets {
                for ty in self.types_at_borrow(t).iter() {
                    let found = self.borrows_through(ty, &through, &[], span);
                    if let Some((depth, borrows)) = found {
                        let holders = std::slice::from_ref(ty);
                        let before = self.vars[t.target].known_pointers();
                        // The target keeps the depth it may have. After a borrow that lives shorter than the target,
                        // the error above was mostly given. Not if the signature allows more than the target can hold:
                        // `xs: &mut [&u64] from t` with `t: &Thing` can only get the `&u64` of a `Thing`, and that
                        // lives longer than the `Thing`. Then the store is safe (tests/programs/values_run.txt).
                        self.store_borrows_in(t, holders, depth.min(max_depth), &borrows, true, from);
                        // Most stores in a loop add nothing new after its first rounds.
                        if self.vars[t.target].known_pointers() != before {
                            through.forget(t.target);
                        }
                    }
                }
            }
        }
    }

    /// True if a function could keep a `&` to data that only a `&mut` in this argument leads to, going by the types. See
    /// `what_can_move`.
    fn can_keep_views(&self, sig: &FnSig, param: usize) -> bool {
        let Type::Ref { mutable: true, inner } = &sig.params[param].1 else { return true };
        // A closure can have a `&mut` from outside, and put it in the place of one here.
        if sig.is_closure {
            return true;
        }
        // A `&mut` of another argument can take the place of one here.
        let gets_mut = |source: &FromSource| source.param != param && self.leads_to_mut(&sig.params[source.param].1);
        !self.keeps_each_mut(inner) || sig.store_sources(param).iter().any(gets_mut)
    }

    /// A call or a `close` can move the pointers in the data at `targets`, but only within that data. It can also make each of
    /// them a pointer to a part of what it points at, as in `at = &at.kids[0]`. So all are `deep` after it: otherwise a name
    /// that comes next would be looked for in the whole data, and `&at.items` would only lock the `items` of the first node.
    /// The types can't rule that out, as in a tree a part has the type of the whole. `keeps_views` is the call, if it could
    /// keep a `&` to everything it got to.
    pub(super) fn can_be_moved_in(&mut self, targets: &[BorrowEntry], keeps_views: Option<Span>) {
        for to in targets {
            if self.stand_in_param(to.target).is_some() {
                // The same for what this function has stored behind its parameter.
                self.vars[to.target].stored.can_be_parts(&to.fields);
                continue;
            }
            let var = &self.vars[to.target];
            let path = to.path_in_target();
            let held_after = |b: &BorrowEntry| {
                // With another type, it can be anywhere, and not only in the part at `path`.
                let held = b.held_in.as_ref().filter(|held| held.ty == var.ty)?;
                if !held.path.starts_with(path) {
                    return Some(Rc::clone(held));
                }
                let left = (path.len()..held.path.len()).find(|&at| self.fits_in_other_field(b, held, at));
                left.map_or_else(|| Some(Rc::clone(held)), |at| HeldIn::new(&var.ty, held.path[..at].to_vec()))
            };
            let after: Vec<_> = var.holds_borrows.iter().map(held_after).collect();
            let before = std::mem::take(&mut self.vars[to.target].holds_borrows);
            for (b, held_in) in before.into_iter().zip(after) {
                push_borrow_unique(&mut self.vars[to.target].holds_borrows, BorrowEntry { held_in, deep: true, ..b });
            }
            // A `&` in another field can now be made out of one that was there, or out of a `&mut` that was taken out.
            let mut borrows = std::mem::take(&mut self.vars[to.target].holds_borrows);
            let ty = &self.vars[to.target].ty;
            match keeps_views {
                Some(call) => self.add_views_after(ty, &mut borrows, call),
                None => self.add_views(ty, &mut borrows),
            }
            self.vars[to.target].holds_borrows = borrows;
        }
    }

    /// Whether a function can put the pointer `b` in another field of the struct that has the field `held.path[at]`.
    fn fits_in_other_field(&self, b: &BorrowEntry, held: &HeldIn, at: usize) -> bool {
        let owners = self.types_at(&held.ty, &held.path[..at]);
        let [owner @ Type::Struct(name)] = &owners[..] else { return true };
        let Some(def) = self.registry.structs.get(name) else { return true };
        // A `&mut` can also become a `&`, or a pointer to a part of its data: a function that takes the whole struct out,
        // with `replace` or out of a list, can use its fields like any others, and store them in the new one.
        let mut others = def.fields.iter().filter(|(name, ..)| *name != held.path[at]);
        others.any(|(name, ..)| self.borrow_or_lock(&self.registry.field_type(owner, name), b).is_some())
    }

    /// The shortest-lived data that may be stored through or in `id`.
    pub(super) fn write_limit(&self, id: VarId) -> usize {
        let var = &self.vars[id];
        if matches!(var.ty, Type::Ref { mutable: true, .. }) {
            var.write_depth
        } else {
            var.declared_depth
        }
    }

    /// Stores `borrows`, kept in a value of one of the types `holders`, in the data at `to`. `is_new`
    /// is false for pointers that a call may only have moved there.
    pub(super) fn store_borrows_in(
        &mut self,
        to: &BorrowEntry,
        holders: &[Type],
        depth: usize,
        borrows: &[BorrowEntry],
        is_new: bool,
        span: Span,
    ) {
        if let Some(id) = self.stored_in_itself(borrows, to, holders) {
            // Only data that is kept apart from the target can be passed separately.
            let apart = |b: &&BorrowEntry| b.target == id && hops(&b.fields) > 0;
            if self.stand_in_param(id).is_some() && borrows.iter().any(|b| apart(&b)) {
                let name = &self.vars[id].name;
                let message = format!("cannot store a borrow of `{name}` into `{name}` itself");
                let help = borrows.iter().filter(apart).find_map(|b| self.held_in_many(b)).map_or_else(
                    || "pass the two parts as separate parameters and list the source with `from`".to_string(),
                    |holder| format!("take the `{holder}` out of `{name}` in the caller, and pass it by value"),
                );
                self.report(Diagnostic::error(message, span).with_code("self-borrow").with_help(help));
            } else {
                self.report_points_into_itself(id, span);
            }
        }
        if let Some(param) = self.stand_in_param(to.target) {
            self.check_store_in_param(param, borrows, span);
            for b in borrows {
                self.remember_store(to, b, is_new);
            }
            return;
        }
        let several = is_new && self.keeps_several_pointers(&self.vars[to.target].ty);
        let var = &mut self.vars[to.target];
        var.value_depth = var.value_depth.max(depth);
        // Only then the whole new value is at `to`, with its own fields.
        let is_there = !to.deep && !to.through && to.new_value.is_none();
        let part = holders.first().filter(|_| is_there && holders.len() == 1).unwrap_or(&Type::Error);
        let put_there = |b: &BorrowEntry| b.kept().put_in(&var.ty, to.path_in_target(), part);
        let kept: Vec<BorrowEntry> = borrows.iter().map(put_there).collect();
        if several {
            combine_borrows(&mut var.holds_borrows, kept);
        } else {
            kept.into_iter().for_each(|b| push_borrow_unique(&mut var.holds_borrows, b));
        }
    }

    /// Remembers that `b` was stored in a parameter's data at `to`.
    pub(super) fn remember_store(&mut self, to: &BorrowEntry, b: &BorrowEntry, is_new: bool) {
        let mut new = b.kept();
        let place = self.vars[to.target].stored.place(&to.fields);
        if is_new {
            place.iter_mut().for_each(|old| mark_two_pointers(old, &mut new));
        }
        push_borrow_unique(place, new);
    }

    /// The field that is this pointer, in a struct of the type `ty`. None if the pointer can be anywhere, or if it is only
    /// a part of the field.
    fn pointer_field<'b>(&self, ty: &Type, b: &'b BorrowEntry) -> Option<&'b [String]> {
        let held = b.held_in.as_ref().filter(|held| held.ty == *ty && !b.leads_to_new())?;
        let types = self.types_at(ty, &held.path);
        matches!(types[..], [Type::Ref { .. }]).then_some(&held.path[..])
    }

    /// What a function can change through each field of its argument, a struct with the pointers `own`. Those without a
    /// known field are together. Empty if no field is known.
    fn targets_by_field<'b>(
        &self,
        ty: &Type,
        info: &ExprInfo,
        own: &'b [BorrowEntry],
    ) -> Vec<(Option<&'b [String]>, Vec<BorrowEntry>)> {
        let mut by_field: Vec<(Option<&[String]>, Vec<BorrowEntry>)> = Vec::new();
        if own.iter().all(|b| self.pointer_field(ty, b).is_none()) {
            return by_field;
        }
        for b in own {
            let field = self.pointer_field(ty, b);
            match by_field.iter_mut().find(|(other, _)| *other == field) {
                Some((_, pointers)) => pointers.push(b.clone()),
                None => by_field.push((field, vec![b.clone()])),
            }
        }
        for (_, pointers) in &mut by_field {
            let borrowed_vars = std::mem::take(pointers);
            *pointers = self.reachable_mut_targets(&ExprInfo { borrowed_vars, ..info.clone() });
        }
        by_field
    }

    /// True for a function that is built in and moves whole values, so it never stores one pointer of a value behind another
    /// one. A value that it doesn't keep closes, and `close` could.
    fn only_moves(&self, sig: &FnSig, param: usize) -> bool {
        matches!(sig.name.as_str(), GET_OR_INSERT | REPLACE)
            && self.registry.closing_of(moved_type(sig, param)) != Closing::Stores
    }

    /// True if the argument is a pointer to a variable, and a call finds no pointers there but the ones in this variable. It
    /// can only move them to other fields, and `can_be_moved_in` has done that.
    fn has_only_own_pointers(&self, param_ty: &Type, info: &ExprInfo, targets: &[BorrowEntry]) -> bool {
        let mut with_pointers = targets.iter().filter(|to| !to.flat);
        let (Some(to), None) = (with_pointers.next(), with_pointers.next()) else { return false };
        let is_variable = self.is_known_pointer(param_ty, info) && self.stand_in_param(to.target).is_none() && !to.through;
        is_variable && self.content_of(to).iter().all(|b| self.content_of(b).is_empty())
    }

    /// Which borrows of `movable` a call can store in data of the types `holders`. `came_in` is the type that the pointer to
    /// that data had, if it is known.
    ///
    /// This has to be true for every mutable entry of a value: either no `&` in there leads to its data (`only_mut`), or each
    /// `&` that goes through that data has a lock of its own next to it, which isn't mutable. `add_views` sees to it where a
    /// value is made (`check_expr_full`), gets another type (`check_type`, a branch) or a name (`define_var`), and where a call
    /// gives, stores or moves it (`borrows_through`, `can_be_moved_in`, and here). A new pointer starts without `only_mut`,
    /// and what lies behind a `&` loses it (`data_behind`). So no `&` loses the way to its data: a lock that isn't mutable
    /// always goes along, and only a mutable one can stay behind. A debug build checks every variable that a call can reach,
    /// in `content_of`.
    ///
    /// A function may not make a `&` out of a `&mut` that its parameter leads to, and keep it there. Its own check refuses that
    /// (`could_point_back`), but it only knows types and short paths. So the caller doesn't count on it. If `keeps_views` is
    /// there, each `&` that has a place in `holders` could lead to everything that the call got to: it gets the data and the
    /// locks on the way (`assumed`). They go along with the `&` like all others. Only the variable itself may still be used
    /// when it holds one to its own data (`live_holder`), as nearly each type with a `&` and a `&mut` could.
    fn what_can_move(
        &self,
        param_ty: &Type,
        movable: &[Reached],
        are_direct: &[bool],
        holders: &[Type],
        came_in: Option<&Type>,
        keeps_views: Option<Span>,
    ) -> Rc<[Moved]> {
        let kept: Vec<_> = holders.iter().map(|holder| self.direct_pointees(holder)).collect();
        let keeps = |wanted: fn(&(bool, Type)) -> bool| kept.iter().any(|pointees| pointees.iter().any(wanted));
        let (keeps_mut, keeps_view) = (keeps(|(mutable, _)| *mutable), keeps(|(mutable, to)| !mutable || *to == Type::Unknown));
        let can_store_with = |from: &Type| holders.iter().any(|holder| self.can_store_from(from, holder));
        let can_store = can_store_with(param_ty) && came_in.is_none_or(can_store_with);
        let moved = |(from, (reached, is_direct)): (usize, (&Reached, &bool))| {
            let borrow = &reached.borrow;
            // A lock on the way to the data holds nothing that has to live long enough: that data has a borrow of its own.
            let only_lock = !holders.iter().any(|holder| self.could_hold(holder, borrow));
            // A `&` that the check of the function should have refused.
            let assumed = || {
                let is_known_here = self.stand_in_param(borrow.target).is_none();
                let call = keeps_views.filter(|_| is_known_here && can_store && keeps_view)?;
                let entry = self.borrow_or_lock_in(holders, borrow)?;
                let entry = BorrowEntry { mutable: false, several: false, only_mut: false, assumed: Some(call), ..entry };
                Some(Moved { from, entry, is_new: false, only_lock, is_view: true, points_back: OnceCell::new() })
            };
            // A function can't keep a view of data that its parameter can still change. So a `&mut` behind the parameter
            // can only end up where a `&mut` fits.
            if reached.is_new && !is_direct && !reached.is_view && !keeps_mut {
                return assumed();
            }
            let is_new = reached.is_new && can_store && (borrow.mutable || keeps_view);
            // The same for a lock on the way there. But `mutable` alone doesn't say that a `&mut` is kept: the result of a
            // call that got a `&mut` and gave a `&` back is mutable too. What goes through that `&` only has to keep the
            // way as it is.
            let may_go_through = *is_direct || !borrow.mutable || keeps_mut;
            if only_lock && is_new && !may_go_through && !reached.has_view {
                return assumed();
            }
            let entry = if only_lock {
                let mut locks = holders.iter().filter_map(|holder| self.borrow_or_lock(holder, borrow));
                let lock = locks.next().filter(|_| is_new)?;
                BorrowEntry { mutable: lock.mutable && may_go_through, ..lock }
            } else {
                borrow.clone()
            };
            Some(Moved { from, entry, is_new, only_lock, is_view: false, points_back: OnceCell::new() })
        };
        let mut all: Vec<Moved> = Vec::new();
        for mut moved in movable.iter().zip(are_direct).enumerate().filter_map(moved) {
            let entry = &mut moved.entry;
            // It can also be a pointer to a part of the same data (`can_be_moved_in`).
            entry.deep = true;
            // What the function gets by value, and not behind a pointer, can still become a `&` there.
            entry.only_mut &= !are_direct[moved.from];
            let assumed = keeps_views.filter(|_| entry.only_mut);
            let has_none = entry.only_mut && (assumed.is_none());
            match self.view_kept_in(holders, entry).filter(|_| entry.mutable && !has_none) {
                Some(View::Through) => {
                    let entry = BorrowEntry { assumed, ..entry.view() };
                    all.push(Moved { entry, only_lock: true, is_view: true, points_back: OnceCell::new(), ..moved });
                }
                Some(View::None) => entry.only_mut = true,
                Some(View::ToData) | None => {}
            }
            all.push(moved);
        }
        all.into()
    }

    /// One argument can hold several pointers, like `Reader(text: &s, words: &mut xs)`. The function
    /// can then store any of them, and anything behind them, through each `&mut` it can reach.
    pub(super) fn share_borrows_between(
        &mut self,
        function: &str,
        param_ty: &Type,
        info: &ExprInfo,
        targets: &[BorrowEntry],
        keeps_views: Option<Span>,
        span: Span,
    ) {
        let own = self.argument_data(param_ty, &[], info);
        let mut movable = self.data_behind(param_ty, &own);
        // A function can't store a pointer to its parameter's own data in that parameter. So data
        // that is only reached through this one pointer can't end up inside itself.
        let direct = if self.is_known_pointer(param_ty, info) { Vec::new() } else { own };
        let depth = info.value_depth;
        for b in &direct {
            let mut borrow = b.clone();
            for behind in movable.iter_mut().filter(|r| r.kept_by.is_some()) {
                mark_two_pointers(&mut behind.borrow, &mut borrow);
            }
            movable.push(Reached { borrow, kept_by: None, is_mut: false, is_view: true, has_view: true, depth, is_new: true });
        }
        let is_direct = |b: &BorrowEntry| direct.iter().any(|own| same_borrow_entry(own, b));
        let are_direct: Vec<bool> = movable.iter().map(|r| is_direct(&r.borrow)).collect();
        // The function was checked with a path for each pointer in its parameter. If two of those
        // pointers have the same path here, that check couldn't see that they belong together.
        let passed_on = info.place.as_ref().is_some_and(|p| {
            p.kind == PlaceKind::DirectVar && p.root.is_some_and(|r| self.stand_in_of(r).is_some())
        });
        let told_apart = passed_on || self.registry.pointer_fields(param_ty) <= 1;
        let has_several = self.keeps_several_pointers(param_ty);
        let by_field = self.targets_by_field(param_ty, info, &direct);
        // Many targets have the same types, for example the fields of a large struct.
        let mut known: Vec<Storable> = Vec::new();
        // Nothing is stored at a lock itself. The data behind it is in `targets` too. And with `b: &mut [int]` from a
        // `&mut &mut [int]`, the function gets to the numbers, but not to the pointer on the way there.
        for to in targets.iter().filter(|to| !to.through) {
            if !self.can_store_at(param_ty, to) {
                continue;
            }
            // The same goes for a pointer in a field of a struct, if the function can only change `to` through that field:
            // storing `&items.parser.text` in `items.parser` is refused. Two fields can lead to each other's data.
            let is_part = |t: &BorrowEntry| t.target == to.target && paths_overlap(&t.fields, &to.fields);
            let mut ways = by_field.iter().filter(|(_, reached)| reached.iter().any(is_part));
            let only_way = ways.next().filter(|_| ways.next().is_none()).and_then(|(field, _)| *field);
            let holders = self.types_at_borrow(to);
            let limit = self.write_limit(to.target);
            let same = known.iter().find(|other| other.holders == holders && other.came_in == to.came_in);
            let moved = same.map(|other| Rc::clone(&other.moved)).unwrap_or_else(|| {
                let moved = self.what_can_move(param_ty, &movable, &are_direct, &holders, to.came_in.as_deref(), keeps_views);
                known.push(Storable {
                    holders: holders.clone(),
                    came_in: to.came_in.clone(),
                    moved: Rc::clone(&moved),
                });
                moved
            });
            // The same data can have several entries, such as for a list that the value was in before a call moved it.
            // One that the function gets to is enough.
            let mut ways_to_it = movable.iter().filter(|r| same_but_for_deep(&r.borrow, to)).peekable();
            let to_is_led = ways_to_it.peek().is_none() || ways_to_it.any(|r| r.is_new);
            for Moved { from, entry: b, is_new, only_lock, is_view, points_back } in moved.iter() {
                let (Reached { borrow, depth, .. }, is_direct) = (&movable[*from], are_direct[*from]);
                if is_direct && only_way.is_some() && self.pointer_field(param_ty, borrow) == only_way {
                    continue;
                }
                let (is_new, only_lock) = (*is_new, *only_lock);
                let depth = if only_lock { 0 } else { *depth };
                // A value that closes by itself has no call to point at.
                let span = if self.closing_now.is_some() { b.span } else { span };
                if b.target == to.target {
                    if b.assumed.is_some() && self.stand_in_param(b.target).is_none() {
                        push_borrow_unique(&mut self.vars[to.target].holds_borrows, b.kept());
                        continue;
                    }
                    // Two separate parts of one variable look unrelated in the function itself. A pointer
                    // into an item and one that goes through the item have the same path here.
                    let two_ways = || {
                        has_several
                            && borrow.is_way_to_other_data() != to.is_way_to_other_data()
                            && holders.iter().any(|holder| self.registry.can_store_own(param_ty, holder))
                    };
                    let is_mutable = b.mutable || *is_view;
                    let several = b.several || to.several || is_mutable != to.mutable || two_ways();
                    if self.stand_in_param(b.target).is_none() {
                        let led = is_new && to_is_led;
                        if !paths_overlap(&b.fields, &to.fields) || led && (several || b.fields != to.fields) {
                            self.report_points_into_itself(b.target, span);
                        }
                    } else if is_new {
                        let points_back = points_back.get_or_init(|| self.could_point_back(b, &holders, true));
                        if !points_back || self.are_apart(b, to) {
                            self.remember_store(to, b, false);
                        } else if !told_apart && self.own_pointer(b).is_none()
                            || several && !passed_on
                            || b.fields != to.fields
                        {
                            self.report_points_into_itself(b.target, span);
                        }
                    }
                    continue;
                }
                // One pointer that is stored where it shouldn't be makes many more look wrong when
                // things close.
                let is_known = self.closing_now.is_some()
                    && !self.diagnostics.is_empty()
                    && self.vars[to.target].value_depth > limit;
                if depth > limit && !is_known {
                    let call = match &self.closing_now {
                        Some(value) => format!("closing {value}"),
                        None => format!("`{}`", function.trim_start_matches(':')),
                    };
                    let (source, target) = (&self.vars[b.target], &self.vars[to.target]);
                    let (from, into) = (&source.name, &target.name);
                    let message = format!("{call} may store a borrow of `{from}` in `{into}`, which outlives `{from}`");
                    let found = Diagnostic::error(message, span)
                        .with_code("short-lived-store")
                        .with_label(target.decl_span, format!("`{into}` outlives `{from}`"))
                        .with_label(source.decl_span, format!("dropped before `{into}`"))
                        .with_primary_label(format!("borrow of `{from}` stored in `{into}`"))
                        .with_some_help(self.how_to_store(&info.ty, Some(into.as_str())));
                    self.report(found);
                }
                let var = &self.vars[to.target];
                let is_there = |e: &BorrowEntry| {
                    e.target == b.target
                        && paths_overlap(e.path_in(&var.ty), to.path_in_target())
                        && same_but_for_deep(&e.kept(), b)
                };
                // It is there already, and `can_be_moved_in` has worked out in which field it can be now.
                if self.stand_in_param(to.target).is_none() && var.holds_borrows.iter().any(is_there) {
                    continue;
                }
                let stored = std::slice::from_ref(b);
                self.store_borrows_in(to, &holders, depth, stored, false, span);
                if limit == 0 && (!only_lock || self.stand_in_param(to.target).is_some()) {
                    self.keep_borrows_for_caller(stored);
                }
            }
        }
    }

    /// The borrows of a value that becomes the field `field` of a new value of the type `made`.
    fn pointers_of_field(&self, info: ExprInfo, made: &Type, field: &str) -> Vec<BorrowEntry> {
        let (part, path) = (info.ty.clone(), [field.to_string()]);
        self.pointers_in(info).into_iter().map(|b| b.put_in(made, &path, &part)).collect()
    }

    /// The borrows of a value that is put in a variable or in another value. If it is one pointer, each
    /// of them stands for one pointer, whatever the value was taken from.
    pub(super) fn pointers_in(&self, info: ExprInfo) -> Vec<BorrowEntry> {
        let is_one = self.is_known_pointer(&info.ty, &info);
        let mut borrows = info.borrowed_vars;
        borrows.iter_mut().for_each(|b| b.several &= !is_one);
        borrows
    }

    /// All data a call can change through the `&mut` pointers held by one argument.
    pub(super) fn reachable_mut_targets(&self, info: &ExprInfo) -> Vec<BorrowEntry> {
        let changes = |b: &BorrowEntry| b.mutable && !b.from_mut_reborrow;
        let mut targets: Vec<BorrowEntry> = Vec::new();
        let mut waiting: Vec<BorrowEntry> = info.borrowed_vars.clone();
        waiting.retain(changes);
        while let Some(b) = waiting.pop() {
            if let Some(t) = targets.iter_mut().find(|t| same_borrow_entry(t, &b)) {
                t.add_pointers(&b);
                continue;
            }
            waiting.extend(self.content_of(&b).into_iter().filter(changes));
            targets.push(b);
        }
        targets
    }

    pub(super) fn check_struct_ctor(&mut self, name: &str, args: &'a [CallArg], span: Span) -> ExprInfo {
        if self.registry.stand_ins.contains(name) {
            self.check_args(args);
            let ty = Type::Struct(name.to_string());
            if self.is_open(&ty) {
                // `T(x: 0)`: only the actual type says which fields there are.
                return ExprInfo::primitive(ty);
            }
            let message = format!("a `{}` can't be made here", short(name));
            let found = Diagnostic::error(message, span)
                .with_code("cannot-construct")
                .with_note("its limits don't say which fields it has");
            self.report(found);
            return ExprInfo::error();
        }
        let registry = self.registry;
        let def = &registry.structs[name];
        let user = &self.fn_name;
        let is_private = |field: &str| !is_put_in(span) && self.registry.is_private(user, name, field, false);
        if let Some((field, _, place)) = def.fields.iter().find(|(field, _, _)| is_private(field)) {
            let maker = |f: &'a FnSig| {
                let member = f.name.strip_prefix(name)?.strip_prefix('.')?;
                let makes_it = !f.has_self && f.return_type == Type::Struct(name.to_string());
                (makes_it && !self.registry.is_private(user, name, member, true)).then_some(member)
            };
            // The others, such as `Response.error`, are often for special values.
            let maker = self.registry.functions.values().filter_map(maker).min_by_key(|member| (*member != "new", *member));
            let message = format!("cannot construct `{name}` here because field `{field}` is private");
            let found = Diagnostic::error(message, span)
                .with_code("private-field-in-constructor")
                .with_label(*place, "private field defined here")
                .with_some_help(maker.map(|maker| format!("use `{name}.{maker}(...)` instead")));
            self.report(found);
        }
        if self.leaves_out_fields(name, args, span) {
            return ExprInfo::error();
        }
        let (rest, args) = match args.split_last() {
            Some((last, before)) if last.is_rest() => (Some(last.span), before),
            _ => (None, args),
        };
        if !self.check_c_values(name, args, rest, span) {
            self.check_args(args);
            return ExprInfo::error();
        }
        let is_union = self.registry.is_c_union(name);
        // Without names, the values are for all fields in their order.
        let all_named = args.iter().all(|a| a.name.is_some()) || rest.is_some();
        let all_positional = args.iter().all(|a| a.name.is_none()) && rest.is_none();

        if !args.is_empty() && !all_named && !all_positional {
            self.mistake(
                "argument-form",
                format!("cannot mix positional and named arguments when constructing `{name}`"),
                span,
            );
            return ExprInfo::error();
        }

        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let made = Type::Struct(name.to_string());
        let lock_start = self.held();

        if all_positional {
            let is_short = args.len() < def.fields.len() && self.has_defaults(name);
            if args.len() != def.fields.len() && !is_short {
                let message = format!("`{name}` has {}, found {}", count(def.fields.len(), "field"), args.len());
                self.report(Diagnostic::error(message, span).with_code("field-count"));
                return ExprInfo::error();
            }
            let leaves_out = is_short || args.iter().any(|arg| is_put_in(arg.value.span));
            let before = self.diagnostics.len();
            for (at, (arg, (fname, fty, _))) in args.iter().zip(&def.fields).enumerate() {
                let mut info = self.check_expr(&arg.value, Some(fty));
                self.needs_value(&mut info, &arg.value);
                let errors = self.diagnostics.len();
                // After a mistake, `info` has no type any more.
                let given = leaves_out.then(|| info.ty.clone());
                self.check_value_type(fty, &mut info, &arg.value);
                if let Some(given) = given.filter(|_| self.diagnostics.len() > errors) {
                    self.or_with_fields(&def.fields, args, at, &given);
                }
                self.consume_value(&info, arg.value.span);
                self.hold_argument(&info);
                max_depth = max_depth.max(info.value_depth);
                min_write_depth = min_write_depth.min(info.write_depth);
                combine_borrows(&mut borrows, self.pointers_of_field(info, &made, fname));
            }
            if is_short {
                if let Some(found) = self.needs_fields(name, args, span).filter(|_| self.diagnostics.len() == before) {
                    self.report(found.with_code("field-count"));
                }
                return ExprInfo::error();
            }
        } else {
            let mut provided: HashMap<&str, Span> = HashMap::new();
            for arg in args {
                let fname = &arg.name.as_ref().unwrap().name;
                if let Some(first) = provided.insert(fname, arg.span) {
                    let found = Diagnostic::error(format!("`{fname}` gets a value twice in this `{name}`"), arg.span)
                        .with_code("duplicate")
                        .with_label(first, "first listed here");
                    self.report(found);
                    continue;
                }
                if let Some((_, fty, _)) = def.fields.iter().find(|(n, _, _)| n == fname) {
                    let mut info = self.check_expr(&arg.value, Some(fty));
                    self.needs_value(&mut info, &arg.value);
                    self.check_value_type(fty, &mut info, &arg.value);
                    self.consume_value(&info, arg.value.span);
                    self.hold_argument(&info);
                    max_depth = max_depth.max(info.value_depth);
                    min_write_depth = min_write_depth.min(info.write_depth);
                    combine_borrows(&mut borrows, self.pointers_of_field(info, &made, fname));
                    if is_union {
                        let path = vec![UnionStep::Field(fname.clone())];
                        let change = UnionChange { union: name.to_string(), path, span: arg.span };
                        self.findings.union_changes.push(change);
                    }
                } else {
                    let found = Diagnostic::error(format!("`{name}` has no field `{fname}`"), arg.span)
                        .with_code("no-such-member");
                    self.report(or_similar(found, fname, self.known_fields(name), "defined here"));
                    let _ = self.check_expr(&arg.value, None);
                }
            }
            if rest.is_none()
                && !is_union
                && let Some(found) = self.needs_fields(name, args, span)
            {
                self.report(found.with_code("missing-field"));
            }
        }

        self.unlock_to(lock_start);

        ExprInfo {
            ty: Type::Struct(name.to_string()),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    pub(super) fn check_enum_ctor(
        &mut self,
        ename: &str,
        variant: &Ident,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let registry = self.registry;
        let edef = &registry.enums[ename];
        let Some(vdef) = edef.variants.iter().find(|v| v.name == variant.name) else {
            let found = self.no_variant(ename, &variant.name, variant.span);
            self.report(found);
            return ExprInfo::error();
        };

        if args.len() != vdef.fields.len() {
            let takes = count(vdef.fields.len(), "argument");
            let message = format!("`{ename}.{}` takes {takes}, found {}", variant.name, args.len());
            self.report(Diagnostic::error(message, span).with_code("argument-count"));
            return ExprInfo::error();
        }

        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.held();

        for (arg, (fname, fty, _)) in args.iter().zip(&vdef.fields) {
            if let Some(n) = &arg.name
                && fname.as_deref() != Some(n.name.as_str())
            {
                self.mistake(
                    "argument-form",
                    format!("argument name `{}` does not match variant field", n.name),
                    n.span,
                );
            }
            let mut info = self.check_expr(&arg.value, Some(fty));
            self.needs_value(&mut info, &arg.value);
            self.check_value_type(fty, &mut info, &arg.value);
            self.consume_value(&info, arg.value.span);
            self.hold_argument(&info);
            max_depth = max_depth.max(info.value_depth);
            min_write_depth = min_write_depth.min(info.write_depth);
            combine_borrows(&mut borrows, self.pointers_in(info));
        }

        self.unlock_to(lock_start);

        ExprInfo {
            ty: Type::Enum(ename.to_string()),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    /// What to lock when following the `&mut` kept at `place`: the data it is kept in, and
    /// everything `place` itself went through.
    pub(super) fn pointers_passed(&self, place: &PlaceInfo, span: Span) -> Vec<BorrowEntry> {
        let mut out = place.passed.clone();
        if !place.through_ref {
            return out;
        }
        for b in &place.ref_targets {
            // A parameter's data is locked through the parameter itself.
            if self.stand_in_param(b.target).is_some() {
                continue;
            }
            let kept_in = if b.from_mut_reborrow {
                b.clone()
            } else {
                let (path, deep) = place.after_pointer();
                self.sub_borrow(b, path, deep, true, true, span)
            };
            push_borrow_unique(&mut out, BorrowEntry { only_mut: false, ..kept_in.lock_only() });
        }
        out
    }

    /// Dereferences `obj` once (assuming `obj.ty` is `Type::Ref { mutable, .. }`).
    /// Returns `(new_place, ref_targets, new_value_depth, new_write_depth)`.
    pub(super) fn deref_once_place(
        &mut self,
        obj: &ExprInfo,
        mutable: bool,
        span: Span,
    ) -> (PlaceInfo, Vec<BorrowEntry>, usize, usize) {
        let prev_place = obj.place.as_ref();
        let through_imm = prev_place.is_some_and(|p| p.through_immutable_ref) || !mutable;
        let prev_key_borrows = prev_place
            .map(|p| p.key_borrows.clone())
            .unwrap_or_default();

        // Direct variable of `Type::Ref`: `*q` or `q.a` where `q: &T` / `&mut T`.
        if let Some(prev) = prev_place
            && prev.kind == PlaceKind::DirectVar
            && !prev.through_ref
            && let Some(r) = prev.root
        {
            let ref_targets = for_new_pointers(obj.borrowed_vars.clone());
            let place = PlaceInfo {
                root: Some(r),
                kind: PlaceKind::ThroughDeref,
                fields: Vec::new(),
                deep: false,
                behind: None,
                through_ref: true,
                deref_of_mut_var: mutable,
                deref_of_imm_var: !mutable,
                ref_targets: ref_targets.clone(),
                passed: Vec::new(),
                mutable: mutable && !through_imm,
                is_const: false,
                through_immutable_ref: through_imm,
                place_depth: obj.value_depth,
                write_depth: obj.write_depth,
                key_borrows: prev_key_borrows,
                closer: None,
                unions: None,
            };
            return (place, ref_targets, obj.value_depth, obj.write_depth);
        }

        // Indirect dereference (`w.r.a`, `xs[0].a`, `(*pp).a`, `get_pair(&mut p).a`):
        if let Some(prev) = prev_place {
            self.check_place_not_locked(prev, false, "use", span);
        }
        let (ref_targets, val_depth, write_depth) = if let Some(prev) = prev_place {
            if prev.through_ref {
                if !self.knows_inside(prev) {
                    (obj.borrowed_vars.clone(), obj.value_depth, obj.write_depth)
                } else {
                    let (mut cb, cd, cw) =
                        self.collect_content_borrows(&prev.ref_targets, Some(prev), prev.place_depth, true);
                    let wd = if prev.ref_targets.is_empty() {
                        prev.write_depth
                    } else {
                        cw
                    };
                    if cb.is_empty() && prev.ref_targets.is_empty() && !obj.borrowed_vars.is_empty()
                    {
                        cb = obj.borrowed_vars.clone();
                    }
                    (cb, cd, wd)
                }
            } else {
                // Ref stored inside a non-ref container (`w.r` or `xs[0]`). Entries for other pointers in `w` can
                // be narrowed too: this pointer doesn't lead there.
                let targets = obj
                    .borrowed_vars
                    .iter()
                    .map(BorrowEntry::kept)
                    .collect();
                (targets, obj.value_depth, obj.write_depth)
            }
        } else {
            (obj.borrowed_vars.clone(), obj.value_depth, obj.write_depth)
        };

        let ref_targets = for_new_pointers(ref_targets);
        let passed = match prev_place {
            Some(prev) if mutable => self.pointers_passed(prev, span),
            _ => Vec::new(),
        };
        let place = PlaceInfo {
            root: prev_place.and_then(|p| p.root),
            kind: PlaceKind::ThroughDeref,
            fields: prev_place.map(|p| p.fields.clone()).unwrap_or_default(),
            deep: true,
            behind: Some((Vec::new(), false)),
            through_ref: true,
            deref_of_mut_var: false,
            deref_of_imm_var: false,
            ref_targets: ref_targets.clone(),
            passed,
            mutable: mutable && !through_imm,
            is_const: false,
            through_immutable_ref: through_imm,
            place_depth: val_depth,
            write_depth,
            key_borrows: prev_key_borrows,
            closer: None,
            unions: None,
        };
        (place, ref_targets, val_depth, write_depth)
    }

    pub(super) fn auto_deref_place(&mut self, obj: &ExprInfo, span: Span) -> (Type, Option<PlaceInfo>) {
        let behind = self.behind_pointers(obj, span);
        (behind.ty, behind.place)
    }

    /// The value behind every pointer around `obj`, as if `*` was written for each of them.
    pub(super) fn behind_pointers(&mut self, obj: &ExprInfo, span: Span) -> ExprInfo {
        let mut cur_info = obj.clone();
        while let Type::Ref { mutable, inner } = cur_info.ty.clone() {
            let (place, ref_targets, val_depth, write_depth) =
                self.deref_once_place(&cur_info, mutable, span);
            cur_info = ExprInfo {
                ty: *inner,
                value_depth: val_depth,
                write_depth,
                borrowed_vars: ref_targets,
                place: Some(place),
                ..ExprInfo::error()
            };
        }
        cur_info
    }

    /// Computes borrow depth and borrows when taking a view/borrow from a method receiver `recv`
    /// (distinguishing already-borrowed `StrView` from owned/referenced `Str`/`List`/`Array`/`Map` and temporaries).
    pub(super) fn receiver_borrow_info(
        &self,
        recv: &ExprInfo,
        deref_place: &Option<PlaceInfo>,
        result_flat: bool,
        span: Span,
    ) -> (usize, Vec<BorrowEntry>) {
        // Already a `&str` view (direct var, field, deref, or temp): inherits pointee depth and
        // underlying borrows without locking the local view variable itself (so `v = v.trim()` works!).
        if recv.ty == Type::StrView {
            let mut val = recv.clone();
            self.materialize_place_value(&mut val);
            let mut borrows = Vec::new();
            for b in val.borrowed_vars {
                let mut e = b;
                e.deep = true;
                e.span = span;
                push_borrow_unique(&mut borrows, e);
            }
            return (val.value_depth, borrows);
        }

        if let Some(p) = deref_place {
            let mut borrows = self.derive_place_borrows(p, false, result_flat, true, span);
            if !p.through_ref && p.root.is_none() {
                for b in self.to_new_value(recv, false, span) {
                    push_borrow_unique(&mut borrows, b);
                }
            }
            let depth = if result_flat {
                p.place_depth
            } else {
                p.place_depth.max(self.place_content_depth(p, recv))
            };
            (depth, borrows)
        } else {
            // Temporary owned `str` / `[T]` / `[T; N]` / `[K: V]`:
            (self.block_depth + 1, self.to_new_value(recv, true, span))
        }
    }

    /// `fixed[1..9]` of a `[T; 3]` can never work.
    /// Checks one end of `xs[a..b]`. With `with_last`, as in `xs[a..=b]`, there has to be an item `b`.
    pub(super) fn check_const_range_end(&mut self, end: &Expr, with_last: bool, len: usize) {
        if let ExprKind::Literal(Literal::Int { value, .. }) = end.kind
            && (value > len as u128 || with_last && value == len as u128)
        {
            self.mistake("out-of-range", format!("{value} is past the end of a fixed array of length {len}"), end.span);
        }
    }

    pub(super) fn check_const_array_index(&mut self, index: &Expr, len: usize) {
        self.check_const_array_part(index, 1, len);
    }

    /// Checks a known place of `bytes` items in an array with `len` items.
    pub(super) fn check_const_array_part(&mut self, index: &Expr, bytes: usize, len: usize) {
        let (at, is_negative) = match &index.kind {
            ExprKind::Literal(Literal::Int { value, .. }) => (*value, false),
            ExprKind::Unary { op: UnaryOp::Neg, expr } => match &expr.kind {
                ExprKind::Literal(Literal::Int { value, .. }) => (*value, *value > 0 || len == 0),
                _ => return,
            },
            ExprKind::Ident(name) if self.lookup_var(name).is_none() => match self.registry.consts.get(name).map(|c| &c.value) {
                Some(crate::types::ConstVal::Int(at, is_negative, _)) => (*at, *is_negative),
                _ => return,
            },
            _ => return,
        };
        let message = if is_negative {
            format!("negative array index -{at} is out of bounds for fixed array of length {len}")
        } else if at >= len as u128 {
            format!("array index {at} is out of bounds for fixed array of length {len}")
        } else if bytes as u128 > len as u128 - at {
            format!("the {bytes} bytes at {at} go past the end of an array of length {len}")
        } else {
            return;
        };
        self.mistake("out-of-range", message, index.span);
    }

    pub(super) fn check_method_call(
        &mut self,
        callee: &'a Expr,
        (object, method): (&'a Expr, &Ident),
        types: Option<Vec<TypeExpr>>,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        self.path_goes_on = true;
        let mut recv = self.check_place_no_lock(object);
        self.needs_value(&mut recv, object);
        if recv.ty.is_error() {
            return ExprInfo::error();
        }
        if let Some(owner) = TypeRegistry::named(&recv.ty)
            && !self.registry.by_limit.contains_key(&method.span)
            && self.is_only_a_field(owner, &method.name)
            && let Some((_, ty, _)) = self.registry.structs[owner].fields.iter().find(|(n, _, _)| *n == method.name)
            && (ty.as_fn().is_some() || matches!(ty, Type::Optional(inner) if inner.as_fn().is_some()))
        {
            self.note_use(owner, method, Used::Field);
            let mut value = self.field_of(recv, object, method);
            self.check_parts_available(&value, callee.span);
            self.read_place(&mut value, callee.span);
            return self.check_value_call(callee, &value, args, span);
        }
        self.check_parts_available(&recv, object.span);
        // Before the functions of the type: with `T` as a `&User`, this compares two pointers, and not two users.
        if types.is_none()
            && let Some(result) = self.check_equals_by_limit(object, &recv, args, span, method)
        {
            return result;
        }
        let by_trait = match self.method_by_trait(&recv.ty, method) {
            Ok(found) => found,
            Err(problem) => {
                problem.into_iter().for_each(|found| self.report(*found));
                self.check_args(args);
                return ExprInfo::error();
            }
        };
        if method.name == STRING
            && by_trait.is_none()
            && types.is_none()
            && let Some(text) = self.check_string(object, &recv, args, span, method)
        {
            return text;
        }
        if let Some(owner) = TypeRegistry::owner_name(&recv.ty) {
            self.use_function(owner, method, &by_trait);
        }
        let written = &method.name;
        let method = match &by_trait {
            Some(found) => &found.name,
            None => method,
        };
        if by_trait.is_none()
            && let Some(owner) = TypeRegistry::named(&recv.ty)
            && let Some(problem) = self.private_function(owner, method)
        {
            self.report(problem);
        }

        if let Some(owner) = TypeRegistry::owner_name(&recv.ty)
            && let Some(template) = self.method_template(owner, &method.name)
        {
            let owner = owner.to_string();
            if !self.templates.functions[&template].decl.has_self {
                let name = &method.name;
                self.report(self.not_on_a_value(name, &owner, method.span));
                self.check_args(args);
                return ExprInfo::error();
            }
            if generics::RUNS_ONCE.contains(&&template[..])
                && let Some(ExprKind::Closure(closure)) = args.last().map(|arg| &arg.value.kind)
            {
                self.runs_once.insert(closure.body.span);
            }
            let sig =
                self.function_version(&template, Some(&owner), types.as_deref(), true, args, expected, method, span);
            let Some(sig) = sig else {
                return ExprInfo::error();
            };
            return self.check_user_fn_call(&sig, Some((object, recv)), args, span);
        }
        if types.is_some() {
            self.report(Diagnostic::error(not_generic(written), method.span).with_code("not-generic-method"));
            self.check_args(args);
            return ExprInfo::error();
        }

        let registry = self.registry;
        if let Some(sig) = registry.method(&recv.ty, &method.name) {
            if sig.has_self {
                return self.check_user_fn_call(sig, Some((object, recv)), args, span);
            }
            let owner = sig.name.rsplit_once('.').map_or("", |(owner, _)| owner);
            self.report(self.not_on_a_value(&method.name, owner, method.span));
            return ExprInfo::error();
        }

        // Optional methods: `.take()`, `.is_some()`, `.is_none()`, `.copy()`.
        if matches!(method.name.as_str(), "take" | "is_some" | "is_none")
            && matches!(recv.ty.behind_pointers(), Type::Optional(_))
        {
            recv = self.behind_pointers(&recv, object.span);
        }
        if let Type::Optional(inner) = &recv.ty {
            match method.name.as_str() {
                "take" => {
                    if !args.is_empty() {
                        self.mistake("argument-form", "`.take()` takes no arguments", span);
                    }
                    let mut val = recv.clone();
                    self.materialize_place_value(&mut val);
                    let mut moved_borrows = val.borrowed_vars;
                    if let Some(place) = &recv.place {
                        if !place.mutable && !place.is_temporary() {
                            let is_variable = place.root.is_some() && !place.through_immutable_ref;
                            let found = if is_variable {
                                self.cannot_change(Change::Call("take"), Some(place), object.span)
                            } else {
                                Diagnostic::error("`.take()` requires a mutable variable or `&mut` borrow", object.span)
                            };
                            self.report(found.with_code("take-from-fixed"));
                        }
                        self.check_place_not_locked(place, true, "take from", span);
                        if place.kind == PlaceKind::DirectVar
                            && !place.through_ref
                            && let Some(r) = place.root
                        {
                            moved_borrows = std::mem::take(&mut self.vars[r].holds_borrows);
                        }
                    } else {
                        self.mistake(
                            "take-from-fixed",
                            "`.take()` requires a mutable variable or `&mut` borrow",
                            object.span,
                        );
                    }
                    let (taken_depth, taken_write_depth, moved_borrows) =
                        if self.contains_borrow(inner) {
                            (val.value_depth, val.write_depth, moved_borrows)
                        } else {
                            (0, usize::MAX, Vec::new())
                        };
                    return ExprInfo {
                        ty: Type::Optional(inner.clone()),
                        value_depth: taken_depth,
                        write_depth: taken_write_depth,
                        borrowed_vars: moved_borrows,
                        ..ExprInfo::error()
                    };
                }
                "is_some" | "is_none" => {
                    self.asks_for_none(object);
                    if !args.is_empty() {
                        self.mistake("argument-form", format!("`.{}()` takes no arguments", method.name), span);
                    }
                    if let Some(p) = &recv.place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    return ExprInfo::primitive(Type::Bool);
                }
                "copy" => {}
                _ => {
                    let used = OptionalUse::Method(&method.name);
                    let found = self.optional_used(used, object, &recv.ty, method.span);
                    self.report(found);
                    return ExprInfo::error();
                }
            }
        }

        // Universal `.copy()`
        if method.name == "copy" {
            if !args.is_empty() {
                self.mistake("argument-form", "`.copy()` takes no arguments", span);
            }
            // In generic code, a copy of a `T` is a `T`, also where that is a pointer.
            self.copies_item(&recv.ty, object.span);
            let is_whole = self.findings.open_sites.contains(&object.span);
            let out_ty = if is_whole { recv.ty.clone() } else { recv.ty.copied() };
            let gives_str = is_behind_mut(&recv.ty) && points_to_text(&recv.ty) && expected.is_some_and(|ty| *ty.in_sum() == Type::Str);
            if !gives_str && !self.registry.can_explicit_copy(&out_ty) {
                let found = self.cannot_copy(&out_ty, &recv.ty, span);
                let behind = object.short_text().filter(|_| matches!(&recv.ty, Type::Ref { mutable: true, inner }
                    if self.registry.can_explicit_copy(inner)));
                let help = behind.map(|p| format!("to copy what is behind it, write `(*{p}).copy()`"));
                let found = found.with_some_help(help.or_else(|| self.another_handle(&recv.ty, object)));
                self.report(found);
                return ExprInfo::error();
            }

            if let Some(p) = &recv.place {
                self.check_place_not_locked(p, false, "copy", object.span);
            }
            if gives_str {
                // `copy_text_if_needed` makes a `str` of it.
                return ExprInfo::primitive(Type::StrView);
            }

            if out_ty != recv.ty || matches!(recv.ty, Type::Ref { .. }) && !is_whole {
                let mut from = recv;
                if let Type::Optional(pointer) = &from.ty {
                    let pointer = (**pointer).clone();
                    self.materialize_place_value(&mut from);
                    from = ExprInfo { ty: pointer, place: None, ..from };
                }
                return self.copy_of_target(&from, out_ty, object.span);
            }
            let (value_depth, borrowed_vars) = if self.contains_borrow(&out_ty) {
                let mut val = recv.clone();
                self.materialize_place_value(&mut val);
                (val.value_depth, val.borrowed_vars)
            } else {
                (0, Vec::new())
            };
            return ExprInfo { ty: out_ty, value_depth, borrowed_vars, ..ExprInfo::error() };
        }

        if recv.ty.behind_pointers().is_text()
            && let Some(op) = TextOp::method(&method.name)
        {
            return self.check_user_fn_call(&op.sig(), Some((object, recv)), args, span);
        }
        if is_bytes(recv.ty.behind_pointers())
            && let Some(op) = TextOp::of_bytes(&method.name)
            && (!op.can_take_item() || self.is_several_bytes(args))
        {
            if op.can_take_item() {
                // The IR has to know which of the two methods it is.
                self.findings.expr_types.insert(args[0].value.span, bytes_view());
            }
            return self.check_user_fn_call(&op.sig_of_bytes(), Some((object, recv)), args, span);
        }

        let (base_ty, deref_place) = self.auto_deref_place(&recv, object.span);
        let can_mutate_recv = deref_place
            .as_ref()
            .is_some_and(|p| p.mutable && !p.through_immutable_ref);
        let can_take_out = can_mutate_recv || deref_place.as_ref().is_none_or(PlaceInfo::is_temporary);

        if let Type::List(item) = &base_ty
            && let Some(op) = ListOp::method(&method.name)
        {
            return self.check_list_op(op, (**item).clone(), (object, recv), deref_place, args, span);
        }
        if let Some(found) = self.check_list_fn(method, (object, &recv), &base_ty, args, expected, span) {
            return found;
        }
        if let Some(op) = ItemsOp::method(&method.name)
            && (matches!(base_ty, Type::List(_)) || op == ItemsOp::SortBy && matches!(base_ty, Type::Array(..)))
        {
            return self.check_items_op(op, method.span, (object, recv), base_ty, args, span);
        }
        if method.name == "reserve" && matches!(base_ty, Type::List(_) | Type::Str | Type::Map(..)) {
            return self.check_reserve((object, recv), deref_place, args, span);
        }
        if let Type::List(item) | Type::Array(item, _) = &base_ty
            && **item == Type::Int(IntType::U8)
            && let Some(op) = NumberOp::method(&method.name)
        {
            let len = if let Type::Array(_, len) = &base_ty { Some(*len) } else { None };
            return self.check_number_op(op, method, (object, &recv, len), deref_place.as_ref(), args, span);
        }

        if LetterOp::is_for(&base_ty) && LetterOp::method(&method.name).is_some() {
            self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
            return ExprInfo::primitive(Type::Bool);
        }

        match base_ty {
            Type::Float(_) => match method.name.as_str() {
                "is_nan" | "is_inf" | "is_finite" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Bool)
                }
                "abs" | "sqrt" | "floor" | "ceil" | "round" | "trunc" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(base_ty)
                }
                "min" | "max" | "clamp" => {
                    self.check_number_args(&base_ty, method, (object, &recv, deref_place.as_ref()), args, span)
                }
                _ => {
                    self.has_no_method(&recv, object, method)
                }
            },

            Type::Int(it) => match method.name.as_str() {
                "count_ones" | "leading_zeros" | "trailing_zeros" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(base_ty)
                }
                "abs" if it.is_signed() => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(base_ty)
                }
                "min"
                | "max"
                | "clamp"
                | "wrapping_add"
                | "wrapping_sub"
                | "wrapping_mul"
                | "checked_add"
                | "checked_sub"
                | "checked_mul"
                | "saturating_add"
                | "saturating_sub"
                | "saturating_mul" => {
                    let mut found =
                        self.check_number_args(&base_ty, method, (object, &recv, deref_place.as_ref()), args, span);
                    if method.name.starts_with("checked_") && !found.ty.is_error() && !found.diverges {
                        found.ty = Type::Optional(Box::new(found.ty));
                    }
                    found
                }
                _ => {
                    self.has_no_method(&recv, object, method)
                }
            },

            Type::Str | Type::StrView => match method.name.as_str() {
                "len" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Bool)
                }
                "trim" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    let (recv_borrow_depth, recv_borrows) =
                        self.receiver_borrow_info(&recv, &deref_place, true, span);
                    ExprInfo {
                        ty: Type::StrView,
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                "lines" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    let (recv_borrow_depth, recv_borrows) =
                        self.receiver_borrow_info(&recv, &deref_place, true, span);
                    ExprInfo {
                        ty: Type::List(Box::new(Type::StrView)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                "slice" | "byte" => {
                    let is_slice = method.name == "slice";
                    if args.len() != if is_slice { 2 } else { 1 } {
                        let wanted = if is_slice {
                            "`.slice(start, end)` expects 2 arguments"
                        } else {
                            "`.byte(index)` expects 1 argument"
                        };
                        self.mistake("argument-form", wanted, span);
                        return ExprInfo::error();
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    for a in args {
                        let mut ai = self.check_index_value(&a.value);
                        self.needs_value(&mut ai, &a.value);
                        if !ai.ty.is_error() && !ai.ty.is_int() {
                            self.wrong_index(&format!("`.{}`", method.name), &ai.ty, &a.value);
                        }
                    }
                    self.unlock_to(lock_start);
                    if !is_slice {
                        return ExprInfo::primitive(Type::Optional(Box::new(Type::Int(IntType::U8))));
                    }
                    let (recv_borrow_depth, recv_borrows) =
                        self.receiver_borrow_info(&recv, &deref_place, true, span);
                    ExprInfo {
                        ty: Type::Optional(Box::new(Type::StrView)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                _ => {
                    self.has_no_method(&recv, object, method)
                }
            },

            Type::List(elem_ty) => match method.name.as_str() {
                "len" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Bool)
                }
                "contains" | "index_of" => self.check_search(
                    &method.name,
                    &elem_ty,
                    None,
                    (object, &recv),
                    deref_place.as_ref(),
                    args,
                    span,
                ),
                "join" => {
                    if *elem_ty != Type::Str && *elem_ty != Type::StrView && !elem_ty.is_error() {
                        self.mistake(
                            "operand-type",
                            format!("`.join()` can only be called on `[str]` or `[&str]`, found `[{elem_ty}]`"),
                            span,
                        );
                        self.check_args(args);
                        return ExprInfo::error();
                    }
                    if args.len() != 1 || args[0].name.is_some() {
                        self.wrong_arguments(".join(separator)", args, span);
                        self.check_args(args);
                        return ExprInfo::error();
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    let mut sep = self.check_expr(&args[0].value, None);
                    self.needs_value(&mut sep, &args[0].value);
                    let is_text = sep.ty.is_error()
                        || sep.ty.is_never()
                        || sep.ty == Type::Str
                        || sep.ty == Type::StrView
                        || matches!(&sep.ty, Type::Ref { inner, .. } if **inner == Type::Str);
                    if !is_text {
                        self.check_assignable_type(&Type::StrView, &mut sep, args[0].value.span);
                    }
                    self.unlock_to(lock_start);
                    ExprInfo {
                        ty: Type::Str,
                        ..ExprInfo::error()
                    }
                }
                "push" => {
                    if !can_mutate_recv {
                        let found = self.cannot_change(Change::Call("push"), deref_place.as_ref(), object.span);
                        self.report(found.with_code("read-only-borrow"));
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, true, "push into", span);
                    }
                    if args.len() != 1 || args[0].name.is_some() {
                        self.wrong_arguments(".push(item)", args, span);
                        return ExprInfo::void();
                    }
                    // Two-phase read-only lock during argument evaluation:
                    // blocks `xs.push(grow(&mut xs))` and `t.kids.push(t)` while allowing `xs.push(xs.len() as int)` and `p.a.push(bump(&mut p.b))`!
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    let mut item = self.check_expr(&args[0].value, Some(&elem_ty));
                    self.needs_value(&mut item, &args[0].value);
                    self.check_value_type(&elem_ty, &mut item, &args[0].value);
                    self.consume_value(&item, args[0].value.span);
                    self.unlock_to(lock_start);

                    if let Some(p) = &deref_place {
                        self.check_still_free(p, &[&item.borrowed_vars], false, args[0].span);
                        self.record_place_write(p, &elem_ty, &item, args[0].span, "push");
                    }
                    ExprInfo::void()
                }
                "pop" => {
                    if !can_take_out {
                        let found = self.cannot_change(Change::Call("pop"), deref_place.as_ref(), object.span);
                        self.report(found.with_code("read-only-borrow"));
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, true, "pop from", span);
                    }
                    if !args.is_empty() {
                        self.mistake("argument-form", "`.pop()` takes no arguments", span);
                    }
                    self.taken_out(recv, deref_place.as_ref(), *elem_ty)
                }
                "swap" => {
                    if !can_mutate_recv {
                        let found = self.cannot_change(Change::Call("swap"), deref_place.as_ref(), object.span);
                        self.report(found.with_code("read-only-borrow"));
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, true, "swap elements of", span);
                    }
                    if args.len() != 2 || args.iter().any(|a| a.name.is_some()) {
                        self.wrong_arguments(".swap(i, j)", args, span);
                        return ExprInfo::void();
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    for a in args {
                        self.check_position(a, "list");
                    }
                    self.unlock_to(lock_start);
                    if let Some(p) = &deref_place {
                        self.check_still_free(p, &[], false, all_args(args));
                    }
                    ExprInfo::void()
                }
                "slice" => self.check_slice(&recv, &deref_place, *elem_ty, args, object.span, span),
                "get" => {
                    if args.len() != 1 || args[0].name.is_some() {
                        self.wrong_arguments(".get(index)", args, span);
                        return ExprInfo::error();
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    self.check_position(&args[0], "list");
                    self.unlock_to(lock_start);
                    self.item_or_none(&recv, &deref_place, *elem_ty, span)
                }
                "first" | "last" => {
                    if !args.is_empty() {
                        self.mistake("argument-form", format!("`.{}()` takes no arguments", method.name), span);
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    self.item_or_none(&recv, &deref_place, *elem_ty, span)
                }
                name if TotalOp::method(name).is_some() => {
                    let op = TotalOp::method(name).expect("asked just now");
                    self.check_total((op, method.span), (object, &recv), &deref_place, *elem_ty, args, span)
                }
                _ => {
                    self.has_no_method(&recv, object, method)
                }
            },

            Type::Array(elem_ty, len) => match method.name.as_str() {
                "len" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Bool)
                }
                "contains" | "index_of" => self.check_search(
                    &method.name,
                    &elem_ty,
                    Some(len),
                    (object, &recv),
                    deref_place.as_ref(),
                    args,
                    span,
                ),
                "swap" => {
                    if !can_mutate_recv {
                        let found = self.cannot_change(Change::Call("swap"), deref_place.as_ref(), object.span);
                        self.report(found.with_code("read-only-borrow"));
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, true, "swap elements of", span);
                    }
                    if args.len() != 2 || args.iter().any(|a| a.name.is_some()) {
                        self.wrong_arguments(".swap(i, j)", args, span);
                        return ExprInfo::void();
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    for a in args {
                        if self.check_position(a, "array") {
                            self.check_const_array_index(&a.value, len);
                        }
                    }
                    self.unlock_to(lock_start);
                    if let Some(p) = &deref_place {
                        self.check_still_free(p, &[], false, all_args(args));
                    }
                    ExprInfo::void()
                }
                "slice" => self.check_slice(&recv, &deref_place, *elem_ty, args, object.span, span),
                "get" => {
                    if args.len() != 1 || args[0].name.is_some() {
                        self.wrong_arguments(".get(index)", args, span);
                        return ExprInfo::error();
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    self.check_position(&args[0], "array");
                    self.unlock_to(lock_start);
                    self.item_or_none(&recv, &deref_place, *elem_ty, span)
                }
                "first" | "last" => {
                    if !args.is_empty() {
                        self.mistake("argument-form", format!("`.{}()` takes no arguments", method.name), span);
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    self.item_or_none(&recv, &deref_place, *elem_ty, span)
                }
                name if TotalOp::method(name).is_some() => {
                    let op = TotalOp::method(name).expect("asked just now");
                    self.check_total((op, method.span), (object, &recv), &deref_place, *elem_ty, args, span)
                }
                _ => {
                    let resizes = ListOp::method(&method.name).is_some_and(|op| op != ListOp::Reverse);
                    let found = self.no_method(&recv, object, method);
                    let found = match resizes || matches!(method.name.as_str(), "push" | "pop") {
                        true => found.with_note("fixed arrays cannot change size"),
                        false => found,
                    };
                    self.report(found);
                    ExprInfo::error()
                }
            },

            Type::Map(k_ty, v_ty) => match method.name.as_str() {
                "next_key" => self.check_user_fn_call(&FnSig::next_key(*k_ty, *v_ty), Some((object, recv)), args, span),
                "get_or_insert" => {
                    self.check_key(&k_ty, args.first().map_or(span, |key| key.span));
                    let keeps = [&k_ty, &v_ty].map(|ty| self.contains_borrow(ty));
                    let sig = FnSig::get_or_insert((*k_ty).clone(), *v_ty, keeps);
                    match *k_ty {
                        Type::Str => self.check_get_or_insert(&sig, (object, recv), args, span),
                        _ => self.check_user_fn_call(&sig, Some((object, recv)), args, span),
                    }
                }
                "len" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    self.reads_alone(method, args, deref_place.as_ref(), object.span, span);
                    ExprInfo::primitive(Type::Bool)
                }
                "contains" => {
                    if args.len() != 1 {
                        self.mistake("argument-form", "`.contains(key)` expects 1 argument", span);
                        return ExprInfo::error();
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    self.check_map_lookup_key(&k_ty, &args[0].value, args[0].span);
                    self.unlock_to(lock_start);
                    ExprInfo::primitive(Type::Bool)
                }
                "get" => {
                    if args.len() != 1 {
                        self.mistake("argument-form", "`.get(key)` expects 1 argument", span);
                        return ExprInfo::error();
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, false, "use", object.span);
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    self.check_map_lookup_key(&k_ty, &args[0].value, args[0].span);
                    self.unlock_to(lock_start);
                    self.item_or_none(&recv, &deref_place, *v_ty, span)
                }
                "remove" => {
                    if !can_take_out {
                        let found = self.cannot_change(Change::Call("remove"), deref_place.as_ref(), object.span);
                        self.report(found.with_code("read-only-borrow"));
                    }
                    if let Some(p) = &deref_place {
                        self.check_place_not_locked(p, true, "remove from", span);
                    }
                    if args.len() != 1 {
                        self.mistake("argument-form", "`.remove(key)` expects 1 argument", span);
                        return ExprInfo::error();
                    }
                    let lock_start = self.lock_object(&recv, deref_place.as_ref(), span);
                    self.check_map_lookup_key(&k_ty, &args[0].value, args[0].span);
                    self.unlock_to(lock_start);
                    if let Some(p) = &deref_place {
                        self.check_still_free(p, &[], false, args[0].span);
                    }
                    self.taken_out(recv, deref_place.as_ref(), *v_ty)
                }
                _ => {
                    self.has_no_method(&recv, object, method)
                }
            },

            _ => {
                let mut found = self.no_method(&recv, object, method);
                let form = self.form_since_change(&recv.ty, object, method);
                if let Some(help) = form.or_else(|| self.only_with_lock(&recv.ty, object, method)) {
                    found = found.with_help(help);
                }
                self.report(found);
                ExprInfo::error()
            }
        }
    }

    /// Checks a method of a number that takes other numbers of the same type `ty`, like `x.min(other)`.
    fn check_number_args(
        &mut self,
        ty: &Type,
        method: &Ident,
        (object, recv, place): (&Expr, &ExprInfo, Option<&PlaceInfo>),
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let name = &method.name;
        let (names, count) = match name.as_str() {
            "clamp" => ("low, high", 2),
            _ => ("other", 1),
        };
        if args.len() != count || args.iter().any(|arg| arg.name.is_some()) {
            let s = if count == 1 { "" } else { "s" };
            self.mistake(
                "argument-form",
                format!("`.{name}({names})` expects {count} positional `{ty}` argument{s}"),
                span,
            );
            self.check_args(args);
            return ExprInfo::error();
        }
        if let Some(p) = place {
            self.check_place_not_locked(p, false, "use", object.span);
        }
        let lock_start = self.lock_object(recv, place, span);
        let mut diverges = false;
        for arg in args {
            let mut other = self.check_expr(&arg.value, Some(ty));
            self.needs_value(&mut other, &arg.value);
            if !other.ty.is_error() && !other.ty.is_never() && other.ty != *ty {
                self.mistake("operand-type", format!("`.{name}()` expects `{ty}`, found `{}`", other.ty), arg.span);
            }
            diverges |= other.diverges;
        }
        self.unlock_to(lock_start);
        if diverges { ExprInfo::never() } else { ExprInfo::primitive(ty.clone()) }
    }

    /// Whether `bytes.contains(..)` is about several bytes, as in `bytes.contains("GET")`, and not about one of them.
    fn is_several_bytes(&mut self, args: &'a [CallArg]) -> bool {
        let [CallArg { value, .. }] = args else { return false };
        if let ExprKind::Literal(lit) = &value.kind {
            return matches!(lit, Literal::Str(_));
        }
        // The numbers in `bytes.contains(&[0xFF, 0xD8])` only become bytes when the argument is checked.
        let (ty, _) = self.type_of(value);
        matches!(ty.behind_pointers(), Type::List(_) | Type::Array(..)) || ty.behind_pointers().is_text()
    }

    /// Checks `[T].contains(value)` and `[T; N].contains(value)`.
    /// Does not consume the argument; accepts `T` or `&T` (and `&str` / `str` for `[str]` / `[&str]`).
    #[allow(clippy::too_many_arguments)]
    fn check_search(
        &mut self,
        name: &str,
        elem_ty: &Type,
        array_len: Option<usize>,
        (object, recv): (&Expr, &ExprInfo),
        deref_place: Option<&PlaceInfo>,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        if args.len() != 1 || args[0].name.is_some() {
            self.wrong_arguments(&format!(".{name}(value)"), args, span);
            self.check_args(args);
            return ExprInfo::error();
        }
        if let Some(p) = deref_place {
            self.check_place_not_locked(p, false, "use", object.span);
        }
        if !elem_ty.is_error() {
            let compared = self.registry.compared(elem_ty);
            if let Some(owner) = &compared.unknown {
                let found = self.unknown_compared(owner, &format!("cannot call `.{name}()` on this"), span);
                self.report(found);
            } else if compared.has_function {
                let seq_label = match array_len {
                    Some(len) => format!("[{elem_ty}; {len}]"),
                    None => format!("[{elem_ty}]"),
                };
                self.mistake(
                    "cannot-compare",
                    format!("cannot call `.{name}()` on `{seq_label}` because functions cannot be compared"),
                    span,
                );
            } else {
                self.use_compared(compared, span);
            }
        }
        let lock_start = self.lock_object(recv, deref_place, span);
        if *elem_ty == Type::Str || *elem_ty == Type::StrView {
            let mut vi = self.check_expr(&args[0].value, None);
            self.needs_value(&mut vi, &args[0].value);
            let ok = vi.ty.is_error()
                || vi.ty.is_never()
                || vi.ty == Type::Str
                || vi.ty == Type::StrView
                || matches!(
                    &vi.ty,
                    Type::Ref { inner, .. } if **inner == Type::Str || **inner == Type::StrView
                );
            if !ok {
                self.check_assignable_type(&Type::StrView, &mut vi, args[0].value.span);
            }
        } else {
            let mut vi = self.check_expr(&args[0].value, Some(&item_expected(&args[0].value, elem_ty)));
            self.needs_value(&mut vi, &args[0].value);
            let ok = vi.ty.is_error()
                || vi.ty.is_never()
                || vi.ty == *elem_ty
                || matches!(&vi.ty, Type::Ref { inner, .. } if **inner == *elem_ty);
            if !ok {
                self.check_value_type(elem_ty, &mut vi, &args[0].value);
            }
        }
        self.unlock_to(lock_start);
        ExprInfo::primitive(match name {
            "contains" => Type::Bool,
            _ => Type::Optional(Box::new(Type::Int(IntType::Usize))),
        })
    }

    /// The error for copying a value of the type `ty`. `shown` is how the message names it.
    pub(super) fn cannot_copy(&self, ty: &Type, shown: &Type, span: Span) -> Diagnostic {
        match self.registry.closers(ty).first() {
            Some(name) => Diagnostic::error(format!("cannot copy `{shown}`"), span)
                .with_note(format!("`{name}` has `auto fn close(self)`, so copying it would close it twice")),
            None if self.registry.holds_closure(shown) => Diagnostic::error(format!("cannot copy `{shown}`"), span)
                .with_note("a `&fn(..)` is only there for one call, but it can be given on to another function"),
            None => Diagnostic::error(format!("cannot copy exclusive borrow `{shown}`"), span),
        }
        .with_code("cannot-copy")
    }

    /// The copy, of the type `ty`, of what the pointer `from` leads to. The pointers in it still lead to
    /// the same data as those in the original (`UserView` or `[&str]`), but it doesn't point at the
    /// original.
    pub(super) fn copy_of_target(&mut self, from: &ExprInfo, ty: Type, at: Span) -> ExprInfo {
        let mut found = (0, Vec::new());
        if self.contains_borrow(&ty) {
            // The pointers inside a temporary value can live longer than the value.
            found = (from.beyond_depth.unwrap_or(from.value_depth), from.borrowed_vars.clone());
            let (_, target) = self.auto_deref_place(from, at);
            if let Some(p) = target.filter(|p| self.knows_inside(p)) {
                let (borrows, depth, _) = self.collect_content_borrows(&p.ref_targets, Some(&p), p.place_depth, false);
                if !borrows.is_empty() || !p.ref_targets.is_empty() {
                    found.0 = depth;
                }
                found.1 = borrows;
            }
        }
        ExprInfo { ty, value_depth: found.0, borrowed_vars: found.1, ..ExprInfo::error() }
    }
}

/// Whether a `&mut` is on the way to what `ty` points to, as in `&mut str` and `&&mut str`.
fn is_behind_mut(ty: &Type) -> bool {
    matches!(ty, Type::Ref { mutable, inner } if *mutable || is_behind_mut(inner))
}

/// Where the arguments of a call are written.
pub(super) fn all_args(args: &[CallArg]) -> Span {
    args.iter().map(|a| a.span).reduce(Span::merge).unwrap_or_default()
}

/// The variable and the fields that lead to `expr`, up to the first item: `[x, a, b]` for `x.a.b[0].c` or
/// `&mut *x.a.b`. `None` if it doesn't begin with a variable.
fn field_path(mut expr: &Expr) -> Option<Vec<&str>> {
    let mut path = Vec::new();
    loop {
        expr = match &expr.kind {
            ExprKind::Ident(name) => {
                path.push(&name[..]);
                path.reverse();
                return Some(path);
            }
            ExprKind::Field { object, field } => {
                path.push(&field.name[..]);
                object
            }
            ExprKind::Index { object, .. } => {
                path.clear();
                object
            }
            ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut | UnaryOp::Deref, expr } => expr,
            _ => return None,
        }
    }
}

/// True if the paths go through two fields of one value.
fn are_apart(a: &[&str], b: &[&str]) -> bool {
    let same = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    same > 0 && same < a.len().min(b.len())
}

/// The signature `sig` of a closure, with the closure itself as the first parameter. A call borrows it, and what it gives
/// can point at anything that it holds.
fn with_closure(mut sig: FnSig, closure: Type) -> FnSig {
    let one_later = |sources: Vec<FromSource>| sources.into_iter().map(|s| FromSource { param: s.param + 1, ..s });
    let itself = FromSource { param: 0, fields: Vec::new() };
    let result = |written: Option<&[FromSource]>| {
        Some(std::iter::once(itself.clone()).chain(one_later(sig.result_sources(written))).collect())
    };
    let (return_from, error_from) = (result(sig.return_from.as_deref()), result(sig.error_from.as_deref()));
    let param_from = std::mem::take(&mut sig.param_from);
    sig.param_from = std::iter::once(Vec::new()).chain(param_from.into_iter().map(|s| one_later(s).collect())).collect();
    sig.params.insert(0, (CLOSURE_PARAM.to_string(), closure, Span::default()));
    (sig.return_from, sig.error_from) = (return_from, error_from);
    sig.has_self = true;
    sig
}

const CLOSURE_PARAM: &str = "the closure";

/// All that a function of this type gives, as the type in `sync.Task[..]`.
pub(super) fn results(f: &FnType) -> Type {
    match &f.error_type {
        Some(err) => Type::Fallible { ok: Box::new(f.return_type.clone()), err: Box::new(err.clone()) },
        None => f.return_type.clone(),
    }
}

/// The error for giving `value`, which has the type `ty`, to `sync.spawn` or `sync.spawn_os`.
fn cannot_start(spawn: &str, ty: &Type, value: &Expr) -> Diagnostic {
    let spawn = spawn.rsplit("::").next().unwrap_or(spawn);
    let Type::Fn(f) = ty else {
        return Diagnostic::error(format!("`sync.{spawn}` starts a function, but this is a `{ty}`"), value.span)
            .with_code("not-a-function");
    };
    let count = f.params.len();
    let takes = if count == 1 { "a parameter".to_string() } else { format!("{count} parameters") };
    let name = if let ExprKind::Ident(name) = &value.kind { name.rsplit("::").next().unwrap_or(name) } else { "f" };
    let found = Diagnostic::error(format!("`sync.{spawn}` starts a function without parameters, but this one has {takes}"), value.span)
        .with_code("function-parameters");
    found.with_help(format!("write what it needs: `sync.{spawn}(|| {name}(..))`"))
}
