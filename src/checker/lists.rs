//! The built-in methods that change a list, and what they have in common with those of maps and arrays.

use super::calls::all_args;
use super::wording::simple_place;
use super::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_list_op(
        &mut self,
        op: ListOp,
        item: Type,
        (object, recv): (&'a Expr, ExprInfo),
        place: Option<PlaceInfo>,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        if op == ListOp::Extend {
            return self.check_extend(item, (object, recv), args, span);
        }
        let name = op.name();
        let is_new = op == ListOp::Remove && place.as_ref().is_none_or(PlaceInfo::is_temporary);
        if !is_new && !place.as_ref().is_some_and(|p| p.mutable && !p.through_immutable_ref) {
            let found = self.cannot_change(Change::Call(name), place.as_ref(), object.span);
            self.report(found.with_code("read-only-borrow"));
        }
        if let Some(p) = &place {
            let verb = match op {
                ListOp::Insert => "insert into",
                ListOp::Remove => "remove from",
                ListOp::RemoveRange => "remove a range from",
                ListOp::Append | ListOp::Extend => "append to",
                ListOp::Truncate => "truncate",
                ListOp::Clear => "clear",
                ListOp::Reverse => "reverse",
            };
            self.check_place_not_locked(p, true, verb, span);
        }
        let params = op.params(&item);
        if args.len() != params.len() || args.iter().any(|a| a.name.is_some()) {
            let names: Vec<&str> = params.iter().map(|(name, _)| *name).collect();
            let found = wrong_arguments(&format!(".{name}({})", names.join(", ")), args, span);
            if let (ListOp::RemoveRange, [CallArg { value: Expr { kind: ExprKind::Range { with_last, .. }, .. }, .. }]) = (op, args) {
                self.report(found.with_help(match with_last {
                    true => "write a comma in place of the `..=`, and a larger end: it isn't removed itself",
                    false => "write a comma in place of the `..`",
                }));
                return ExprInfo::void();
            }
            self.report(found);
            self.check_args(args);
            return if op == ListOp::Remove { ExprInfo::error() } else { ExprInfo::void() };
        }

        // The arguments can read the list, but not change it.
        let locks = self.lock_object(&recv, place.as_ref(), span);
        let mut stored = None;
        for (arg, (_, ty)) in args.iter().zip(&params) {
            let Some(ty) = ty else {
                self.check_position(arg, "list");
                continue;
            };
            let mut value = self.check_expr(&arg.value, Some(ty));
            self.needs_value(&mut value, &arg.value);
            self.check_value_type(ty, &mut value, &arg.value);
            self.consume_value(&value, arg.value.span);
            stored = Some((ty, value, arg.span));
        }
        self.unlock_to(locks);
        if let Some(p) = &place {
            let moving: Vec<&[BorrowEntry]> = stored.iter().map(|(_, value, _)| &value.borrowed_vars[..]).collect();
            self.check_still_free(p, &moving, false, all_args(args));
        }

        if op == ListOp::Remove {
            return self.taken_out(recv, place.as_ref(), item);
        }
        let Some(place) = place else {
            return ExprInfo::void();
        };
        if let Some((ty, value, at)) = stored {
            self.record_place_write(&place, ty, &value, at, name);
        }
        if matches!(op, ListOp::Truncate | ListOp::RemoveRange | ListOp::Clear) {
            let own = (place.kind == PlaceKind::DirectVar && !place.through_ref).then_some(place.root).flatten();
            self.close_replaced(&ExprInfo { place: Some(place), ..recv }, &item);
            if op == ListOp::Clear
                && let Some(id) = own
            {
                // An empty list borrows nothing.
                self.vars[id].holds_borrows.clear();
            }
        }
        ExprInfo::void()
    }

    /// Checks `xs.retain(f)` and `xs.sort_by(f)`. They are like functions that get the list as a `&mut [T]`.
    pub(super) fn check_items_op(
        &mut self,
        op: ItemsOp,
        name: Span,
        (object, recv): (&'a Expr, ExprInfo),
        list: Type,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let (Type::List(item) | Type::Array(item, _)) = &list else { unreachable!("a list or an array") };
        let item = (**item).clone();
        let [CallArg { name: None, value: f, .. }] = args else {
            let (method, params) = (op.name(), if op == ItemsOp::Retain { "|x|" } else { "|a, b|" });
            let found = wrong_arguments(&format!(".{method}(f)"), args, span)
                .with_help(format!("give it a closure, such as `.{method}({params} ..)`, or the name of a function"));
            self.report(found);
            self.check_args(args);
            return ExprInfo::void();
        };
        let copied = self.copies_item(&item, name.hidden(0));
        let by_pointer = Type::make_ref(false, item.clone());
        // A function with a name can also take a pointer to an item that is copied.
        let gets = match copied && !self.takes_first(f, &by_pointer) {
            true => item.clone(),
            false => by_pointer,
        };
        self.findings.expr_types.insert(name.hidden(0), gets.clone());
        let place = self.auto_deref_place(&recv, object.span).1;
        let old = ExprInfo { place, ..recv.clone() };
        let info = self.check_user_fn_call(&FnSig::on_list(op, list, gets), Some((object, recv)), args, span);
        if op == ItemsOp::Retain && old.place.is_some() {
            self.close_replaced(&old, &item);
        }
        info
    }

    /// Whether `f` is a function, not written here, that takes a `ty` first.
    fn takes_first(&mut self, f: &'a Expr, ty: &Type) -> bool {
        let is_closure = matches!(f.kind, ExprKind::Closure(_));
        !is_closure && self.type_of(f).0.as_fn().is_some_and(|f| f.params.first() == Some(ty))
    }

    /// Checks `xs.reserve(n)`, for a list, a `str` or a map. It adds nothing, but all items can move, as with `push`.
    pub(super) fn check_reserve(
        &mut self,
        (object, recv): (&'a Expr, ExprInfo),
        place: Option<PlaceInfo>,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        if !place.as_ref().is_some_and(|p| p.mutable && !p.through_immutable_ref) {
            let found = self.cannot_change(Change::Call("reserve"), place.as_ref(), object.span);
            self.report(found.with_code("read-only-borrow"));
        }
        if let Some(p) = &place {
            self.check_place_not_locked(p, true, "reserve room in", span);
        }
        if args.len() != 1 || args[0].name.is_some() {
            self.wrong_arguments(".reserve(n)", args, span);
            self.check_args(args);
            return ExprInfo::void();
        }
        let locks = self.lock_object(&recv, place.as_ref(), span);
        self.check_integer(&args[0], "`n`");
        self.unlock_to(locks);
        if let Some(p) = &place {
            self.check_still_free(p, &[], false, args[0].span);
        }
        ExprInfo::void()
    }

    /// Checks `xs.extend(&items)`. It copies the items, so `xs` can keep the pointers in them, but none to
    /// `items`. And it can't read its own list, which moves when it grows.
    fn check_extend(
        &mut self,
        item: Type,
        (object, recv): (&'a Expr, ExprInfo),
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        if !item.is_error() && !self.registry.can_explicit_copy(&item) {
            let found = self.cannot_copy(&item, &item, span);
            self.report(found.with_help("`.append(list)` moves the items out of another list instead"));
            self.check_args(args);
            return ExprInfo::void();
        }
        let keeps_pointers = self.contains_borrow(&item);
        let sig = FnSig::extend(Type::List(Box::new(item)), keeps_pointers);
        self.check_user_fn_call(&sig, Some((object, recv)), args, span)
    }

    /// Checks `xs.slice(a, b)`, for a list or an array.
    pub(super) fn check_slice(
        &mut self,
        xs: &ExprInfo,
        place: &Option<PlaceInfo>,
        item: Type,
        args: &'a [CallArg],
        object: Span,
        span: Span,
    ) -> ExprInfo {
        if args.len() != 2 || args.iter().any(|arg| arg.name.is_some()) {
            self.wrong_arguments(".slice(start, end)", args, span);
            return ExprInfo::error();
        }
        if let Some(p) = place {
            self.check_place_not_locked(p, false, "use", object);
        }
        let before = self.lock_object(xs, place.as_ref(), span);
        for arg in args {
            self.check_position(arg, "list");
        }
        self.unlock_to(before);
        let part = self.part_of(xs, place, item, span);
        ExprInfo { ty: Type::Optional(Box::new(part.ty.clone())), ..part }
    }

    /// What `get`, `first` and `last` give: a `&` to an item of `recv`, or `none`.
    pub(super) fn item_or_none(&mut self, recv: &ExprInfo, place: &Option<PlaceInfo>, item: Type, span: Span) -> ExprInfo {
        let is_flat = !self.contains_borrow(&item);
        let (value_depth, borrowed_vars) = self.receiver_borrow_info(recv, place, is_flat, span);
        ExprInfo {
            ty: Type::Optional(Box::new(Type::make_ref(false, item))),
            beyond_depth: place.is_none().then_some(recv.value_depth),
            value_depth,
            borrowed_vars,
            ..ExprInfo::error()
        }
    }

    /// Checks `xs.sum()`, `xs.min()` and `xs.max()`.
    pub(super) fn check_total(
        &mut self,
        (op, method): (TotalOp, Span),
        (object, recv): (&'a Expr, &ExprInfo),
        place: &Option<PlaceInfo>,
        item: Type,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let name = op.name();
        if !args.is_empty() {
            let found = Diagnostic::error(format!("`.{name}()` of a list takes no arguments"), span).with_code("argument-form");
            let xs = simple_place(object).unwrap_or_default();
            self.report(match op {
                TotalOp::Sum => found,
                _ => found.with_help(format!(
                    "`{xs}.{name}()` is the {} item of the list. For two numbers, it is `a.{name}(b)`",
                    if op == TotalOp::Min { "smallest" } else { "largest" }
                )),
            });
            self.check_args(args);
        }
        if let Some(p) = place {
            self.check_place_not_locked(p, false, "use", object.span);
        }
        // In generic code, the result is a pointer for every type.
        let copies = self.copies_item(&item, method.hidden(0));
        let fits = match op {
            _ if item.is_error() => return ExprInfo::error(),
            // An empty list without a type. The place that uses the `none` says so, as for `first()`.
            TotalOp::Min | TotalOp::Max if item == Type::Unknown => return self.item_or_none(recv, place, item, span),
            TotalOp::Sum if item == Type::Unknown => {
                let found = Diagnostic::error("nothing says what type of number this list has", span)
                    .with_help("give the list a name with a type first, such as `let xs: [int] = []`");
                self.report(found.with_code("cannot-infer"));
                return ExprInfo::error();
            }
            TotalOp::Sum => item.is_numeric(),
            _ => item.is_numeric() || item == Type::Char || item.is_text() || item == bytes_view(),
        };
        if !fits {
            let found = match op {
                TotalOp::Sum => {
                    let found = Diagnostic::error(format!("`.sum()` adds up numbers, and the items of this list are `{item}`"), span);
                    match item.is_text() {
                        true => found.with_help("to put texts together, use `.join(\"\")`"),
                        false => found.with_some_help(self.a_number_of_each(object, &item, name)),
                    }
                }
                _ => Diagnostic::error(format!("`.{name}()` works for numbers, `char` and text, and `{item}` has no order"), span)
                    .with_some_help(self.a_number_of_each(object, &item, name)),
            };
            self.report(found.with_code("cannot-apply"));
            return ExprInfo::error();
        }
        match op.result(&item, copies) {
            Type::Optional(inner) if *inner != item => self.item_or_none(recv, place, item, span),
            // Like `xs.first().copy()`: it leads to the same text as the item, and not into the list.
            ty if item == Type::StrView => {
                let from = self.item_or_none(recv, place, item.clone(), span);
                self.copy_of_target(&ExprInfo { ty: Type::make_ref(false, item), ..from }, ty, span)
            }
            ty => ExprInfo::primitive(ty),
        }
    }

    /// How to add up a number that each item of the list `object` has: `users.map(|x| x.age).sum()`.
    fn a_number_of_each(&self, object: &Expr, item: &Type, name: &str) -> Option<String> {
        let Type::Struct(of) = item.behind_pointers() else { return None };
        let (field, _, _) = self.registry.structs.get(of)?.fields.iter().find(|(_, ty, _)| ty.is_numeric())?;
        let xs = simple_place(object).unwrap_or_default();
        Some(format!("say which number of each `{item}` you mean: `{xs}.map(|x| x.{field}).{name}()`"))
    }

    /// `xs[-1]`, which counts from the end in other languages. True if `index` is such a number.
    pub(super) fn refuse_negative_position(&mut self, object: &Expr, index: &Expr) -> bool {
        let ExprKind::Unary { op: UnaryOp::Neg, expr } = &index.kind else { return false };
        let ExprKind::Literal(Literal::Int { value: back @ 1.., .. }) = expr.kind else { return false };
        let found = Diagnostic::error("a position can't be negative, it counts from the start", index.span);
        let help = simple_place(object).map(|xs| match back {
            1 => format!("`{xs}.last()` is the last item, or `none` if there is none; to change it, write `{xs}[{xs}.len() - 1]`"),
            _ => format!("to count from the end, write `{xs}[{xs}.len() - {back}]`"),
        });
        self.report(found.with_code("out-of-range").with_some_help(help));
        true
    }

    /// Checks the position of an item, which can be any integer. True if it is one.
    pub(super) fn check_position(&mut self, arg: &'a CallArg, what: &str) -> bool {
        self.check_integer(arg, &format!("{what} index"))
    }

    fn check_integer(&mut self, arg: &'a CallArg, what: &str) -> bool {
        let mut index = self.check_index_value(&arg.value);
        self.needs_value(&mut index, &arg.value);
        if !index.ty.is_error() && !index.ty.is_int() {
            self.mistake("operand-type", format!("{what} must be an integer, found `{}`", index.ty), arg.span);
        }
        index.ty.is_int()
    }

    /// `data.read_u32_le(at)` and `data.write_u32_be(at, n)`. `len` is the length of an array.
    pub(super) fn check_number_op(
        &mut self,
        op: NumberOp,
        method: &Ident,
        (object, recv, len): (&'a Expr, &ExprInfo, Option<usize>),
        place: Option<&PlaceInfo>,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let (name, number) = (&method.name, Type::Int(op.number));
        if op.writes && !place.is_some_and(|p| p.mutable && !p.through_immutable_ref) {
            let found = self.cannot_change(Change::Call(name), place, object.span);
            self.report(found.with_code("read-only-borrow"));
        }
        if let Some(p) = place {
            self.check_place_not_locked(p, op.writes, if op.writes { "mutate" } else { "use" }, object.span);
        }
        let result = if op.writes { ExprInfo::void() } else { ExprInfo::primitive(number.clone()) };
        if args.len() != 1 + op.writes as usize || args.iter().any(|a| a.name.is_some()) {
            self.wrong_arguments(&format!(".{name}({})", if op.writes { "at, number" } else { "at" }), args, span);
            return result;
        }
        let lock_start = self.lock_object(recv, place, span);
        if self.check_position(&args[0], if len.is_some() { "array" } else { "list" })
            && let Some(len) = len
        {
            self.check_const_array_part(&args[0].value, op.bytes(), len);
        }
        if let Some(arg) = args.get(1) {
            let mut value = self.check_expr(&arg.value, Some(&number));
            self.needs_value(&mut value, &arg.value);
            self.check_assignable_type(&number, &mut value, arg.value.span);
        }
        self.unlock_to(lock_start);
        if let Some(p) = place.filter(|_| op.writes) {
            self.check_still_free(p, &[], false, all_args(args));
        }
        result
    }

    /// The `ty?` that `.pop()` or `.remove()` takes out of the list or map `object`. It keeps the
    /// pointers it had, but it doesn't point at the list or map.
    pub(super) fn taken_out(&self, object: ExprInfo, place: Option<&PlaceInfo>, ty: Type) -> ExprInfo {
        let (value_depth, write_depth, borrowed_vars) = if !self.contains_borrow(&ty) {
            (0, usize::MAX, Vec::new())
        } else if let Some(p) = place.filter(|p| p.through_ref) {
            let (borrows, depth, limit) = self.collect_content_borrows(&p.ref_targets, Some(p), p.place_depth, false);
            (depth, if p.ref_targets.is_empty() { p.write_depth } else { limit }, borrows)
        } else {
            (object.value_depth, object.write_depth, object.borrowed_vars)
        };
        ExprInfo {
            ty: Type::Optional(Box::new(ty)),
            value_depth,
            write_depth,
            borrowed_vars,
            ..ExprInfo::error()
        }
    }
}
