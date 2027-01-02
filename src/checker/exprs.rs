use super::fitting::is_equality;
use super::generics::is_known;
use super::numbers::{as_number, is_changing_number, is_lent};
use super::short_json::{Beside, larger_int, wants_json};
use super::wording::same_place_instead;
use super::written::{is_one_with_dot, name_of, with_sign};
use super::*;
use crate::arm_numbers::{self, Seen};
use crate::names::{main_number, module_of, without_modules};
use crate::types::{ArmValue, ConstArm, ConstVal};

/// What the arms of a `when` are, unless it is about an enum.
#[derive(Default)]
struct ConstArms {
    seen: Seen,
    /// All of them in their order, if `has_c`.
    all: Vec<ConstArm>,
    /// Whether one is a constant of C. Only its header tells whether two arms are the same.
    has_c: bool,
}

/// The type to expect of a second branch: the one that is wanted, or the type of the first branch. A
/// type such as the one of `none` says less than the other one.
fn first_known<'t>(wanted: Option<&'t Type>, first: &'t Type, second: Option<&Expr>) -> Option<&'t Type> {
    match wanted {
        Some(wanted) if !is_known(wanted) && is_known(first) => known_so_far(first, second),
        None if !first.is_error() && !first.is_never() => known_so_far(first, second),
        _ => wanted,
    }
}

impl<'a> FnChecker<'a> {
    // -------------------------------------------------------------------------
    // Expressions
    // -------------------------------------------------------------------------

    pub(super) fn check_expr(&mut self, expr: &'a Expr, expected: Option<&Type>) -> ExprInfo {
        self.check_expr_with_mode(expr, expected, true)
    }

    pub(super) fn check_expr_with_mode(
        &mut self,
        expr: &'a Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
    ) -> ExprInfo {
        let info = self.check_expr_full(expr, expected, in_value_pos, false);
        debug_assert!(!self.names_gone(&info), "a value names a variable that is gone: {info:?}");
        info
    }

    /// Whether `info` has an entry for a variable of a block that has ended. See `ExprInfo::leave_block`.
    fn names_gone(&self, info: &ExprInfo) -> bool {
        let given = info.gives.iter().flat_map(|gives| &gives.borrows);
        let place = info.place.iter().flat_map(|place| place.ref_targets.iter().chain(&place.passed));
        let mut all = info.borrowed_vars.iter().chain(&info.err_borrows).chain(given).chain(place);
        all.any(|b| !is_there(&self.vars, b))
    }

    /// Evaluates a place sub-expression (`x`, `p.a`, `p.a[i]`, `*q`) without eagerly checking
    /// a read lock or materializing value borrows, so the enclosing operator checks locks at the
    /// exact full field path.
    pub(super) fn check_place_no_lock(&mut self, expr: &'a Expr) -> ExprInfo {
        self.check_expr_full(expr, None, true, true)
    }

    /// Checks the value before `else`, or before `try`, which has no `way`. If it is a generic call, that can need the
    /// type that is `expected` after them to work out its own types. For anything else, it would be the wrong type.
    fn check_before_else(&mut self, inner: &'a Expr, expected: Option<&Type>, way: Option<Unwrap>) -> ExprInfo {
        let around = self.call_before_else;
        let expected = expected.filter(|_| matches!(inner.kind, ExprKind::Call { .. } | ExprKind::Try(_)));
        if let ExprKind::Call { callee, .. } = &inner.kind {
            let callee = bracket_types(callee).map_or(&**callee, |(callee, _)| callee);
            let name = match &callee.kind {
                ExprKind::Field { field, .. } => field.span,
                _ => callee.span,
            };
            self.call_before_else = Some((name, way.map_or(After::Try, |way| match way {
                Unwrap::Else { has_name: false } => After::Else,
                _ => After::NamedElse,
            })));
        }
        let info = self.check_expr_full(inner, expected, true, way.is_some());
        self.call_before_else = around;
        info
    }

    /// Reports an `if` without an `else` where a value is needed.
    #[cold]
    #[inline(never)]
    fn needs_else(&mut self, span: Span) {
        let found = Diagnostic::error("this `if` has to give a value, so it needs an `else`", span).with_code("wrong-else");
        self.report(found.with_help("add `else { ... }` with the value for when the condition is false"));
    }

    /// The value of a variable, a constant or a function called `name`.
    #[inline(never)]
    fn check_name(&mut self, name: &'a str, expected: Option<&Type>, span: Span) -> ExprInfo {
        if let Some(id) = self.lookup_var(name) {
            self.check_var_available(id, span);
            self.note_name(id, span);
            if self.vars[id].ty == Type::Void {
                self.findings.nothing.names.insert(span);
                ExprInfo { ty: Type::Void, ..ExprInfo::error() }
            } else {
                self.variable(id)
            }
        } else if let Some(cdef) = self.registry.consts.get(name) {
            ExprInfo {
                ty: cdef.ty.clone(),
                value_depth: 0,
                write_depth: usize::MAX,
                place: Some(PlaceInfo {
                    root: None,
                    kind: PlaceKind::Const,
                    fields: Vec::new(),
                    deep: false,
                    behind: None,
                    through_ref: false,
                    deref_of_mut_var: false,
                    deref_of_imm_var: false,
                    ref_targets: Vec::new(),
                    passed: Vec::new(),
                    mutable: false,
                    is_const: true,
                    through_immutable_ref: false,
                    place_depth: 0,
                    write_depth: usize::MAX,
                    key_borrows: Vec::new(),
                    closer: None,
                    unions: None,
                }),
                ..ExprInfo::error()
            }
        } else if let Some(function) =
            self.check_function_value(&Ident::new(name.to_string(), span), None, expected, span)
        {
            function
        } else {
            if name != REPORTED && !self.registry.wrong_consts.contains(name) {
                let found = self.unknown_variable(name, span, false);
                self.report(found);
            }
            ExprInfo::error()
        }
    }

    /// `cond ? then_expr : else_expr`
    #[inline(never)]
    fn check_ternary(
        &mut self,
        (cond, then_expr, else_expr): (&'a Expr, &'a Expr, &'a Expr),
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let open = self.temp_count;
        let mut c = self.check_expr(cond, Some(&Type::Bool));
        self.needs_value(&mut c, cond);
        self.close_temps(open);
        if !c.ty.is_error() && !c.ty.is_never() && c.ty != Type::Bool {
            self.wrong_condition("the condition before `?`", &c.ty, cond);
        }
        let snap = self.snapshot_vars();
        let base_len = snap.len();
        // The branches of a statement are statements too.
        let around = self.statement;
        let is_statement = around == Some(span);
        self.skip_spans.push(cond.span);
        self.skip_spans.push(else_expr.span);
        self.statement = is_statement.then_some(then_expr.span);
        let mut t = self.check_expr(then_expr, expected);
        self.skip_spans.pop();
        self.reject_unhandled_fallible(&t.ty, then_expr);
        self.arm_becomes_json(expected, &mut t, Some(then_expr));
        self.consume_value(&t, then_expr.span);
        t.place = None;
        let after_then = self.snapshot_vars();

        self.restore_vars(snap);
        let e_expected = first_known(expected, &t.ty, Some(else_expr));
        self.skip_spans.push(then_expr.span);
        self.statement = is_statement.then_some(else_expr.span);
        let mut e = self.check_expr(else_expr, e_expected);
        self.statement = around;
        self.skip_spans.pop();
        self.skip_spans.pop();
        self.reject_unhandled_fallible(&e.ty, else_expr);
        self.arm_becomes_json(expected, &mut e, Some(else_expr));
        self.follow_as_value(&mut t, &e.ty, expected, || Values::of([then_expr]));
        self.consume_value(&e, else_expr.span);
        e.place = None;
        let after_else = self.snapshot_vars();

        self.merge_two_branches(base_len, after_then, t.diverges, after_else, e.diverges);
        self.merge_branch_expr_infos(t, e, expected, span)
    }

    /// Reports a range where a value is needed. `is_open` is the one without a start and an end.
    #[cold]
    #[inline(never)]
    fn range_value(&mut self, is_open: bool, span: Span) -> ExprInfo {
        let (message, help) = match is_open {
            true => ("`..` can only be in a new value of a C struct", "write all of the values here"),
            false => ("a range is not a value", "use it in a `for` loop, or as an index like `xs[0..3]`"),
        };
        self.report(Diagnostic::error(message, span).with_code("range-value").with_help(help));
        ExprInfo::error()
    }

    /// Reports a cast that isn't possible.
    #[cold]
    #[inline(never)]
    fn cannot_cast(&mut self, from: &Type, to: &Type, span: Span) {
        self.report(Diagnostic::error(format!("cannot cast `{from}` to `{to}`"), span).with_code("cannot-cast"));
    }

    /// Checks any expression. A sum with 1,000 parts is in here 1,000 times at once, so this function has to need little stack.
    /// That is why each kind of expression has a function of its own with `#[inline(never)]`. Without it, the compiler puts some
    /// of them in here, and then every step takes the stack of the largest one.
    pub(super) fn check_expr_full(
        &mut self,
        expr: &'a Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
        as_place: bool,
    ) -> ExprInfo {
        let path_goes_on = std::mem::take(&mut self.path_goes_on);
        let only_reads = std::mem::take(&mut self.only_reads) || as_place;
        let needs_number = std::mem::take(&mut self.needs_number);
        let written = expr.span;
        let expr = copied_by(expr).filter(|_| self.is_late_copy(&written)).unwrap_or(expr);
        let mut info = match &expr.kind {
            ExprKind::Format(parts) => self.check_format(parts, expected, expr.span),

            ExprKind::Literal(Literal::Str(_)) => self.check_quoted(expected, expr.span),

            ExprKind::Closure(closure) => self.check_closure(closure, expected, expr.span),

            ExprKind::Literal(lit) => self.check_literal(lit, false, expected, expr.span),

            ExprKind::Ident(name) => self.check_name(name, expected, expr.span),

            ExprKind::List(elems) => self.check_list_literal(elems, expected, expr.span),
            ExprKind::ArrayRepeat { value, len } => {
                self.check_array_repeat(value, len.get(), expected, expr.span)
            }
            ExprKind::Map(entries) => self.check_map_literal(entries, expected, expr.span),

            ExprKind::Unary { op, expr: inner } => {
                self.check_unary(*op, inner, expected, expr.span)
            }

            ExprKind::Binary { left, op, right } => {
                if self.sum.is_none_or(|sum| sum.span.end < expr.span.end || expr.span.start < sum.span.start) {
                    self.sum = Some(expr);
                }
                self.check_binary(left, *op, right, expected, expr.span)
            }

            ExprKind::Cast { expr: inner, ty } => {
                let dst = self.resolve_value_type(ty);
                let mut src = self.check_number(inner, inner.cast_expects(&dst));
                self.needs_value(&mut src, inner);
                if !src.ty.is_error() && !dst.is_error() && !self.is_valid_cast(&src.ty, &dst) {
                    self.cannot_cast(&src.ty, &dst, expr.span);
                }
                ExprInfo::primitive(dst)
            }

            ExprKind::Range { start, end, .. } => self.range_value(start.is_none() && end.is_none(), expr.span),

            ExprKind::Ternary { cond, then_expr, else_expr } => {
                self.check_ternary((cond, then_expr, else_expr), expected, expr.span)
            }

            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => self.check_if_expr(
                cond,
                then_branch,
                else_branch.as_deref(),
                expected,
                in_value_pos,
                expr.span,
            ),

            ExprKind::When { scrutinee, arms } => {
                self.check_when_expr(scrutinee, arms, expected, in_value_pos, expr.span)
            }

            ExprKind::Call { callee, args } => self.check_call(callee, args, expected, expr.span),

            ExprKind::Field { object, field } => {
                self.check_field_access(object, field, expected, expr.span)
            }

            ExprKind::Index { object, index } => match self.split_value(expr) {
                Some((function, types)) => self.check_function_with_types(function, &types, expected, expr.span),
                None => self.check_index(object, index, expr.span),
            },

            ExprKind::TypeArgs { object, .. } => {
                if let Some((function, types)) = self.split_value(expr) {
                    return self.check_function_with_types(function, &types, expected, expr.span);
                }
                if !self.unknown_name(object) {
                    let message = "these brackets hold types, so they can only follow something generic";
                    self.mistake("argument-form", message, expr.span);
                }
                ExprInfo::error()
            }

            ExprKind::Try(inner) => self.check_try_expr(inner, expected, expr.span),

            ExprKind::ElseValue { expr: inner, fallback } => {
                self.check_else_value(inner, fallback, expected, expr.span)
            }

            ExprKind::ElseBlock {
                expr: inner,
                binding,
                block,
            } => self.check_else_block(inner, binding.as_ref(), block, expected, in_value_pos, expr.span),

            ExprKind::Block(block) => {
                let (info, _) = self.check_block(block, expected, in_value_pos);
                info
            }

            ExprKind::Let { .. } => unreachable!("`check_if_expr` checks the `let` of an `if`"),
        };

        let branches = match expr.kind {
            ExprKind::Ternary { .. } => true,
            ExprKind::If { .. } | ExprKind::When { .. } => in_value_pos,
            _ => false,
        };
        if branches && !info.ty.is_error() && !info.ty.is_never() {
            self.findings.expr_types.insert(expr.span, info.ty.clone());
        }
        self.note_closing(&info.ty, expr.span);
        if !path_goes_on && matches!(expr.kind, ExprKind::Ident(_) | ExprKind::Field { .. }) {
            self.check_parts_available(&info, expr.span);
        }
        let is_read = |number: &Type| !as_place && (needs_number || expected.is_some_and(|wanted| wanted.in_sum() == number));
        self.read_number_if(is_read, &mut info, expr);
        if !as_place {
            self.read_place(&mut info, expr.span);
        }
        self.open_temp(&mut info, as_place);
        if self.in_json
            && matches!(expr.kind, ExprKind::Call { .. })
            && info.place.is_none()
            && !self.registry.closers(&info.ty).is_empty()
        {
            self.findings.closing.push(expr.span);
        }
        if written != expr.span {
            self.check_late_copy(written, &info);
        }
        self.copy_text_if_needed(&mut info, expected.filter(|_| !only_reads), expr);
        // A place isn't a value yet: these are the borrows on the way to it.
        if !as_place {
            self.add_views(&info.ty, &mut info.borrowed_vars);
        }
        info
    }

    /// The variable `id`, as an expression.
    pub(super) fn variable(&self, id: VarId) -> ExprInfo {
        let var = &self.vars[id];
        let place = PlaceInfo {
            root: Some(id),
            kind: PlaceKind::DirectVar,
            fields: Vec::new(),
            deep: false,
            behind: None,
            through_ref: false,
            deref_of_mut_var: false,
            deref_of_imm_var: false,
            ref_targets: Vec::new(),
            passed: Vec::new(),
            mutable: var.is_mut,
            is_const: false,
            through_immutable_ref: false,
            place_depth: var.declared_depth,
            write_depth: var.declared_depth,
            key_borrows: Vec::new(),
            closer: None,
            unions: None,
        };
        ExprInfo {
            ty: var.ty.clone(),
            value_depth: var.value_depth,
            write_depth: var.write_depth,
            borrowed_vars: var.holds_borrows.clone(),
            place: Some(place),
            ..ExprInfo::error()
        }
    }

    /// Takes the value out of a place, if `info` is one.
    pub(super) fn read_place(&mut self, info: &mut ExprInfo, span: Span) {
        if let Some(place) = info.place.clone() {
            self.check_place_not_locked(&place, false, "use", span);
            self.materialize_place_value(info);
        }
    }

    /// Checks `first[int]` or `Stack[int].map[str]` where a value goes.
    #[inline(never)]
    fn check_function_with_types(
        &mut self,
        function: &Expr,
        types: &[TypeExpr],
        expected: Option<&Type>,
        whole: Span,
    ) -> ExprInfo {
        let found = match &function.kind {
            ExprKind::Ident(name) => {
                self.check_function_value(&Ident::new(name.clone(), function.span), Some(types), expected, whole)
            }
            ExprKind::Field { object, field } => match self.named_type(object) {
                Some(Named::Type(owner)) => self.check_member_value(&owner, field, Some(types), expected, whole),
                Some(Named::Generic(owner)) => {
                    let found = self.owner_from_type(&owner, field, expected, object.span).flatten();
                    found.and_then(|owner| self.check_member_value(&owner, field, Some(types), expected, whole))
                }
                _ => None,
            },
            _ => None,
        };
        found.unwrap_or_else(ExprInfo::error)
    }

    #[inline(never)]
    pub(super) fn check_literal(
        &mut self,
        lit: &Literal,
        negated: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let unwrapped_expected = as_number(match expected {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        });

        match lit {
            Literal::Int { value, suffix } => {
                let target_int = if let Some(s) = suffix {
                    IntType::from_suffix(*s)
                } else if let Some(Type::Int(it)) = unwrapped_expected {
                    *it
                } else if expected.is_some_and(wants_json) {
                    larger_int(*value, negated)
                } else {
                    IntType::I64
                };

                let fits = if negated {
                    target_int.fits_negative(*value)
                } else {
                    target_int.fits_positive(*value)
                };

                if !fits {
                    if negated && !target_int.is_signed() {
                        self.mistake(
                            "out-of-range",
                            format!("cannot negate unsigned integer type `{}`", target_int.as_str()),
                            span,
                        );
                    } else {
                        let sign = if negated { "-" } else { "" };
                        self.mistake(
                            "out-of-range",
                            format!("integer literal `{sign}{value}` does not fit in `{}`", target_int.as_str()),
                            span,
                        );
                    }
                    return ExprInfo::error();
                }

                ExprInfo::primitive(Type::Int(target_int))
            }
            Literal::Float { single, suffix, .. } => {
                let target_float = if let Some(s) = suffix {
                    FloatType::from_suffix(*s)
                } else if let Some(Type::Float(ft)) = unwrapped_expected {
                    *ft
                } else {
                    FloatType::F64
                };
                if target_float == FloatType::F32 && !single.is_finite() {
                    self.mistake("out-of-range", "float literal is too large for `f32`", span);
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Float(target_float))
            }
            Literal::Char(c) if unwrapped_expected == Some(&Type::Int(IntType::U8)) => {
                if !c.is_ascii() {
                    self.mistake("out-of-range", letter_too_large(*c), span);
                    return ExprInfo::error();
                }
                self.findings.expr_types.insert(span, Type::Int(IntType::U8));
                ExprInfo::primitive(Type::Int(IntType::U8))
            }
            Literal::Char(_) => {
                // It can be checked twice, the first time for a `u8`.
                self.findings.expr_types.remove(&span);
                ExprInfo::primitive(Type::Char)
            }
            Literal::Str(_) => ExprInfo::primitive(Type::StrView),
            Literal::Bool(_) => ExprInfo::primitive(Type::Bool),
            Literal::None => {
                if let Some(Type::Optional(_)) = expected {
                    ExprInfo::primitive(expected.unwrap().clone())
                } else {
                    ExprInfo::primitive(Type::Optional(Box::new(Type::Unknown)))
                }
            }
        }
    }

    #[inline(never)]
    pub(super) fn check_list_literal(
        &mut self,
        elems: &'a [Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        if expected.is_some_and(wants_json) {
            return self.check_json_array(elems, span);
        }
        let exp_array = match expected {
            Some(Type::Array(inner, len)) => Some((inner.as_ref(), *len)),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::Array(inner, len) => Some((inner.as_ref(), *len)),
                _ => None,
            },
            _ => None,
        };
        if let Some((exp_elem, exp_len)) = exp_array {
            return self.check_array_literal(elems, exp_elem, exp_len, span);
        }

        let exp_elem = match expected {
            Some(Type::List(inner)) => Some(inner.as_ref()),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::List(inner) => Some(inner.as_ref()),
                _ => None,
            },
            _ => None,
        };

        if elems.is_empty() {
            let elem_ty = exp_elem.cloned().unwrap_or(Type::Unknown);
            return ExprInfo {
                ty: Type::List(Box::new(elem_ty)),
                ..ExprInfo::error()
            };
        }

        let mut inferred_elem: Option<Type> = exp_elem.cloned();
        let open = exp_elem.is_none() && self.type_is_open(expected);
        // An item with a mistake could have said what the type of a `none` after it is.
        let mut wrong = false;
        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.held();

        for (i, el) in elems.iter().enumerate() {
            let wanted = exp_elem.or(inferred_elem.as_ref().and_then(|et| known_so_far(et, Some(el))));
            let mut info = self.check_expr(el, wanted);
            self.needs_value(&mut info, el);
            if let Some(et) = inferred_elem.as_mut().filter(|_| exp_elem.is_none())
                && self.follow_next(et, &info.ty, || Values::of(&elems[..i]))
            {
                // The items so far don't point to anything any more.
                (max_depth, min_write_depth) = (0, usize::MAX);
                borrows.clear();
            }
            if let Some(et) = &inferred_elem {
                if exp_elem.is_some() || !self.none_beside_json(et, &mut info, el, Beside::InList) {
                    self.check_value_type(et, &mut info, el);
                }
            } else if info.ty.is_error() {
                wrong = true;
            } else if !open && (is_known(&info.ty) || !wrong) {
                inferred_elem = Some(self.finalize_inferred_type(&info.ty, el.span));
            }
            self.consume_value(&info, el.span);

            self.hold_argument(&info);

            max_depth = max_depth.max(info.value_depth);
            min_write_depth = min_write_depth.min(info.write_depth);
            combine_borrows(&mut borrows, self.pointers_in(info));
        }

        self.unlock_to(lock_start);
        let elem_ty = inferred_elem.unwrap_or(Type::Error);
        let _ = span;
        ExprInfo {
            ty: Type::List(Box::new(elem_ty)),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    pub(super) fn check_array_literal(
        &mut self,
        elems: &'a [Expr],
        exp_elem: &Type,
        exp_len: usize,
        span: Span,
    ) -> ExprInfo {
        if elems.len() != exp_len {
            self.mistake(
                "out-of-range",
                format!("expected fixed array of length {exp_len}, found {}", count(elems.len(), "element")),
                span,
            );
        }

        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.held();

        for el in elems {
            let mut info = self.check_expr(el, Some(exp_elem));
            self.needs_value(&mut info, el);
            self.check_value_type(exp_elem, &mut info, el);
            self.consume_value(&info, el.span);

            self.hold_argument(&info);

            max_depth = max_depth.max(info.value_depth);
            min_write_depth = min_write_depth.min(info.write_depth);
            combine_borrows(&mut borrows, self.pointers_in(info));
        }

        self.unlock_to(lock_start);
        ExprInfo {
            ty: Type::Array(Box::new(exp_elem.clone()), exp_len),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    #[inline(never)]
    pub(super) fn check_array_repeat(
        &mut self,
        value: &'a Expr,
        len: Option<usize>,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let exp_elem = match expected {
            Some(Type::Array(inner, _)) => Some(inner.as_ref()),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::Array(inner, _) => Some(inner.as_ref()),
                _ => None,
            },
            _ => None,
        };

        let mut info = self.check_expr(value, exp_elem);
        self.needs_value(&mut info, value);
        if let Some(et) = exp_elem {
            self.check_assignable_type(et, &mut info, value.span);
        }
        // A length with a mistake was reported.
        let Some(len) = len else {
            return ExprInfo::error();
        };

        let elem_ty = if let Some(et) = exp_elem {
            et.clone()
        } else if info.ty.is_error() {
            Type::Error
        } else {
            self.finalize_inferred_type(&info.ty, value.span)
        };

        if !elem_ty.is_error() && !self.registry.is_auto_copy(&elem_ty) {
            self.mistake(
                "operand-type",
                format!("array repeat `[value; {len}]` requires a copyable element type, found `{elem_ty}`"),
                span,
            );
        }

        let arr_ty = Type::Array(Box::new(elem_ty), len);
        check_array_size_limits(self.registry, &arr_ty, span, &mut self.diagnostics);

        ExprInfo {
            ty: arr_ty,
            value_depth: info.value_depth,
            write_depth: info.write_depth,
            borrowed_vars: info.borrowed_vars,
            ..ExprInfo::error()
        }
    }

    #[inline(never)]
    pub(super) fn check_map_literal(
        &mut self,
        entries: &'a [(Expr, Expr)],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        if expected.is_some_and(wants_json) {
            return self.check_json_object(entries, span);
        }
        let wanted = match expected {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };
        let (exp_k, exp_v) = match wanted {
            Some(Type::Map(k, v)) => (Some(k.as_ref()), Some(v.as_ref())),
            _ => (None, None),
        };

        if entries.is_empty() {
            return ExprInfo {
                ty: Type::Map(
                    Box::new(exp_k.cloned().unwrap_or(Type::Unknown)),
                    Box::new(exp_v.cloned().unwrap_or(Type::Unknown)),
                ),
                ..ExprInfo::error()
            };
        }

        let mut k_ty = exp_k.cloned();
        let mut v_ty = exp_v.cloned();
        let open = exp_k.is_none() && self.type_is_open(expected);
        let mut wrong = false;
        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.held();

        for (i, (k, v)) in entries.iter().enumerate() {
            let mut ki = self.check_expr(k, exp_k.or(k_ty.as_ref().and_then(|kt| known_so_far(kt, Some(k)))));
            self.needs_value(&mut ki, k);
            if let Some(kt) = k_ty.as_mut().filter(|_| exp_k.is_none()) {
                self.follow_next(kt, &ki.ty, || Values::of(entries[..i].iter().map(|(k, _)| k)));
            }
            if let Some(kt) = &k_ty {
                self.check_value_type(kt, &mut ki, k);
            } else if !ki.ty.is_error() && !open {
                let inf = self.finalize_inferred_type(&ki.ty, k.span);
                if self.registry.no_key(&inf).is_some() {
                    self.report(wrong_map_key(self.registry, &inf, v_ty.as_ref().and_then(|ty| value_to_show(ty, None)), k.span));
                }
                k_ty = Some(inf);
            }
            self.consume_value(&ki, k.span);
            self.hold_argument(&ki);

            let mut vi = self.check_expr(v, exp_v.or(v_ty.as_ref().and_then(|vt| known_so_far(vt, Some(v)))));
            self.needs_value(&mut vi, v);
            if let Some(vt) = v_ty.as_mut().filter(|_| exp_v.is_none()) {
                self.follow_next(vt, &vi.ty, || Values::of(entries[..i].iter().map(|(_, v)| v)));
            }
            if let Some(vt) = &v_ty {
                if exp_v.is_some() || !self.none_beside_json(vt, &mut vi, v, Beside::InList) {
                    self.check_value_type(vt, &mut vi, v);
                }
            } else if vi.ty.is_error() {
                wrong = true;
            } else if !open && (is_known(&vi.ty) || !wrong) {
                v_ty = Some(self.finalize_inferred_type(&vi.ty, v.span));
            }
            self.consume_value(&vi, v.span);
            self.hold_argument(&vi);

            max_depth = max_depth.max(ki.value_depth).max(vi.value_depth);
            min_write_depth = min_write_depth.min(ki.write_depth).min(vi.write_depth);
            combine_borrows(&mut borrows, self.pointers_in(ki));
            combine_borrows(&mut borrows, self.pointers_in(vi));
        }

        self.unlock_to(lock_start);
        if let Some(kt) = k_ty.as_ref().filter(|_| !entries.is_empty()) {
            self.check_key(kt, span);
        }
        ExprInfo {
            ty: Type::Map(
                Box::new(k_ty.unwrap_or(Type::Error)),
                Box::new(v_ty.unwrap_or(Type::Error)),
            ),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    #[inline(never)]
    pub(super) fn check_unary(
        &mut self,
        op: UnaryOp,
        inner: &'a Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        match op {
            UnaryOp::Neg => {
                if let ExprKind::Literal(lit @ (Literal::Int { .. } | Literal::Float { .. })) =
                    &inner.kind
                {
                    return self.check_literal(lit, true, expected, span);
                }
                let mut info = self.check_number(inner, expected.map(Type::in_sum));
                self.needs_value(&mut info, inner);
                match info.ty {
                    Type::Int(it) if it.is_signed() => ExprInfo::primitive(Type::Int(it)),
                    Type::Int(it) => {
                        self.report(Diagnostic::error(
                            format!("cannot apply unary `-` to unsigned type `{}`", it.as_str()),
                            span,
                        ).with_code("cannot-apply"));
                        ExprInfo::error()
                    }
                    Type::Float(ft) => ExprInfo::primitive(Type::Float(ft)),
                    Type::Error => ExprInfo::error(),
                    other => {
                        self.report(Diagnostic::error(format!("cannot apply unary `-` to `{other}`"), span).with_code("cannot-apply"));
                        ExprInfo::error()
                    }
                }
            }
            UnaryOp::Not => {
                let mut info = self.check_expr(inner, Some(&Type::Bool));
                self.needs_value(&mut info, inner);
                if !info.ty.is_error() && info.ty != Type::Bool {
                    self.report(Diagnostic::error(
                        format!("`!` requires `bool`, found `{}`", info.ty),
                        span,
                    ).with_code("cannot-apply"));
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
            UnaryOp::BitNot => {
                let mut info = self.check_number(inner, expected.map(Type::in_sum));
                self.needs_value(&mut info, inner);
                if !info.ty.is_error() && !info.ty.is_int() {
                    self.report(Diagnostic::error(
                        format!("`~` requires an integer, found `{}`", info.ty),
                        span,
                    ).with_code("cannot-apply"));
                    return ExprInfo::error();
                }
                ExprInfo::primitive(info.ty)
            }
            UnaryOp::Deref => {
                let mut info = self.check_place_no_lock(inner);
                self.needs_value(&mut info, inner);
                match info.ty.clone() {
                    // `&mut *f` lends it on. Nothing else can be done with what a closure pointer points at.
                    Type::Ref { mutable, inner: pointee }
                        if matches!(&*pointee, Type::Fn(f) if f.is_closure) && self.lends_closure != Some((mutable, span)) =>
                    {
                        self.report(closures::has_to_be_called(mutable, &pointee, span));
                        ExprInfo::error()
                    }
                    Type::Ref {
                        mutable,
                        inner: pointee,
                    } => {
                        let (place, ref_targets, val_depth, write_depth) =
                            self.deref_once_place(&info, mutable, inner.span);
                        ExprInfo {
                            ty: *pointee,
                            value_depth: val_depth,
                            write_depth,
                            borrowed_vars: ref_targets,
                            place: Some(place),
                            ..ExprInfo::error()
                        }
                    }
                    // `*text` is the text itself. It can only be read.
                    Type::StrView => {
                        let (place, ref_targets, val_depth, write_depth) =
                            self.deref_once_place(&info, false, inner.span);
                        ExprInfo {
                            ty: Type::Str,
                            value_depth: val_depth,
                            write_depth,
                            borrowed_vars: ref_targets,
                            place: Some(place),
                            ..ExprInfo::error()
                        }
                    }
                    Type::Optional(_) => {
                        let used = OptionalUse::Itself("dereference");
                        let mut found = self.optional_used(used, inner, &info.ty, span);
                        if self.unwraps == Some(span) {
                            // The `if let` or the `else` around it asks for the `none`.
                            let help = format!("{} is the `{}` itself, so leave out the `*`", name_of(inner), info.ty);
                            (found.help, found.change) = (Some(help), with_sign(span, inner, ""));
                        }
                        self.report(found);
                        ExprInfo::error()
                    }
                    Type::Error => ExprInfo::error(),
                    Type::CPtr { .. } => {
                        self.report(c_types::only_c_reads(self.registry, &info.ty, span));
                        ExprInfo::error()
                    }
                    // `let y = a` and then `* b`: the line gets the error that it does nothing, with `*` for the line before.
                    other if self.line_start == Some(span.start) => ExprInfo { ty: other, ..ExprInfo::error() },
                    other => {
                        self.report_made(|this| this.needs_pointer(expected, &other, inner, span));
                        ExprInfo::error()
                    }
                }
            }
            UnaryOp::Ref | UnaryOp::RefMut => {
                let mutable = op == UnaryOp::RefMut;
                self.lends_closure = Some((mutable, inner.span));
                let mut info = match pointee_expected(inner, expected) {
                    Some(ty) => {
                        let mut info = self.check_read_place(inner, &ty);
                        if matches!(&info.ty, Type::Optional(t) if **t == Type::Unknown)
                            && matches!(*ty, Type::Optional(_))
                        {
                            info.ty = ty.into_owned();
                        }
                        info
                    }
                    None => self.check_place_no_lock(inner),
                };
                self.needs_value(&mut info, inner);
                if info.ty.is_error() {
                    return ExprInfo::error();
                }
                if inner.is_part() && (is_view(&info.ty) || mutable && info.ty == Type::StrView) {
                    self.report(extra_ref(&info.ty, mutable, span));
                    return ExprInfo::error();
                }

                // In `show(&3)` for a `&Json`, nobody else has the 3. A variable needs a copy, which the program writes.
                if !mutable
                    && info.place.is_none()
                    && let Some(wanted) = pointee_expected(inner, expected).filter(|ty| wants_json(ty))
                {
                    self.check_value_type(&wanted, &mut info, inner);
                    if info.ty.is_error() {
                        return ExprInfo::error();
                    }
                }

                // `&mut "abc"` for a `&mut str`. The help makes a `str` of it, so its type is no second mistake.
                let is_new_view = info.ty == Type::StrView && info.place.is_none();
                let as_str = mutable && is_new_view && pointee_expected(inner, expected).as_deref() == Some(&Type::Str);
                if as_str {
                    info.ty = Type::Str;
                }
                let pointee_flat = !self.contains_borrow(&info.ty);
                let (depth, write_depth, borrows) = if let Some(place) = &info.place {
                    if mutable && !place.mutable {
                        self.cannot_borrow_mut(inner, Some(place), false, span);
                    }

                    self.check_place_not_locked(
                        place,
                        mutable,
                        if mutable { "mutably borrow" } else { "borrow" },
                        span,
                    );
                    if mutable
                        && place.kind == PlaceKind::DirectVar
                        && let Some(root) = place.root
                    {
                        self.check_not_pinned(root, span);
                    }

                    let mut bs = self.derive_place_borrows(place, mutable, pointee_flat, false, span);
                    if !place.through_ref && place.root.is_none() {
                        // Temporary struct/list field or element (`&Pair(a: [&text], b: 0).a`):
                        for b in self.to_new_value(&info, mutable, span) {
                            push_borrow_unique(&mut bs, b);
                        }
                    }

                    let d = if pointee_flat {
                        place.place_depth
                    } else {
                        place.place_depth.max(self.place_content_depth(place, &info))
                    };
                    let wd = if mutable { place.write_depth } else { usize::MAX };
                    (d, wd, bs)
                } else {
                    if mutable {
                        self.cannot_borrow_mut(inner, None, as_str, span);
                    }
                    (self.block_depth + 1, usize::MAX, self.to_new_value(&info, mutable, span))
                };

                let beyond = match &info.place {
                    Some(place) => self.place_content_depth(place, &info),
                    None => info.value_depth,
                };
                let out_ty = Type::make_ref(mutable, info.ty);

                ExprInfo {
                    ty: out_ty,
                    beyond_depth: Some(beyond),
                    value_depth: depth,
                    write_depth,
                    borrowed_vars: borrows,
                    place: None,
                    ..ExprInfo::error()
                }
            }
        }
    }

    /// The error for `&mut expr` at `span`, where `expr` can't change.
    /// With `as_str`, it is a `&str` where a `&mut str` is wanted.
    fn cannot_borrow_mut(&mut self, expr: &'a Expr, place: Option<&PlaceInfo>, as_str: bool, span: Span) {
        let mut found = self.cannot_change(Change::Borrow, place, span);
        if found.code == Some(CHANGED_TEMPORARY) {
            found = found.with_some_help(self.name_it_first(expr, as_str, |name| format!("`&mut {name}`")));
        }
        // `&mut x` for the `x` of a loop: with a `&mut` in the loop, `x` is the pointer itself.
        let id = place.and_then(|place| place.root).filter(|_| found.code == Some("not-mutable") && matches!(expr.kind, ExprKind::Ident(_)));
        if let Some((help, mut change)) = id.and_then(|id| self.needs_source(id, Some(expr), false)) {
            if !change.is_empty() {
                change.push((Span::new(span.start, expr.span.start), String::new()));
            }
            (found.help, found.change) = (Some(help), change);
        }
        self.report(found);
    }

    /// A comparison reads its left side in place after the right side has run (`j == eat(j)`),
    /// so whatever the left side owns or borrows must stay alive until then.
    pub(super) fn lock_compared_operand(&mut self, l: &ExprInfo, span: Span) {
        if l.ty.is_error() || l.ty.is_numeric() || matches!(l.ty, Type::Bool | Type::Char) {
            return;
        }
        let mut entries = l.borrowed_vars.clone();
        if !self.registry.is_auto_copy(&l.ty)
            && let Some(p) = &l.place
        {
            for e in self.derive_place_borrows(p, false, true, false, span) {
                push_borrow_unique(&mut entries, e);
            }
        }
        for mut entry in entries {
            entry.mutable = false;
            self.lock(entry, false);
        }
    }

    /// True for `self == other` and `*self == *other` inside `equals(&self, other)`.
    fn compares_itself(&self, left: &Expr, right: &Expr) -> bool {
        let is_param = |e: &Expr| {
            let pointer = match &e.kind {
                ExprKind::Unary { op: UnaryOp::Deref, expr } => expr,
                _ => e,
            };
            let ExprKind::Ident(name) = &pointer.kind else { return false };
            self.lookup_var(name).is_some_and(|id| self.stand_in_of(id).is_some())
        };
        let owner = self.fn_name.strip_suffix(".equals");
        owner.is_some_and(|owner| self.registry.has_equals(owner)) && is_param(left) && is_param(right)
    }

    #[inline(never)]
    pub(super) fn check_binary(
        &mut self,
        left: &'a Expr,
        op: BinaryOp,
        right: &'a Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        if op == BinaryOp::Mul
            && let ExprKind::Unary { op: UnaryOp::Deref, expr: times } = &right.kind
            && right.span.start.saturating_sub(left.span.end) <= 2
            && self.is_plain_number(times)
        {
            self.report_made(|this| this.no_power(left, times, span));
            return ExprInfo::error();
        }
        let is_arith_or_bit = matches!(
            op,
            BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr
        );
        let left_expected = if is_arith_or_bit {
            expected.map(Type::in_sum)
        } else if matches!(op, BinaryOp::And | BinaryOp::Or) {
            Some(&Type::Bool)
        } else {
            None
        };

        // `n == &3` compares two pointers, and there `n` stays one.
        let compares_pointers = matches!(op, BinaryOp::Eq | BinaryOp::NotEq) && (is_lent(left) || is_lent(right));
        let is_equality = is_equality(op);
        let (mut l, mut r) = if left_expected.is_none()
            && (takes_other_type(left) && !takes_other_type(right) || is_equality && self.is_json_on_the_right(left, right))
        {
            let mut r = self.check_number(right, None);
            if is_equality && let Some(mut l) = self.check_json_beside(left, right, &mut r) {
                return self.check_operands(op, (left, &mut l), (right, &mut r), span);
            }
            let l_exp = if !r.ty.is_error() && r.ty.is_numeric() {
                Some(&r.ty)
            } else {
                None
            };
            let l = self.check_expr(left, l_exp);
            (l, r)
        } else {
            let mut l = self.check_operand(left, left_expected, !compares_pointers);
            if is_equality && let Some(mut r) = self.check_json_beside(right, left, &mut l) {
                return self.check_operands(op, (left, &mut l), (right, &mut r), span);
            }
            let right_expected = match op {
                BinaryOp::And | BinaryOp::Or => Some(&Type::Bool),
                _ if !l.ty.is_error() && l.ty != Type::Unknown => Some(&l.ty),
                _ => left_expected,
            };
            let lock_start = self.held();
            if matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::NotEq
                    | BinaryOp::Lt
                    | BinaryOp::LtEq
                    | BinaryOp::Gt
                    | BinaryOp::GtEq
            ) {
                self.lock_compared_operand(&l, left.span);
            }
            let r = match op {
                BinaryOp::And | BinaryOp::Or if can_change_variables(right) => {
                    self.check_sometimes(|me| me.check_operand(right, right_expected, true))
                }
                _ => self.check_operand(right, right_expected, !compares_pointers),
            };
            self.unlock_to(lock_start);
            (l, r)
        };
        self.check_operands(op, (left, &mut l), (right, &mut r), span)
    }

    /// The value of `left op right`, after both sides were checked. This is apart from `check_binary`, which calls itself for
    /// every part of a long sum.
    #[inline(never)]
    fn check_operands(
        &mut self,
        op: BinaryOp,
        (left, l): (&'a Expr, &mut ExprInfo),
        (right, r): (&'a Expr, &mut ExprInfo),
        span: Span,
    ) -> ExprInfo {
        self.needs_value(l, left);
        self.needs_value(r, right);

        if l.ty.is_error() || r.ty.is_error() {
            return ExprInfo::error();
        }
        self.fit_numbers(left, l, &r.ty);
        // `"GET" == line[..3]`
        if r.ty == bytes_view() && matches!(left.kind, ExprKind::Literal(Literal::Str(_))) {
            *l = self.check_quoted(Some(&r.ty), left.span);
        }

        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                if !l.ty.is_numeric() || l.ty != r.ty {
                    self.report(self.cannot_apply(op, (&l.ty, left), (&r.ty, right), span));
                    return ExprInfo::error();
                }
                ExprInfo::primitive(l.ty.clone())
            }
            BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Shl | BinaryOp::Shr => {
                if !l.ty.is_int() || l.ty != r.ty {
                    self.report(self.cannot_apply(op, (&l.ty, left), (&r.ty, right), span));
                    return ExprInfo::error();
                }
                ExprInfo::primitive(l.ty.clone())
            }
            BinaryOp::Eq | BinaryOp::NotEq => {
                if matches!(
                    (&l.ty, &r.ty),
                    (Type::Optional(a), Type::Optional(b)) if **a == Type::Unknown && **b == Type::Unknown
                ) {
                    self.report(Diagnostic::error("both sides are `none`, so there is nothing to compare", span).with_code("cannot-infer"));
                    return ExprInfo::error();
                }
                let compat = l.ty == r.ty
                    || (l.ty.is_text() && r.ty.is_text())
                    || matches!((&l.ty, &r.ty), (Type::Optional(_), Type::Optional(inner)) if **inner == Type::Unknown)
                    || matches!((&l.ty, &r.ty), (Type::Optional(inner), Type::Optional(_)) if **inner == Type::Unknown);
                if !compat {
                    self.report(self.cannot_compare(op, (&l.ty, left), (&r.ty, right), span));
                    return ExprInfo::error();
                }
                let is_none = |e: &Expr| matches!(e.kind, ExprKind::Literal(Literal::None));
                for (side, other) in [(left, right), (right, left)] {
                    if is_none(other) {
                        self.asks_for_none(side);
                    }
                }
                if !is_none(left) && !is_none(right) {
                    let compared = self.registry.compared(&l.ty);
                    if let Some(name) = &compared.unknown {
                        let found = self.unknown_compared(name, &format!("cannot compare two `{}`", l.ty), span);
                        self.report(found);
                        return ExprInfo::error();
                    }
                    if compared.has_function {
                        let message =
                            format!("cannot compare `{}` with `{}`: functions cannot be compared", l.ty, op.as_str());
                        let is_pointer = matches!(l.ty, Type::Ref { .. }) && !is_view(&l.ty);
                        let help = same_place_instead(left, right).filter(|_| is_pointer);
                        self.report(Diagnostic::error(message, span).with_code("cannot-compare").with_some_help(help));
                        return ExprInfo::error();
                    }
                    if self.compares_itself(left, right) {
                        let message = "`equals` calls itself directly, which would loop forever";
                        let found = Diagnostic::error(message, span)
                            .with_code("endless-equals")
                            .with_note("`==` between two pointers compares the values that they point at")
                            .with_help(
                                "compare the fields instead. To ask whether both are the same value in memory, write \
                                 `same_place(self, other)`",
                            );
                        self.report(found);
                        return ExprInfo::error();
                    }
                    self.use_compared(compared, span);
                }
                ExprInfo::primitive(Type::Bool)
            }
            BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                let same = l.ty == r.ty && (l.ty.is_numeric() || l.ty == Type::Char || l.ty == bytes_view());
                let both_text = l.ty.is_text() && r.ty.is_text();
                if !same && !both_text {
                    self.report(self.cannot_compare(op, (&l.ty, left), (&r.ty, right), span));
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
            BinaryOp::And | BinaryOp::Or => {
                if l.ty != Type::Bool || r.ty != Type::Bool {
                    self.report(Diagnostic::error(
                        format!(
                            "logical `{}` requires `bool` operands, found `{}` and `{}`",
                            op.as_str(),
                            l.ty,
                            r.ty
                        ),
                        span,
                    ).with_code("cannot-apply"));
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
        }
    }

    /// Only primitive scalar casts are permitted (`as` can never duplicate non-copy values or forge references/chars).
    pub(super) fn is_valid_cast(&self, src: &Type, dst: &Type) -> bool {
        matches!(
            (src, dst),
            (Type::Int(_) | Type::Float(_), Type::Int(_) | Type::Float(_))
                | (Type::Char, Type::Int(_) | Type::Char)
                | (Type::Int(IntType::U8), Type::Char)
                | (Type::Bool, Type::Int(_) | Type::Bool)
        )
    }

    #[inline(never)]
    pub(super) fn check_if_expr(
        &mut self,
        cond: &'a Expr,
        then_branch: &'a Block,
        else_branch: Option<&'a ElseBranch>,
        expected: Option<&Type>,
        expect_value: bool,
        span: Span,
    ) -> ExprInfo {
        let open = self.temp_count;
        let mut kept = self.if_let_variable(cond, else_branch);
        // In `if let x = o { .. }`, `o` only moves if there is something in it.
        let empty = kept.as_ref().and_then(|kept| kept.empty.clone());
        let is_let = kept.is_some();
        let error = kept.as_mut().and_then(|kept| kept.error.take().map(|error| (kept.info.ty.clone(), error, kept.value)));
        let has_error = error.is_some();
        if kept.is_none() {
            let mut c = self.check_expr(cond, Some(&Type::Bool));
            self.needs_value(&mut c, cond);
            self.close_temps(open);
            if !c.ty.is_error() && !c.ty.is_never() && c.ty != Type::Bool {
                self.wrong_condition("`if` condition", &c.ty, cond);
            }
        }

        let mut snap = self.snapshot_vars();
        let base_len = snap.len();
        // Condition is finished and sibling `else` branch cannot run while in `then_branch`.
        self.skip_spans.push(span);
        let (mut then_info, then_div) = match kept {
            None => self.check_block(then_branch, expected, expect_value),
            Some(kept) => {
                let temps = self.open_temps.clone();
                let found = self.check_block_with(kept, then_branch, expected, expect_value);
                self.close_temps(open);
                // The new values made for `value` close before `else`.
                self.open_temps = temps;
                found
            }
        };
        self.skip_spans.pop();
        let after_then = self.snapshot_vars();

        if let Some((id, var)) = empty {
            snap[id] = var;
        }
        self.restore_vars(snap);
        let error = error.and_then(|(ty, error, value)| {
            let then = Some(&then_info.ty).filter(|_| expect_value);
            self.error_for_else((ty, error), value, then_branch, then, else_branch)
        });
        let has_error_left = error.is_some();
        // The error can point into the new values made for `value`. Then they stay until the end of the block that has it.
        let is_named = matches!(else_branch, Some(ElseBranch::Named(..)));
        if !(is_named && error.is_some()) {
            self.close_temps(open);
        }
        let other = match else_branch {
            Some(ElseBranch::If(nested)) => Some(nested),
            Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => value_of(block),
            None => None,
        };
        let branch_exp = if expect_value && !then_div {
            // Branches that come after another `if` can still say that a number is needed, not a `&mut int`.
            let is_open = |ty: &Type| is_gone_after_block(ty, other) || matches!(else_branch, Some(ElseBranch::If(_))) && is_changing_number(ty);
            first_known(expected, &then_info.ty, other).filter(|ty| expected.is_some() || !is_open(ty))
        } else {
            expected
        };
        let (mut else_info, else_div) = match else_branch {
            Some(ElseBranch::Block(b)) => {
                self.skip_spans.push(span);
                let res = self.check_block(b, branch_exp, expect_value);
                self.skip_spans.pop();
                res
            }
            Some(ElseBranch::Named(name, b)) => {
                if !is_let && self.failed_condition != Some(span) {
                    self.no_error_for_name("a condition", name, b);
                }
                self.skip_spans.push(span);
                let res = self.check_block_with_error(Some((name, error)), b, branch_exp, expect_value);
                self.skip_spans.pop();
                self.close_temps(open);
                res
            }
            Some(ElseBranch::If(nested)) => {
                // Skip the finished outer condition and `then_branch`, but keep `nested`'s own
                // condition visible while checking `nested.cond`.
                self.skip_spans.push(cond.span);
                self.skip_spans.push(then_branch.span);
                let info = self.check_expr_with_mode(nested, branch_exp, expect_value);
                self.skip_spans.pop();
                self.skip_spans.pop();
                let div = info.diverges;
                (info, div)
            }
            None => {
                if expect_value {
                    if !has_error {
                        self.needs_else(span);
                    }
                    self.merge_two_branches(base_len, after_then, then_div, self.snapshot_vars(), false);
                    return ExprInfo::error();
                }
                (ExprInfo::void(), false)
            }
        };
        if let Some(other) = else_branch.filter(|_| has_error_left && !else_div) {
            self.hides_error(other);
        }
        let after_else = self.snapshot_vars();

        self.merge_two_branches(base_len, after_then, then_div, after_else, else_div);

        if then_div && else_div {
            return ExprInfo::never();
        }
        if !expect_value {
            return ExprInfo::void();
        }
        self.arm_becomes_json(expected, &mut then_info, value_of(then_branch));
        if let Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) = else_branch {
            self.arm_becomes_json(expected, &mut else_info, value_of(block));
        }
        self.follow_as_value(&mut then_info, &else_info.ty, expected, || Values::of(value_of(then_branch)));
        self.merge_branch_expr_infos(then_info, else_info, expected, span)
    }

    /// The variable of `if let x = value { .. }`, if that is the condition. It gets what `x` gets in
    /// `let x = value else { .. }`.
    fn if_let_variable(&mut self, cond: &'a Expr, other: Option<&'a ElseBranch>) -> Option<IfLet<'a>> {
        let ExprKind::Let { mutable, name, ty, value } = &cond.kind else {
            return None;
        };
        let annotated = ty.as_ref().map(|t| self.resolve_value_type(t));
        if let Some(ty) = ty {
            self.with_type.insert(name.span, ty.span);
        }
        let empty = self.empty_variable(value);
        let way = Unwrap::If { name, other };
        let (mut info, error, is_right) = self.unwrap_else_scrutinee_with_err(value, way, annotated.as_ref(), cond.span);
        if let Some(wanted) = &annotated {
            self.read_unwrapped(wanted, &mut info);
        }
        let ty = match &annotated {
            Some(wanted) if is_right => {
                let (first, given) = (self.diagnostics.len(), info.ty.clone());
                let found = self.check_value_type(wanted, &mut info, value);
                self.convert_in_block(first, name, &given, wanted);
                found
            }
            Some(wanted) => wanted.clone(),
            None if is_right => self.finalize_inferred_type(&info.ty, value.span),
            None => Type::Error,
        };
        self.consume_value(&info, value.span);
        Some(IfLet { name, mutable: *mutable, ty, value, info, empty, error })
    }

    /// If `value` is a variable with a `T?`: that variable as it is after the `else` of `value else ..`. It is `none`
    /// there, so nothing was taken out of it, and it holds no pointers.
    fn empty_variable(&self, value: &Expr) -> Option<(VarId, SharedVar)> {
        let ExprKind::Ident(name) = &value.kind else {
            return None;
        };
        let id = self.lookup_var(name)?;
        let is_optional = matches!(self.vars[id].ty, Type::Optional(_));
        is_optional.then(|| (id, SharedVar::new(VarInfo { holds_borrows: Vec::new(), ..VarInfo::clone(&self.vars[id]) })))
    }

    /// Checks the first block of `if let x = value { .. }`, with `x` in it.
    fn check_block_with(
        &mut self,
        kept: IfLet<'a>,
        block: &'a Block,
        expected: Option<&Type>,
        expect_value: bool,
    ) -> (ExprInfo, bool) {
        let IfLet { name, mutable, ty, value, info, .. } = kept;
        self.push_scope();
        let first_var = self.vars.len();
        let write_depth = match self.registry.mut_ref_inner_types(&ty).is_empty() {
            true => self.block_depth,
            false => info.write_depth.min(self.block_depth),
        };
        let depth = info.value_depth;
        let mut holds = self.pointers_in(info);
        dedup_borrows(&mut holds);
        self.define_var(name, ty, mutable, depth, write_depth, holds);
        self.first_values.insert(name.span, value);
        self.taken_from.insert(name.span, TakenFrom { value, body: block, origin: Origin::IfLet });

        let (info, diverges) = self.check_block(block, expected, expect_value);
        if !diverges {
            // The value can't point into the variable either.
            if expect_value && info.value_depth >= self.block_depth {
                let source = self.short_lived_source(&info.borrowed_vars, self.block_depth - 1);
                self.block_borrows_local(source, block.span);
            }
            self.leave(first_var, &info.borrowed_vars, Way::End, block.span);
        }
        self.pop_scope();
        (info.leave_block(first_var), diverges)
    }

    #[inline(never)]
    pub(super) fn check_when_expr(
        &mut self,
        scrutinee: &'a Expr,
        arms: &'a [WhenArm],
        expected: Option<&Type>,
        expect_value: bool,
        span: Span,
    ) -> ExprInfo {
        let mut scr_info = self.check_place_no_lock(scrutinee);
        self.needs_value(&mut scr_info, scrutinee);
        if scr_info.ty.is_error() && self.kind != BodyKind::Alone {
            return ExprInfo::error();
        }
        if arms.is_empty() {
            self.mistake("missing-cases", "`when` expression must have at least one arm", span);
            return ExprInfo::error();
        }

        if scr_info.ty.points_at_optional() {
            self.keep_temp(&mut scr_info);
            scr_info = self.behind_pointers(&scr_info, scrutinee.span);
        }
        if scr_info.ty == Type::Optional(Box::new(Type::Unknown)) {
            let found = Diagnostic::error("this is always `none`", scrutinee.span).with_code("always-none");
            self.report(found.with_help("use only what the arm for `none` does"));
            return ExprInfo::error();
        }
        self.reject_open_none(&scr_info.ty, scrutinee.span, NONE_NEEDS_TYPE);

        let (enum_name, borrowed_mut) = match &scr_info.ty {
            Type::Enum(name) => (Some(name.clone()), None),
            Type::Ref { mutable, inner } => match inner.as_ref() {
                Type::Enum(name) => (Some(name.clone()), Some(*mutable)),
                _ => (None, Some(*mutable)),
            },
            _ => (None, None),
        };

        let mut covered_variants: HashMap<String, Span> = HashMap::new();
        let mut covered_bools = (false, false);
        let mut values = ConstArms::default();
        let mut has_wildcard = false;

        // Matching an owned enum by value that binds any non-copy payload field moves the enum.
        let mut moved_scrutinee = false;
        // Which arms leave the value where it is, because they take nothing out of it, and what they leave.
        let mut leaves: Vec<Option<Left>> = arms.iter().map(|_| None).collect();
        if let Some(ename) = &enum_name
            && borrowed_mut.is_none()
            && let Some(edef) = self.registry.enums.get(ename)
        {
            leaves = arms.iter().enumerate().map(|(i, arm)| self.left_by(arm, &arms[..i], edef)).collect();
            if leaves.iter().any(Option::is_none) {
                let place = scr_info.place.as_ref().filter(|place| !place.through_ref);
                let kept = place.and_then(|place| place.root).map(|root| (root, self.vars[root].clone()));
                for left in leaves.iter_mut().flatten() {
                    left.variable.clone_from(&kept);
                    if left.holds_nothing
                        && scr_info.place.as_ref().is_some_and(|place| place.kind == PlaceKind::DirectVar)
                        && let Some((_, var)) = &mut left.variable
                    {
                        var.holds_borrows.clear();
                    }
                }
                self.keep_temp(&mut scr_info);
                self.consume_value(&scr_info, scrutinee.span);
                moved_scrutinee = true;
            }
        }
        if !moved_scrutinee
            && let Some(p) = &scr_info.place
        {
            let need_mut = borrowed_mut == Some(true);
            self.check_place_not_locked(p, need_mut, "match on", scrutinee.span);
        }

        // Look through the pointer once, before any arm defines a variable. This releases the borrows
        // of variables that aren't used later, and the uses in an arm's body aren't seen from here.
        let behind = if borrowed_mut.is_some() {
            self.auto_deref_place(&scr_info, scrutinee.span).1
        } else {
            None
        };
        let snap = self.snapshot_vars();
        let mut arm_states: Vec<(Vec<SharedVar>, bool)> = Vec::new();
        let mut merged_info: Option<ExprInfo> = None;

        for (i, (arm, left)) in arms.iter().zip(&leaves).enumerate() {
            self.restore_vars(snap.clone());
            self.push_scope();
            let first_var = self.vars.len();
            let open = self.temp_count;
            if moved_scrutinee && let Some(left) = left {
                match &left.variable {
                    Some((id, var)) => self.vars[*id] = var.clone(),
                    None if left.closing.is_empty() => {}
                    // A new value closes after the arm.
                    None => {
                        let types = left.closing.clone();
                        self.close_later(ClosingValue { types, ..ClosingValue::new(&scr_info) });
                    }
                }
            }
            self.check_pattern_names(arm);

            for (side, pattern) in arm.patterns().enumerate() {
                match pattern {
                    Pattern::Wildcard(_) => {
                        has_wildcard = true;
                    }
                    Pattern::Literal {
                        neg,
                        lit,
                        span: pspan,
                    } => {
                        let pat_target = scr_info.ty.compared_in_when();
                        self.note_arm(&mut values, pattern, pat_target);
                        if matches!(lit, Literal::None) {
                            if !matches!(scr_info.ty, Type::Optional(_)) {
                                let message =
                                    format!("`none` pattern cannot match non-optional type `{}`", scr_info.ty);
                                self.report(Diagnostic::error(message, *pspan).with_code("pattern-type"));
                            }
                        } else {
                            let lit_info = self.check_literal(lit, *neg, Some(pat_target), *pspan);
                            // A `when` only compares a text, so a `str` needs no `&` here.
                            let is_text = lit_info.ty == Type::StrView && (*pat_target == Type::Str || is_bytes(pat_target));
                            if !lit_info.ty.is_error() && lit_info.ty != *pat_target && !is_text {
                                let message = format!(
                                    "pattern type `{}` does not match `when` scrutinee `{}`",
                                    lit_info.ty, scr_info.ty
                                );
                                self.report(Diagnostic::error(message, *pspan).with_code("pattern-type"));
                            }
                            if let Literal::Bool(b) = lit {
                                if *b {
                                    covered_bools.0 = true;
                                } else {
                                    covered_bools.1 = true;
                                }
                            }
                        }
                    }
                    Pattern::Range { .. } => {
                        // One mistake is enough.
                        has_wildcard |= !self.check_range_arm(pattern, &scr_info.ty, &mut values);
                    }
                    Pattern::Variant { bindings, .. } if enum_name.is_none() => {
                        if let Some(value) = self.check_const_arm(pattern, &scr_info.ty, &mut values) {
                            covered_bools.0 |= value;
                            covered_bools.1 |= !value;
                        }
                        // One mistake is enough.
                        has_wildcard |= !self.is_constant(pattern);
                        for b in bindings {
                            self.define_unknown(b);
                        }
                    }
                    Pattern::Variant {
                        module,
                        qualifier,
                        name,
                        bindings,
                        constant: _,
                        span: pspan,
                    } => {
                        if let Some(module) = module {
                            let name = &module.name;
                            self.mistake(
                                "unknown-type",
                                format!("cannot find import `{name}` in this file"),
                                module.span,
                            );
                        }
                        if let Some(ename) = &enum_name {
                            if let Some(q) = qualifier
                                && q.name != REPORTED
                                && q.name != self.registry.declared_name(ename)
                            {
                                self.mistake(
                                    "pattern-type",
                                    format!("pattern qualifier `{}` does not match enum `{ename}`", q.name),
                                    q.span,
                                );
                            }
                            let registry = self.registry;
                            if let Some(edef) = registry.enums.get(ename) {
                                if let Some(vdef) = edef.variants.iter().find(|v| v.name == name.name) {
                                    if let Some(first) = covered_variants.insert(name.name.clone(), *pspan) {
                                        let message = format!("there are two arms for `{}`", name.name);
                                        let found = Diagnostic::error(message, *pspan)
                                            .with_code("duplicate")
                                            .with_label(first, "first arm here");
                                        self.report(found);
                                    }
                                    if bindings.len() != vdef.fields.len() {
                                        let fields = count(vdef.fields.len(), "field");
                                        let message =
                                            format!("`{ename}.{}` has {fields}, found {}", name.name, bindings.len());
                                        self.report(Diagnostic::error(message, *pspan).with_code("field-count"));
                                    } else {
                                        // An arm that leaves the value where it is needs no variable for `_`.
                                        let named = |b: &Ident| left.is_none() || b.name != "_";
                                        let fields = bindings.iter().zip(&vdef.fields);
                                        for (b, (_, fty, _)) in fields.filter(|(b, _)| named(b)) {
                                            let is_copy = match borrowed_mut {
                                                Some(true) => false,
                                                Some(false) => self.copies_item(fty, b.span),
                                                None => self.registry.is_auto_copy(fty),
                                            };
                                            let f_flat = !self.contains_borrow(fty);
                                            let (bind_ty, bind_depth, bind_write_depth, mut bind_borrows) =
                                                if is_copy {
                                                    if f_flat {
                                                        (fty.clone(), 0, usize::MAX, Vec::new())
                                                    } else if borrowed_mut.is_some() {
                                                        let (cb, cd, cw) = self
                                                            .collect_content_borrows(
                                                                &scr_info.borrowed_vars,
                                                                None,
                                                                scr_info.value_depth,
                                                                false,
                                                            );
                                                        let d = if cb.is_empty()
                                                            && scr_info.borrowed_vars.is_empty()
                                                        {
                                                            scr_info.beyond_depth.unwrap_or(scr_info.value_depth)
                                                        } else {
                                                            cd
                                                        };
                                                        (fty.clone(), d, cw, cb)
                                                    } else {
                                                        (
                                                            fty.clone(),
                                                            scr_info.value_depth,
                                                            usize::MAX,
                                                            scr_info.borrowed_vars.clone(),
                                                        )
                                                    }
                                                } else if let Some(is_mut) = borrowed_mut {
                                                    let mut bs = Vec::new();
                                                    if let Some(p) = &scr_info.place {
                                                        if p.kind == PlaceKind::DirectVar
                                                            && !p.through_ref
                                                        {
                                                            if is_mut
                                                                && let Some(r) = p.root
                                                            {
                                                                push_borrow_unique(
                                                                    &mut bs,
                                                                    BorrowEntry {
                                                                        target: r,
                                                                        fields: Vec::new(),
                                                                        deep: true,
                                                                        flat: f_flat,
                                                                        from_mut_reborrow: true,
                                                                        through: false,
                                                                        several: false,
                                                                        came_in: None,
                                                                        in_new: 0,
                                                                        new_value: None,
                                                                        held_in: None,
                                                                        only_mut: false,
                                                                        assumed: None,
                                                                        mutable: true,
                                                                        span: b.span,
                                                                    },
                                                                );
                                                            }
                                                            for sb in &scr_info.borrowed_vars {
                                                                push_borrow_unique(
                                                                    &mut bs,
                                                                    sb.sub(
                                                                        &[],
                                                                        true,
                                                                        f_flat,
                                                                        is_mut,
                                                                        b.span,
                                                                    ),
                                                                );
                                                            }
                                                        } else if let Some(dp) = &behind {
                                                            for sb in self.derive_place_borrows(
                                                                dp, is_mut, f_flat, true, b.span,
                                                            ) {
                                                                push_borrow_unique(&mut bs, sb);
                                                            }
                                                        }
                                                    } else {
                                                        for sb in &scr_info.borrowed_vars {
                                                            push_borrow_unique(
                                                                &mut bs,
                                                                sb.sub(
                                                                    &[],
                                                                    true,
                                                                    f_flat,
                                                                    is_mut,
                                                                    b.span,
                                                                ),
                                                            );
                                                        }
                                                    }
                                                    let bt = Type::make_ref(is_mut, fty.clone());
                                                    (bt, scr_info.value_depth, scr_info.write_depth, bs)
                                                } else {
                                                    let (bd, bwd, bs) = if f_flat {
                                                        (0, usize::MAX, Vec::new())
                                                    } else {
                                                        (
                                                            scr_info.value_depth,
                                                            scr_info.write_depth.min(self.block_depth),
                                                            scr_info.borrowed_vars.clone(),
                                                        )
                                                    };
                                                    (fty.clone(), bd, bwd, bs)
                                                };
                                            dedup_borrows(&mut bind_borrows);
                                            // `A(n) | B(n)`: the same variable, with what it can point at on either side.
                                            if side > 0
                                                && b.name != "_"
                                                && let Some(known) = self.lookup_var(&b.name).filter(|id| *id >= first_var)
                                            {
                                                if !self.vars[known].ty.is_error() && self.vars[known].ty != bind_ty {
                                                    let first = &self.vars[known];
                                                    let message = format!("`{}` is `{}` before the `|` and `{bind_ty}` here", b.name, first.ty);
                                                    self.report(Diagnostic::error(message, b.span).with_code("pattern-type"));
                                                }
                                                self.add_views(&bind_ty, &mut bind_borrows);
                                                let var = &mut self.vars[known];
                                                var.value_depth = var.value_depth.max(bind_depth);
                                                var.write_depth = var.write_depth.min(bind_write_depth);
                                                for borrow in bind_borrows {
                                                    push_borrow_unique(&mut var.holds_borrows, borrow);
                                                }
                                                continue;
                                            }
                                            self.define_var(
                                                b,
                                                bind_ty,
                                                false,
                                                bind_depth,
                                                bind_write_depth,
                                                bind_borrows,
                                            );
                                            let from = TakenFrom { value: scrutinee, body: &arm.body, origin: Origin::When };
                                            self.taken_from.insert(b.span, from);
                                        }
                                    }
                                } else {
                                    let found = self.no_variant(ename, &name.name, *pspan);
                                    self.report(found);
                                }
                            }
                        }
                    }
                }
            }

            let value = value_of(&arm.body);
            let known = merged_info.as_ref().and_then(|m| known_so_far(&m.ty, value));
            let arm_exp = expected.or(known.filter(|ty| !is_gone_after_block(ty, value)));
            self.skip_spans.push(span);
            let (arm_info, arm_div) = self.check_block(&arm.body, arm_exp, expect_value);
            // The names in the pattern are in a scope around the block, and go away with it. A new value that
            // the `when` is over is as deep as they are, but stays, so only a pointer to one of them counts.
            if expect_value
                && !arm_div
                && arm_info.value_depth >= self.block_depth
                && let Some(source) = self.short_lived_source(&arm_info.borrowed_vars, self.block_depth - 1)
            {
                self.block_borrows_local(Some(source), arm.body.span);
            }
            if !arm_div {
                self.leave(first_var, &arm_info.borrowed_vars, Way::End, arm.span);
            }
            self.skip_spans.pop();
            self.pop_scope();
            self.close_temps(open);
            arm_states.push((self.snapshot_vars(), arm_div));

            if expect_value && !arm_div {
                let mut arm_info = arm_info.leave_block(first_var);
                self.arm_becomes_json(expected, &mut arm_info, value);
                merged_info = Some(match merged_info {
                    None => arm_info,
                    Some(mut prev) => {
                        let before = || Values::of(arms[..i].iter().filter_map(|arm| value_of(&arm.body)));
                        self.follow_as_value(&mut prev, &arm_info.ty, expected, before);
                        self.merge_branch_expr_infos(prev, arm_info, expected, arm.span)
                    }
                });
            }
        }

        // Exhaustiveness check.
        let has_none = values.seen.has_none();
        let has_all_numbers = values.seen.has_all_of(scr_info.ty.compared_in_when());
        has_wildcard |= has_all_numbers && (has_none || !matches!(scr_info.ty, Type::Optional(_)));
        let covers_optional = covered_bools == (true, true) && has_none;
        if values.has_c {
            self.findings.c_arms.push(values.all);
        }
        if let Some(ename) = &enum_name
            && !has_wildcard
            && let Some(edef) = self.registry.enums.get(ename)
        {
            if edef.variants.iter().any(|v| !covered_variants.contains_key(&v.name)) {
                self.missing_variants(ename, &covered_variants, span);
            }
        } else if *scr_info.ty.behind_pointers() == Type::Bool && !has_wildcard && !(covered_bools.0 && covered_bools.1)
        {
            self.missing_bool(span);
        } else if enum_name.is_none() && *scr_info.ty.behind_pointers() != Type::Bool && !has_wildcard && !covers_optional {
            self.not_exhaustive(&scr_info.ty, &values.seen, has_none, span);
        }

        let left = leaves.iter().flatten().filter(|left| moved_scrutinee && left.variable.is_none());
        let types: Vec<Type> = left.flat_map(|left| &left.closing).cloned().collect();
        if !types.is_empty() {
            self.close_later(ClosingValue { types, ..ClosingValue::new(&scr_info) });
        }

        let all_diverge = arm_states.iter().all(|(_, d)| *d);
        self.merge_many_branches(snap, arm_states);

        if all_diverge {
            ExprInfo::never()
        } else if expect_value {
            merged_info.unwrap_or_else(ExprInfo::void)
        } else {
            ExprInfo::void()
        }
    }

    /// Reports the variants of the enum `ename` that no arm has.
    #[cold]
    #[inline(never)]
    fn missing_variants(&mut self, ename: &str, covered: &HashMap<String, Span>, span: Span) {
        let missing: Vec<(&str, Span)> = self.registry.enums[ename]
            .variants
            .iter()
            .filter(|v| !covered.contains_key(&v.name))
            .map(|v| (v.name.as_str(), v.span))
            .collect();
        let names = listed(&missing.iter().map(|(name, _)| *name).collect::<Vec<_>>());
        let message = format!("`when` does not cover every variant of `{ename}`");
        let mut found = Diagnostic::error(message, span)
            .with_code("missing-variants")
            .with_primary_label(format!("missing {names}"));
        let arms = if missing.len() == 1 { "an arm" } else { "arms" };
        if missing.len() <= 3 {
            for (_, variant) in missing {
                found = found.with_label(variant, "not handled");
            }
            found = found.with_help(format!("add {arms} for {names}, or add a `_` arm to match the rest"));
        } else {
            let declared = self.registry.declared_name(ename);
            let declared = self.registry.type_places.get(declared).copied().unwrap_or_default();
            found = found
                .with_label(declared, "defined here")
                .with_help("add arms for the missing variants, or add a `_` arm to match the rest");
        }
        self.report(found);
    }

    /// Reports a `when` over a `bool` that has only one of the two.
    #[cold]
    #[inline(never)]
    fn missing_bool(&mut self, span: Span) {
        let found = Diagnostic::error("`when` on `bool` does not cover both `true` and `false`", span)
            .with_code("missing-cases")
            .with_help("add the missing branch, or add a `_` arm");
        self.report(found);
    }

    /// Reports that the arms don't have every value of a `ty`.
    #[cold]
    #[inline(never)]
    fn not_exhaustive(&mut self, ty: &Type, seen: &Seen, has_none: bool, span: Span) {
        let found = Diagnostic::error(format!("`when` on `{ty}` is not exhaustive"), span)
            .with_code("missing-cases")
            .with_help("add a `_` arm to match the rest");
        let is_none_missing = matches!(ty, Type::Optional(_)) && !has_none;
        self.report(match seen.few_missing(ty.compared_in_when(), is_none_missing) {
            Some(missing) => found.with_primary_label(format!("missing {}", listed(&missing.iter().map(String::as_str).collect::<Vec<_>>()))),
            None => found,
        });
    }

    /// Notes the value or the range of an arm in a `when` over a `ty`, and reports it if earlier arms have all of it.
    fn note_arm(&mut self, values: &mut ConstArms, pattern: &Pattern, ty: &Type) {
        let span = pattern.span();
        let Some(value) = arm_numbers::value_of(pattern, ty, &self.registry.consts) else { return };
        if let Some(found) = values.seen.add(&value, ty, span) {
            self.report(found);
        }
        values.all.push(ConstArm { value, span });
    }

    /// Checks an arm such as `'0'..='9'` in a `when` over a value of the type `ty`. False if there is a mistake in it.
    fn check_range_arm(&mut self, pattern: &Pattern, ty: &Type, values: &mut ConstArms) -> bool {
        let Pattern::Range { start, end, with_last, span } = pattern else { return true };
        let wanted = ty.compared_in_when();
        if wanted.is_error() {
            return false;
        }
        if arm_numbers::all_of(wanted).is_none() {
            let message = format!("a range in a `when` is for whole numbers and letters, but this one is about `{ty}`");
            let found = Diagnostic::error(message, *span).with_code("pattern-type");
            let help = matches!(wanted, Type::Float(_)).then_some("compare with `>=` and `<=` in an `if`");
            self.report(match help {
                Some(help) => found.with_help(help),
                None => found,
            });
            return false;
        }
        let before = self.diagnostics.len();
        for end in [&**start, &**end] {
            match end {
                Pattern::Literal { neg, lit, span } => {
                    let info = self.check_literal(lit, *neg, Some(wanted), *span);
                    if !info.ty.is_error() && info.ty != *wanted {
                        let message = format!("pattern type `{}` does not match `when` scrutinee `{ty}`", info.ty);
                        self.report(Diagnostic::error(message, *span).with_code("pattern-type"));
                    }
                }
                _ => {
                    let mut only_this = ConstArms::default();
                    self.check_const_arm(end, ty, &mut only_this);
                    if only_this.has_c {
                        let span = end.span();
                        let message = "the value of this constant comes from C, so it can't be the end of a range";
                        let found = Diagnostic::error(message, span).with_code("pattern-type");
                        self.report(found.with_help("compare with `>=` and `<=` in an `if`"));
                    }
                }
            }
        }
        if self.diagnostics.len() > before {
            return false;
        }
        if *wanted == Type::Char && !with_last {
            let (from, to) = (arm_numbers::shown(start, &self.registry.consts), arm_numbers::shown(end, &self.registry.consts));
            self.letters_need_last(&from, &to, *span);
            return false;
        }
        if arm_numbers::ends_of(pattern, wanted, &self.registry.consts).is_some() {
            self.note_arm(values, pattern, wanted);
            return true;
        }
        let consts = &self.registry.consts;
        let ends = (arm_numbers::one_of(start, wanted, consts), arm_numbers::one_of(end, wanted, consts));
        let (Some(first), Some(last)) = ends else { return false };
        let (from, to, all) = (arm_numbers::shown(start, consts), arm_numbers::shown(end, consts), arm_numbers::shown(pattern, consts));
        let found = Diagnostic::error(format!("there is nothing in the range `{all}`"), *span).with_code("pattern-type");
        self.report(match first == last {
            true => found.with_help(format!("`..` leaves out the end: write `{from}` for this one value")),
            false => found.with_help(format!("the smaller end comes first: `{to}..={from}`")),
        });
        false
    }

    /// Reports `..` between two letters. The parser has reported it if both of them are written there.
    fn letters_need_last(&mut self, from: &str, to: &str, span: Span) {
        let found = Diagnostic::error(format!("`..` leaves out the end, so `{to}` isn't in `{from}..{to}`"), span);
        self.report(found.with_code("letter-range").with_help(format!("write `{from}..={to}`")));
    }

    /// Whether there is a constant with the name in this arm. A variable with the same name hides it.
    fn is_constant(&self, pattern: &Pattern) -> bool {
        let is_variable = matches!(pattern, Pattern::Variant { constant: None, name, .. } if self.lookup_var(&name.name).is_some());
        !is_variable && pattern.constant().is_some_and(|name| self.registry.consts.contains_key(name))
    }

    /// Checks an arm with a constant in a `when` over a value of the type `ty`. Gives the value of a `bool`.
    fn check_const_arm(&mut self, pattern: &Pattern, ty: &Type, values: &mut ConstArms) -> Option<bool> {
        let (name, span) = (pattern.constant(), pattern.span());
        let Some(constant) = name.filter(|_| self.is_constant(pattern)).and_then(|name| self.registry.consts.get(name)).cloned() else {
            // One with a mistake in it was reported.
            if name.is_none_or(|name| name != REPORTED && !self.registry.wrong_consts.contains(name)) {
                self.no_constant(pattern, ty);
            }
            return None;
        };
        let name = &constant.name;
        let short = without_modules(name);
        let wanted = ty.compared_in_when();
        let is_text = constant.ty == Type::StrView && *wanted == Type::Str;
        if constant.ty != *wanted && !is_text && !wanted.is_error() {
            let message = format!("`{short}` is of the type `{}`, but this `when` is about `{ty}`", constant.ty);
            let found = Diagnostic::error(message, span).with_code("pattern-type");
            self.report(found.with_label(constant.span, "defined here"));
            return None;
        }
        if constant.value == ConstVal::InC {
            values.all.push(ConstArm { value: ArmValue::InC(name.to_string()), span });
            values.has_c = true;
            return None;
        }
        let (_, literal) = constant.value.as_literal()?;
        self.note_arm(values, pattern, wanted);
        if let Literal::Bool(value) = literal { Some(value) } else { None }
    }

    /// Reports an arm with a name that is no constant, in a `when` over a value that isn't an enum.
    fn no_constant(&mut self, pattern: &Pattern, ty: &Type) {
        let Pattern::Variant { constant, qualifier, name, bindings, span, .. } = pattern else { return };
        if qualifier.is_some() && constant.is_some() {
            let message = format!("`{}` isn't a constant, so it can't be an arm of a `when`", name.name);
            self.report(Diagnostic::error(message, *span).with_code("pattern-type"));
            return;
        }
        // `&&Shape` for example, where the name is one of `Shape`.
        let is_enum = matches!(ty.behind_pointers(), Type::Enum(_));
        if qualifier.is_some() || !bindings.is_empty() || is_enum {
            let message = format!("variant pattern `{}` cannot match non-enum type `{ty}`", name.name);
            self.report(Diagnostic::error(message, *span).with_code("pattern-type"));
            return;
        }
        if let Some(id) = self.lookup_var(&name.name) {
            let message = format!("`{}` is a variable, and an arm of a `when` can only be a value or a constant", name.name);
            let found = Diagnostic::error(message, *span).with_code("pattern-type");
            let found = found.with_label(self.vars[id].decl_span, "declared here");
            self.report(found.with_help(format!("write `_` for all other values, or compare with `== {}` in an `if`", name.name)));
            return;
        }
        let found = Diagnostic::error(format!("cannot find constant `{}`", name.name), *span)
            .with_code("pattern-type")
            .with_primary_label(format!("this `when` is about `{ty}`"));
        let found = or_similar(found, &name.name, self.constants_near(module_of(&self.fn_name), *span), "defined here");
        let has_help = found.help.is_some();
        self.report(if has_help { found } else { found.with_help("write `_` for all other values") });
    }

    /// What `arm`, which comes after the arms `before`, leaves in an enum that is matched by value. `None` if it takes
    /// something out of it.
    fn left_by(&self, arm: &WhenArm, before: &[WhenArm], edef: &EnumDef) -> Option<Left> {
        let variant = |name: &str| edef.variants.iter().find(|v| v.name == name);
        let field_moves = |name: &str, i: usize| {
            variant(name).and_then(|v| v.fields.get(i)).is_some_and(|(_, ty, _)| !self.registry.is_auto_copy(ty))
        };
        if arm.takes(field_moves) {
            return None;
        }
        let in_pattern = |p: &Pattern, name: &str| matches!(p, Pattern::Variant { name: n, .. } if n.name == name);
        let has_wildcard = arm.patterns().any(|p| matches!(p, Pattern::Wildcard(_)));
        // A `_` stands for every variant that no arm before it names.
        let is_here = |name: &str| {
            arm.patterns().any(|p| in_pattern(p, name))
                || has_wildcard && !before.iter().flat_map(WhenArm::patterns).any(|p| in_pattern(p, name))
        };
        let left = edef.variants.iter().filter(|v| is_here(&v.name)).flat_map(|v| &v.fields).map(|(_, ty, _)| ty);
        let left: Vec<&Type> = left.collect();
        Some(Left {
            variable: None,
            holds_nothing: !left.iter().any(|ty| self.contains_borrow(ty)),
            closing: self.that_use_pointers_to_close(left),
        })
    }

    /// Every side of `A(n) | B(n)` has to set the same variables, and each of them once.
    fn check_pattern_names(&mut self, arm: &WhenArm) {
        let names = |p: &'_ Pattern| match p {
            Pattern::Variant { bindings, .. } => bindings.iter().filter(|b| b.name != "_").cloned().collect(),
            _ => Vec::<Ident>::new(),
        };
        let sides: Vec<(Span, Vec<Ident>)> = arm.patterns().map(|p| (p.span(), names(p))).collect();
        for (_, side) in &sides {
            for (i, b) in side.iter().enumerate() {
                if let Some(first) = side[..i].iter().find(|other| other.name == b.name) {
                    self.report(
                        Diagnostic::error(format!("there are two variables called `{}` in this pattern", b.name), b.span)
                            .with_code("duplicate")
                            .with_label(first.span, "first one here"),
                    );
                }
            }
        }
        for b in sides.iter().flat_map(|(_, side)| side) {
            if let Some((span, _)) = sides.iter().find(|(_, side)| side.iter().all(|other| other.name != b.name)) {
                let message = format!("`{}` is missing from this side of the `|`", b.name);
                let help = "use the same names on every side, or `_` for a value that you don't need";
                self.report(
                    Diagnostic::error(message, *span)
                        .with_code("pattern-names")
                        .with_label(b.span, "named here")
                        .with_help(help),
                );
                return;
            }
        }
    }

    /// Declares a variable whose type couldn't be worked out, so its uses aren't reported as well.
    fn define_unknown(&mut self, name: &Ident) {
        self.define_var(name, Type::Error, false, 0, usize::MAX, Vec::new());
    }

    /// Checks a map lookup key (`contains`, `get`, `remove`, read/update `m[k]`).
    /// For `[str: V]` maps, accepts both `str` and `&str` (zero allocation, matching Rust).
    pub(super) fn check_map_lookup_key(&mut self, k_ty: &Type, key_expr: &'a Expr, span: Span) -> Vec<BorrowEntry> {
        if *k_ty == Type::Str {
            let mut ki = self.check_expr(key_expr, None);
            self.needs_value(&mut ki, key_expr);
            if ki.ty.is_error()
                || ki.ty.is_never()
                || ki.ty == Type::Str
                || ki.ty == Type::StrView
                || matches!(&ki.ty, Type::Ref { inner, .. } if **inner == Type::Str)
            {
                return self.lookup_key_borrows(&ki, None, span);
            }
            let given = ki.clone();
            self.check_assignable_type(&Type::StrView, &mut ki, span);
            self.lookup_key_borrows(&given, Some(&ki), span)
        } else {
            let mut ki = self.check_expr(key_expr, Some(&item_expected(key_expr, k_ty)));
            self.needs_value(&mut ki, key_expr);
            let given = ki.clone();
            // The map only reads this key, so a `&Point` is enough to look for a `Point`. A `K` can also be an `int`.
            let is_param = matches!(k_ty, Type::Struct(name) if self.registry.stand_ins.contains(name));
            if is_param || !k_ty.is_made_of_keys() || !matches!(&ki.ty, Type::Ref { inner, .. } if **inner == *k_ty) {
                self.check_assignable_type(k_ty, &mut ki, span);
            }
            self.check_key(k_ty, span);
            self.lookup_key_borrows(&given, Some(&ki), span)
        }
    }

    /// What nothing can change until the map has read the key in `m[key]`, because that happens after everything else in
    /// the statement: `m[r].push(change(r))`. `given` is the key as it is written, and `ki` what the map takes instead.
    /// With a `&mut` pointer as the key, that is also what it points at, as for `m[*r]`.
    fn lookup_key_borrows(&mut self, given: &ExprInfo, ki: Option<&ExprInfo>, span: Span) -> Vec<BorrowEntry> {
        let mut out = self.key_borrows(ki.unwrap_or(given), span);
        if matches!(given.ty, Type::Ref { mutable: true, .. }) && given.place.is_some() {
            let (behind, ..) = self.deref_once_place(given, true, span);
            for b in self.derive_place_borrows(&behind, false, true, false, span) {
                push_borrow_unique(&mut out, b);
            }
        }
        out
    }

    pub(super) fn key_borrows(&self, ki: &ExprInfo, span: Span) -> Vec<BorrowEntry> {
        let mut out = ki.borrowed_vars.clone();
        if let Some(p) = &ki.place {
            for kb in &p.key_borrows {
                push_borrow_unique(&mut out, kb.clone());
            }
            // The map gets a pointer to these.
            if ki.ty == Type::Str || ki.ty.is_made_of_keys() {
                for b in self.derive_place_borrows(p, false, true, false, span) {
                    push_borrow_unique(&mut out, b);
                }
            }
        }
        out
    }

    #[inline(never)]
    pub(super) fn check_field_access(
        &mut self,
        object: &'a Expr,
        field: &Ident,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        // `Shape.area`
        if let ExprKind::Ident(name) = &object.kind
            && self.registry.traits.contains_key(name)
            && self.lookup_var(name).is_none()
        {
            return self.check_trait_value((object, name), field, expected);
        }
        // `int.area`, from an `impl` for a built-in type
        if let Some(owner) = self.built_in_named(object).filter(|owner| !self.is_of_language(owner, field))
            && let Some(function) = self.check_member_value(&owner, field, None, expected, span)
        {
            self.findings.names.insert(object.span, owner);
            return function;
        }
        // 1. Numeric type constants & unit enum variants
        let type_name = match (self.named_type(object), &object.kind) {
            (Some(Named::Type(name)), _) => Some(name),
            (Some(Named::Generic(name)), _) => {
                let found = self.owner_from_type(&name, field, expected, object.span);
                match found.unwrap_or_else(|| self.infer_type(&name, Some(field), &[], expected, object.span)) {
                    Some(name) => Some(name),
                    None => return ExprInfo::error(),
                }
            }
            (Some(Named::NotReady), _) => return ExprInfo::error(),
            (None, ExprKind::Ident(name)) if self.lookup_var(name).is_none() => {
                // `T.max`, for a version where `T` is a number type.
                if let Some(ty @ (Type::Int(_) | Type::Float(_))) = self.env.get(name) {
                    self.findings.names.insert(object.span, ty.to_string());
                    Some(ty.to_string())
                } else {
                    Some(name.clone())
                }
            }
            _ => None,
        };
        if let Some(type_name) = &type_name {
            if let Some(it) = IntType::from_name(type_name) {
                return match field.name.as_str() {
                    name if IntType::CONSTANTS.contains(&name) => ExprInfo::primitive(Type::Int(it)),
                    _ => {
                        let message = format!("integer type `{type_name}` has no constant `{}`", field.name);
                        let found = Diagnostic::error(message, field.span).with_code("no-such-member");
                        let known = IntType::CONSTANTS.map(|name| (name, Span::default()));
                        self.report(or_similar(found, &field.name, known, ""));
                        ExprInfo::error()
                    }
                };
            }
            if let Some(ft) = FloatType::from_name(type_name) {
                return match field.name.as_str() {
                    name if FloatType::CONSTANTS.contains(&name) => ExprInfo::primitive(Type::Float(ft)),
                    _ => {
                        let message = format!("float type `{type_name}` has no constant `{}`", field.name);
                        let found = Diagnostic::error(message, field.span).with_code("no-such-member");
                        let known = FloatType::CONSTANTS.map(|name| (name, Span::default()));
                        self.report(or_similar(found, &field.name, known, ""));
                        ExprInfo::error()
                    }
                };
            }
            if let Some(edef) = self.registry.enums.get(type_name) {
                if let Some(vdef) = edef.variants.iter().find(|v| v.name == field.name) {
                    if !vdef.fields.is_empty() {
                        let takes = count(vdef.fields.len(), "argument");
                        let message = format!("`{type_name}.{}` takes {takes}, found 0", field.name);
                        self.report(Diagnostic::error(message, span).with_code("variant-arguments"));
                        return ExprInfo::error();
                    }
                    return ExprInfo::primitive(Type::Enum(type_name.clone()));
                }
                if let Some(function) = self.check_member_value(type_name, field, None, expected, span) {
                    return function;
                }
                let found = self.no_variant(type_name, &field.name, field.span);
                self.report(found);
                return ExprInfo::error();
            }
            if self.registry.structs.contains_key(type_name) {
                if let Some(function) = self.check_member_value(type_name, field, None, expected, span) {
                    return function;
                }
                let found = self.no_function(type_name, field);
                self.report(found);
                return ExprInfo::error();
            }
        }

        self.path_goes_on = true;
        let mut obj = self.check_place_no_lock(object);
        if !matches!(obj.ty, Type::Struct(_)) {
            // The field is behind this value, not in it.
            self.check_parts_available(&obj, object.span);
        }
        self.needs_value(&mut obj, object);
        if obj.ty.is_error() {
            return ExprInfo::error();
        }
        self.field_of(obj, object, field)
    }

    /// Checks `object.field`, where `obj` is what was found out about the object.
    pub(super) fn field_of(&mut self, mut obj: ExprInfo, object: &Expr, field: &Ident) -> ExprInfo {
        if matches!(obj.ty, Type::Optional(_)) {
            let found = self.optional_used(OptionalUse::Field(&field.name), object, &obj.ty, field.span);
            self.report(found);
            return ExprInfo::error();
        }

        let (cur_ty, place) = self.auto_deref_place(&obj, object.span);

        let Type::Struct(sname) = cur_ty else {
            let found = self.no_field(&obj.ty, field);
            self.report(found);
            return ExprInfo::error();
        };

        if let Some(problem) = self.registry.private_member(&self.fn_name, &sname, field, false) {
            self.report(problem);
        }
        let Some(sdef) = self.registry.structs.get(&sname) else {
            return ExprInfo::error();
        };
        let Some((_, fty, _)) = sdef.fields.iter().find(|(n, _, _)| n == &field.name) else {
            let found = self.no_field(&Type::Struct(sname), field);
            self.report(found);
            return ExprInfo::error();
        };

        // The pointers of a value itself: only those that can lie in this field.
        if matches!(&obj.ty, Type::Struct(own) if *own == sname) && place.as_ref().is_none_or(|p| !p.through_ref) {
            let path = std::slice::from_ref(&field.name);
            obj.borrowed_vars.retain(|b| match b.path_in(&obj.ty) {
                // Only the type says something. What a `b: &int` holds can't point at a `[&int]`.
                [] => b.leads_to_new() || self.borrow_or_lock(fty, b).is_some(),
                held_in => paths_overlap(held_in, path),
            });
            for b in &mut obj.borrowed_vars {
                let rest = b.path_in(&obj.ty).get(1..).unwrap_or_default().to_vec();
                b.held_in = HeldIn::new(fty, rest);
            }
        }

        let closer = self.registry.closes_itself(&sname).then(|| sname.clone());
        let field_place = match place {
            Some(mut p) => {
                p.closer = p.closer.or(closer);
                if p.kind == PlaceKind::DirectVar {
                    p.kind = PlaceKind::ThroughField;
                }
                p.step_in_unions(|| UnionStep::Field(field.name.clone()));
                if self.registry.is_c_union(&sname) {
                    let way = (sname.clone(), vec![UnionStep::Field(field.name.clone())]);
                    p.unions.get_or_insert_default().ways.push(way);
                    // The fields are in one place, so a pointer to one of them is a pointer to all.
                    p.go_deep();
                }
                if let Some((path, false)) = &mut p.behind {
                    path.push(field.name.clone());
                } else if !p.deep {
                    let before = p.fields.clone();
                    p.fields.push(field.name.clone());
                    // `p.a` of a parameter `p` only holds the pointers in that field.
                    if !p.through_ref
                        && let Some(data) = p.root.and_then(|r| self.stand_in_of(r))
                    {
                        for b in &mut obj.borrowed_vars {
                            if b.target == data
                                && b.fields.split_last().is_some_and(|(last, path)| {
                                    last == HOP && *path == before[..]
                                })
                            {
                                b.fields = p.fields.clone();
                                b.fields.push(HOP.to_string());
                            }
                        }
                    }
                }
                Some(p)
            }
            None => Some(PlaceInfo {
                root: None,
                kind: PlaceKind::ThroughField,
                fields: Vec::new(),
                deep: true,
                behind: None,
                through_ref: false,
                deref_of_mut_var: false,
                deref_of_imm_var: false,
                ref_targets: Vec::new(),
                passed: Vec::new(),
                mutable: false,
                is_const: false,
                through_immutable_ref: false,
                place_depth: self.block_depth + 1,
                write_depth: usize::MAX,
                key_borrows: Vec::new(),
                closer,
                unions: None,
            }),
        };

        ExprInfo {
            ty: fty.clone(),
            value_depth: obj.value_depth,
            write_depth: obj.write_depth,
            borrowed_vars: obj.borrowed_vars,
            place: field_place,
            ..ExprInfo::error()
        }
    }

    /// `(hex ? 3 : 2)..name.len()`: the type of the numbers on the left is only known after the right
    /// side. The condition was checked in its turn, so only the numbers are checked again.
    fn fit_numbers(&mut self, left: &'a Expr, info: &mut ExprInfo, ty: &Type) {
        if info.ty == *ty || !ty.is_numeric() || !matches!(left.kind, ExprKind::Ternary { .. }) {
            return;
        }
        let mut numbers = Vec::new();
        if !numbers_of(left, &mut numbers) {
            return;
        }
        let before = self.diagnostics.len();
        if numbers.into_iter().all(|n| self.check_expr(n, Some(ty)).ty == *ty) {
            info.ty = ty.clone();
            self.findings.expr_types.insert(left.span, ty.clone());
        } else if self.diagnostics.len() > before {
            *info = ExprInfo::error();
        }
    }

    /// Checks the range in `for i in a..b`, and gives its type. It can also go from letter to letter.
    pub(super) fn check_counted(&mut self, start: &'a Expr, end: &'a Expr, with_last: bool, span: Span) -> ExprInfo {
        let (a, b) = self.check_ends(start, end);
        if a.ty != Type::Char || b.ty != Type::Char {
            return self.range_of(&a, &b, (start, end), span);
        }
        if !with_last {
            let written = |end: &Expr| match &end.kind {
                ExprKind::Literal(Literal::Char(letter)) => format!("{letter:?}"),
                _ => end.text_before_dot().unwrap_or_else(|| "last".to_string()),
            };
            self.letters_need_last(&written(start), &written(end), span);
        }
        ExprInfo::primitive(Type::Range(Box::new(Type::Char)))
    }

    /// Checks the range in `xs[a..b]`, and gives its type.
    pub(super) fn check_range(
        &mut self,
        start: Option<&'a Expr>,
        end: Option<&'a Expr>,
        span: Span,
    ) -> ExprInfo {
        let (Some(start), Some(end)) = (start, end) else {
            let Some(only) = start.or(end) else {
                return ExprInfo::primitive(Type::Range(Box::new(Type::Int(IntType::Usize))));
            };
            let mut info = self.check_number(only, None);
            self.needs_value(&mut info, only);
            return match self.is_range_end(&info.ty, if start.is_some() { "start" } else { "end" }, only.span) {
                true => ExprInfo::primitive(Type::Range(Box::new(info.ty))),
                false => ExprInfo::error(),
            };
        };
        let (a, b) = self.check_ends(start, end);
        self.range_of(&a, &b, (start, end), span)
    }

    fn check_ends(&mut self, start: &'a Expr, end: &'a Expr) -> (ExprInfo, ExprInfo) {
        let (mut a, mut b) = if takes_other_type(start) {
            let b = self.check_number(end, None);
            let a = self.check_expr(start, b.ty.is_int().then_some(&b.ty));
            (a, b)
        } else {
            let a = self.check_number(start, None);
            let b = self.check_number(end, a.ty.is_int().then_some(&a.ty));
            (a, b)
        };
        self.needs_value(&mut a, start);
        self.needs_value(&mut b, end);
        self.fit_numbers(start, &mut a, &b.ty);
        (a, b)
    }

    fn range_of(&mut self, a: &ExprInfo, b: &ExprInfo, (start, end): (&Expr, &Expr), span: Span) -> ExprInfo {
        if !self.is_range_end(&a.ty, "start", start.span) || !self.is_range_end(&b.ty, "end", end.span) {
            return ExprInfo::error();
        }
        if !a.ty.is_error() && !b.ty.is_error() && a.ty != b.ty {
            self.mistake(
                "operand-type",
                format!("range endpoints must have the same type, found `{}` and `{}`", a.ty, b.ty),
                span,
            );
            return ExprInfo::error();
        }
        ExprInfo::primitive(Type::Range(Box::new(a.ty.clone())))
    }

    fn is_range_end(&mut self, ty: &Type, which: &str, span: Span) -> bool {
        let is_fine = ty.is_error() || ty.is_int();
        if !is_fine {
            self.mistake("operand-type", format!("range {which} must be an integer, found `{ty}`"), span);
        }
        is_fine
    }

    /// The value of `xs[a..b]`, for a list or an array: a `&[T]` that keeps all of `xs` locked.
    pub(super) fn part_of(&self, xs: &ExprInfo, place: &Option<PlaceInfo>, item: Type, span: Span) -> ExprInfo {
        let flat = !self.contains_borrow(&item);
        let (value_depth, borrowed_vars) = self.receiver_borrow_info(xs, place, flat, span);
        let beyond = place.as_ref().map_or(xs.value_depth, |place| self.place_content_depth(place, xs));
        ExprInfo {
            ty: Type::make_ref(false, Type::List(Box::new(item))),
            value_depth,
            beyond_depth: Some(beyond),
            borrowed_vars,
            ..ExprInfo::error()
        }
    }

    /// Checks the index in `xs[index]` or `xs.remove(index)`. It can have any integer type. The parts
    /// of `xs[yes ? 0 : n]` only have to fit together, like in a `let`.
    pub(super) fn check_index_value(&mut self, index: &'a Expr) -> ExprInfo {
        if index_has_parts(index) && self.type_of(index).0.is_int() {
            return self.check_number(index, None);
        }
        self.check_number(index, Some(&Type::Int(IntType::Usize)))
    }

    #[inline(never)]
    pub(super) fn check_index(&mut self, object: &'a Expr, index: &'a Expr, span: Span) -> ExprInfo {
        let mut obj = self.check_place_no_lock(object);
        self.needs_value(&mut obj, object);
        if obj.ty.is_error() {
            return ExprInfo::error();
        }

        if matches!(obj.ty, Type::Optional(_)) {
            let found = self.optional_used(OptionalUse::Itself("index"), object, &obj.ty, span);
            self.report(found.with_code("cannot-index"));
            return ExprInfo::error();
        }

        let (cur_ty, place) = self.auto_deref_place(&obj, object.span);
        let lock_start = self.lock_object(&obj, place.as_ref(), span);
        // In `rows(&mut b)[i]`, nothing but the lock above knows that `b` can still change after `i`.
        let mut of_temporary = Vec::new();
        if place.as_ref().is_none_or(|p| p.root.is_none()) {
            of_temporary.clone_from(&obj.borrowed_vars);
            of_temporary.extend(place.iter().flat_map(|p| p.ref_targets.iter().cloned()));
        }

        let result = match cur_ty {
            Type::List(ref item) | Type::Array(ref item, _) if matches!(index.kind, ExprKind::Range { .. }) => {
                let ExprKind::Range { start, end, with_last } = &index.kind else {
                    unreachable!("the arm is only for ranges");
                };
                if let Some(p) = &place {
                    self.check_place_not_locked(p, false, "use", object.span);
                }
                self.check_range(start.as_deref(), end.as_deref(), index.span);
                if let Type::Array(_, len) = cur_ty {
                    start.iter().for_each(|start| self.check_const_range_end(start, false, len));
                    end.iter().for_each(|end| self.check_const_range_end(end, *with_last, len));
                }
                self.part_of(&obj, &place, (**item).clone(), span)
            }
            Type::List(elem_ty) => {
                let is_refused = self.refuse_negative_position(object, index);
                let mut idx = if is_refused { ExprInfo::error() } else { self.check_index_value(index) };
                self.needs_value(&mut idx, index);
                if !idx.ty.is_error() && !idx.ty.is_int() {
                    self.wrong_index("list", &idx.ty, index);
                }
                let elem_place = match place {
                    Some(mut p) => {
                        p.kind = PlaceKind::ThroughIndex;
                        p.go_deep();
                        Some(p)
                    }
                    None => Some(PlaceInfo {
                        root: None,
                        kind: PlaceKind::ThroughIndex,
                        fields: Vec::new(),
                        deep: true,
                        behind: None,
                        through_ref: false,
                        deref_of_mut_var: false,
                        deref_of_imm_var: false,
                        ref_targets: Vec::new(),
                        passed: Vec::new(),
                        mutable: false,
                        is_const: false,
                        through_immutable_ref: false,
                        place_depth: self.block_depth + 1,
                        write_depth: usize::MAX,
                        key_borrows: Vec::new(),
                        closer: None,
                        unions: None,
                    }),
                };
                ExprInfo {
                    ty: *elem_ty,
                    value_depth: obj.value_depth,
                    write_depth: obj.write_depth,
                    borrowed_vars: obj.borrowed_vars,
                    place: elem_place,
                    ..ExprInfo::error()
                }
            }
            Type::Array(elem_ty, len) => {
                let is_refused = self.refuse_negative_position(object, index);
                let mut idx = if is_refused { ExprInfo::error() } else { self.check_index_value(index) };
                self.needs_value(&mut idx, index);
                if !idx.ty.is_error() && !idx.ty.is_int() {
                    self.wrong_index("array", &idx.ty, index);
                } else if !idx.ty.is_error() {
                    self.check_const_array_index(index, len);
                }
                let elem_place = match place {
                    Some(mut p) => {
                        p.kind = PlaceKind::ThroughArrayIndex;
                        p.go_deep();
                        p.step_in_unions(|| UnionStep::Item(match &index.kind {
                            ExprKind::Literal(Literal::Int { value, .. }) => Some(*value),
                            _ => None,
                        }));
                        Some(p)
                    }
                    None => Some(PlaceInfo {
                        root: None,
                        kind: PlaceKind::ThroughArrayIndex,
                        fields: Vec::new(),
                        deep: true,
                        behind: None,
                        through_ref: false,
                        deref_of_mut_var: false,
                        deref_of_imm_var: false,
                        ref_targets: Vec::new(),
                        passed: Vec::new(),
                        mutable: false,
                        is_const: false,
                        through_immutable_ref: false,
                        place_depth: self.block_depth + 1,
                        write_depth: usize::MAX,
                        key_borrows: Vec::new(),
                        closer: None,
                        unions: None,
                    }),
                };
                ExprInfo {
                    ty: *elem_ty,
                    value_depth: obj.value_depth,
                    write_depth: obj.write_depth,
                    borrowed_vars: obj.borrowed_vars,
                    place: elem_place,
                    ..ExprInfo::error()
                }
            }
            Type::Map(k_ty, v_ty) => {
                let key_borrows = self.check_map_lookup_key(&k_ty, index, index.span);
                let elem_place = match place {
                    Some(mut p) => {
                        p.kind = PlaceKind::ThroughIndex;
                        p.go_deep();
                        p.key_borrows.extend(key_borrows);
                        Some(p)
                    }
                    None => Some(PlaceInfo {
                        root: None,
                        kind: PlaceKind::ThroughIndex,
                        fields: Vec::new(),
                        deep: true,
                        behind: None,
                        through_ref: false,
                        deref_of_mut_var: false,
                        deref_of_imm_var: false,
                        ref_targets: Vec::new(),
                        passed: Vec::new(),
                        mutable: false,
                        is_const: false,
                        through_immutable_ref: false,
                        place_depth: self.block_depth + 1,
                        write_depth: usize::MAX,
                        key_borrows,
                        closer: None,
                        unions: None,
                    }),
                };
                ExprInfo {
                    ty: *v_ty,
                    value_depth: obj.value_depth,
                    write_depth: obj.write_depth,
                    borrowed_vars: obj.borrowed_vars,
                    place: elem_place,
                    ..ExprInfo::error()
                }
            }
            Type::Str | Type::StrView => {
                if let Some(p) = &place {
                    self.check_place_not_locked(p, false, "use", object.span);
                }
                let mut idx = match &index.kind {
                    ExprKind::Range { start, end, .. } => {
                        self.check_range(start.as_deref(), end.as_deref(), index.span)
                    }
                    _ => self.check_expr(index, None),
                };
                self.needs_value(&mut idx, index);
                match idx.ty {
                    Type::Range(_) => {
                        let (depth, borrows) =
                            self.receiver_borrow_info(&obj, &place, true, span);
                        ExprInfo {
                            ty: Type::StrView,
                            value_depth: depth,
                            borrowed_vars: borrows,
                            ..ExprInfo::error()
                        }
                    }
                    Type::Error => ExprInfo::error(),
                    other => {
                        let found = Diagnostic::error(format!("cannot index `{cur_ty}` with `{other}`"), index.span)
                            .with_code("text-index")
                            .with_help("slice strings with a range like `0..5`, or use `.byte(i)` for a byte");
                        self.report(found);
                        ExprInfo::error()
                    }
                }
            }
            other => {
                self.report(Diagnostic::error(format!("cannot index value of type `{other}`"), span).with_code("cannot-index"));
                ExprInfo::error()
            }
        };

        self.unlock_to(lock_start);
        self.check_no_new_pointer(None, &of_temporary, &[&of_temporary], false, index.span);
        result
    }

    #[inline(never)]
    pub(super) fn check_try_expr(&mut self, inner: &'a Expr, expected: Option<&Type>, span: Span) -> ExprInfo {
        let mut info = self.check_before_else(inner, expected, None);
        if info.ty.is_error() {
            return ExprInfo::error();
        }
        self.keep_temp(&mut info);
        if self.is_error_nothing(&info.ty, span) {
            return info;
        }
        let Type::Fallible { ok, err } = info.ty else {
            let message = format!("`try` can only be used on a `fails` expression, found `{}`", info.ty);
            let help = self.wait_first(&info.ty, Some(inner), "").or_else(|| self.parks_always(inner, "try"));
            let found = Diagnostic::error(message, span).with_code("wrong-try").with_some_help(help);
            self.report(self.why_no_error(inner, found));
            return ExprInfo::error();
        };
        let Some(fn_err) = self.error_type.clone() else {
            let found = self.cannot_fail_here("try", &err, span);
            self.report(found.with_code(self.code_here("wrong-try")));
            return ExprInfo::error();
        };
        self.closure_fails(&err);
        // The type of what a closure fails with can still be open.
        if !err.is_error() && !fn_err.is_error() && fn_err != Type::Unknown && *err != fn_err {
            self.convert_error(&err, &fn_err, span);
            // The new error is made before anything closes, and it holds nothing of the other one.
            info.err_depth = 0;
            info.err_borrows.clear();
        }
        if info.err_depth > self.result_depth() {
            let message = "cannot propagate error with `try` because it may borrow a local variable";
            let mut found = Diagnostic::error(message, span)
                .with_code("try-borrows-local")
                .with_help("handle the error here with `else err { ... }` instead");
            if let Some(source) = self.short_lived_source(&info.err_borrows, self.result_depth()) {
                let label = format!("dropped when {} returns", self.this_function());
                found = found.with_label(self.vars[source].decl_span, label);
            }
            self.report(found);
        }
        self.check_result_sources(true, &info.err_borrows, span);
        self.note_given(info.err_depth, usize::MAX, &info.err_borrows);
        // After a `try` that worked, everything is still there.
        let before = self.in_closure().then(|| self.snapshot_vars());
        self.leave_with(&info.err_borrows, span);
        before.into_iter().for_each(|before| self.restore_vars(before));
        ExprInfo {
            ty: *ok,
            value_depth: info.value_depth,
            write_depth: info.write_depth,
            borrowed_vars: info.borrowed_vars,
            ..ExprInfo::error()
        }
    }

    /// Notes what `try` calls to make the error `to` of this function out of the error `from`, or reports that it can't.
    fn convert_error(&mut self, from: &Type, to: &Type, span: Span) {
        match self.registry.conversion(from, to) {
            Some(Conversion::Text) if TypeRegistry::named(from).is_some() => return self.use_text_of(from, span),
            Some(Conversion::Text | Conversion::Shown) => return,
            Some(Conversion::From { owner, function, .. }) => return self.use_by_itself(&owner, &function, span),
            None => {}
        }
        let declared = self.sig.as_ref().map_or(Span::default(), |sig| sig.places.error);
        // Nobody has written the `fails str` around the lines of an example, so nobody has to write a text for an error there.
        let is_written = declared.start < declared.end || self.in_closure() || main_number(&self.fn_name).is_none();
        if *to == Type::Str && !is_written && !matches!(from.behind_pointers(), Type::Optional(_)) {
            return;
        }
        let message = format!("`try` error type `{from}` does not match {}'s `fails {to}`", self.this_function());
        let found = Diagnostic::error(message, span)
            .with_code("wrong-try")
            .with_label(declared, format!("declared `fails {to}` here"))
            .with_help(self.how_to_convert(from, to));
        self.report(found);
    }

    fn how_to_convert(&self, from: &Type, to: &Type) -> String {
        let is_param = |ty: &Type| TypeRegistry::named(ty).is_some_and(|name| self.registry.stand_ins.contains(name));
        let by_hand = "handle the error here with `else err { ... }`";
        let written = |ty: &Type| crate::names::as_written(&ty.to_string(), crate::names::module_of(&self.fn_name));
        match (from, to) {
            (Type::Str, Type::StrView) => {
                "write `fails str`: a `&str` would point into a text that is gone".to_string()
            }
            (Type::Optional(_), Type::Str) => by_hand.to_string(),
            (Type::Struct(_) | Type::Enum(_), Type::Str) if !is_param(from) => {
                let from = written(from);
                format!("write `impl Debug for {from} {{ fn string(&self) -> str {{ ... }} }}`, which says its text")
            }
            (_, Type::Str) => "make a text of it: `else err { fail f\"{err}\" }`".to_string(),
            (_, Type::Struct(_) | Type::Enum(_)) if !is_param(from) && !is_param(to) => {
                let (from, to) = (written(from), written(to));
                format!("write `impl From[{from}] for {to} {{ fn from(error: {from}) -> Self {{ ... }} }}`")
            }
            (_, Type::Struct(_)) if is_param(to) && !is_param(from) => {
                format!("ask for a way to make it with a limit: `{}: From[{}]`", written(to), written(from))
            }
            _ => by_hand.to_string(),
        }
    }

    #[inline(never)]
    pub(super) fn check_else_value(
        &mut self,
        inner: &'a Expr,
        fallback: &'a Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let empty = self.empty_variable(inner).filter(|(id, _)| reads(fallback, &self.vars[*id].name));
        let (mut unwrapped, error, unwrap_ok) = self.unwrap_else_scrutinee_with_err(inner, Unwrap::Else { has_name: false }, expected, span);
        if !unwrap_ok && !unwrapped.ty.is_error() {
            // It can't fail in this version, so there is no `else`.
            return unwrapped;
        }
        if !unwrap_ok {
            let _ = self.check_expr(fallback, expected);
            return ExprInfo::error();
        }

        let fb_expected = if !unwrapped.ty.is_error() {
            self.json_after_else(expected, &unwrapped.ty, Some(fallback)).or_else(|| Some(unwrapped.ty.clone()))
        } else {
            expected.cloned()
        };
        let mut both = None;
        let fb = self.check_sometimes(|me| {
            if let Some((id, var)) = empty {
                me.vars[id] = var;
            }
            let mut fb = me.check_expr(fallback, fb_expected.as_ref());
            me.reject_unhandled_fallible(&fb.ty, fallback);
            me.follow_fallback(&mut unwrapped, &fb.ty, span);
            both = me.sides_become_json(expected, (inner, &unwrapped, error.is_some()), (fallback, &mut fb, false), span);
            if both.is_some() {
                return fb;
            }
            if expected != Some(&unwrapped.ty) && me.none_beside_json(&unwrapped.ty, &mut fb, fallback, Beside::AfterElse { before: inner, fails: error.is_some() }) {
                return fb;
            }
            let wanted = if is_one_with_dot(inner) { Wanted::Else(inner.span.end) } else { Wanted::Here };
            me.check_type_for(&unwrapped.ty, &mut fb, fallback, wanted);
            me.consume_value(&fb, fallback.span);
            fb
        });
        if let Some(both) = both {
            return both;
        }

        self.merge_branch_expr_infos(unwrapped, fb, expected, span)
    }

    /// Checks something that doesn't always run: the right side of `&&` and `||`, and the value after
    /// `else`. After it, a variable can still be as it was before.
    fn check_sometimes(&mut self, check: impl FnOnce(&mut Self) -> ExprInfo) -> ExprInfo {
        let before = self.snapshot_vars();
        let base_len = before.len();
        let info = check(self);
        let after = self.snapshot_vars();
        self.merge_two_branches(base_len, before, false, after, info.diverges);
        info
    }

    /// Checks `inner else err { .. }`. The block leaves, or it goes on: then its last line gives the value, unless nobody
    /// needs one.
    #[inline(never)]
    pub(super) fn check_else_block(
        &mut self,
        inner: &'a Expr,
        binding: Option<&Ident>,
        block: &'a Block,
        expected: Option<&Type>,
        expect_value: bool,
        span: Span,
    ) -> ExprInfo {
        let has_binding = binding.is_some();
        let empty = self.empty_variable(inner);
        let (mut unwrapped, err_meta, ok) =
            self.unwrap_else_scrutinee_with_err(inner, Unwrap::Else { has_name: has_binding }, expected, span);
        if !ok && !unwrapped.ty.is_error() {
            // It can't fail in this version, so there is no `else`.
            return unwrapped;
        }
        if !ok {
            self.push_scope();
            if let Some(b) = binding {
                self.define_unknown(b);
            }
            let _ = self.check_block(block, None, false);
            self.pop_scope();
            return ExprInfo::error();
        }
        let hides_error = err_meta.is_some() && !has_binding;
        let expect_value = expect_value && unwrapped.ty != Type::Void;

        let before = self.snapshot_vars();
        let base_len = before.len();
        if let Some((id, var)) = empty {
            self.vars[id] = var;
        }
        let of_let = self.let_else.filter(|(at, _)| *at == block.span);
        let closed = of_let.map(|(_, first)| {
            let open = self.open_temps.clone();
            self.close_temps(first);
            open
        });
        self.skip_spans.push(span);
        let of_json = self.json_after_else(expected, &unwrapped.ty, value_of(block));
        let wanted = of_json.as_ref().or(Some(&unwrapped.ty)).filter(|_| expect_value);
        let fails = err_meta.is_some();
        // A last line with `;` in a block that has to give a value gets the error of the block, and not one that nobody
        // uses the line.
        let last = match block.stmts.last() {
            Some(Stmt { kind: StmtKind::Expr { expr, .. }, .. }) if expect_value => Some(expr.span),
            _ => None,
        };
        let outer = std::mem::replace(&mut self.else_value_end, last);
        let named = binding.zip(err_meta).map(|(name, error)| (name, Some(error)));
        let (mut other, leaves) = self.check_block_with_error(named, block, wanted, expect_value);
        self.else_value_end = outer;
        self.skip_spans.pop();
        let after = self.snapshot_vars();
        if let Some(open) = closed {
            self.open_temps = open;
        }
        self.merge_two_branches(base_len, before, false, after, leaves);
        if leaves {
            return unwrapped;
        }

        if hides_error {
            let found = Diagnostic::error("this block goes on, but doesn't say that there was an error", block.span)
                .with_code("wrong-else")
                .with_help("write `else err { ... }` to use the error, or `else _ { ... }` if it doesn't matter");
            self.report(found);
        }
        if !expect_value {
            self.findings.expr_types.insert(span, Type::Void);
            return unwrapped;
        }
        let last = value_of(block).filter(|_| other.ty != Type::Void);
        // Such as `|n| { load(n) else err { print(err) } }`, which gives nothing, as with an `if`.
        if last.is_none() && self.gives_nothing_yet() && self.closures.last().is_some_and(|c| c.result == Some(span)) {
            self.findings.expr_types.insert(span, Type::Void);
            return ExprInfo { ty: Type::Void, ..ExprInfo::error() };
        }
        let Some(last) = last else {
            let json = expected.filter(|ty| wants_json(ty));
            if !unwrapped.ty.is_error() {
                self.report(self.else_gives_nothing(json.unwrap_or(&unwrapped.ty), binding, block));
            }
            // As a value it would become a part of the `Json`, and the next round wouldn't know any more that one is needed.
            return if json.is_some() { ExprInfo::error() } else { unwrapped };
        };
        self.follow_fallback(&mut unwrapped, &other.ty, span);
        if let Some(both) = self.sides_become_json(expected, (inner, &unwrapped, fails), (last, &mut other, true), span) {
            return both;
        }
        if expected == Some(&unwrapped.ty) || !self.none_beside_json(&unwrapped.ty, &mut other, last, Beside::AfterElse { before: inner, fails }) {
            self.arm_becomes_json(Some(&unwrapped.ty), &mut other, Some(last));
            self.check_assignable_type(&unwrapped.ty, &mut other, last.span);
        }
        let info = self.merge_branch_expr_infos(unwrapped, other, expected, span);
        self.findings.expr_types.insert(span, info.ty.clone());
        info
    }

    /// Checks a block after `else`, with the name of the error and the error. It is `None` if there should be one, but there
    /// isn't, and that has already been reported.
    fn check_block_with_error(
        &mut self,
        named: Option<(&Ident, Option<ErrMeta>)>,
        block: &'a Block,
        expected: Option<&Type>,
        expect_value: bool,
    ) -> (ExprInfo, bool) {
        self.push_scope();
        let first_var = self.vars.len();
        match named {
            Some((name, Some(error))) => {
                self.define_var(name, error.ty, false, error.depth, self.block_depth, error.borrows);
            }
            Some((name, None)) => self.define_unknown(name),
            None => {}
        }
        let (info, leaves) = self.check_block(block, expected, expect_value);
        if !leaves {
            // The value can't point into the error either, which ends here.
            if expect_value && info.value_depth >= self.block_depth {
                let source = self.short_lived_source(&info.borrowed_vars, self.block_depth - 1);
                self.block_borrows_local(source, block.span);
            }
            self.leave(first_var, &info.borrowed_vars, Way::End, block.span);
        }
        self.pop_scope();
        (info.leave_block(first_var), leaves)
    }

    /// The error for a block after `else` that goes on without a value, although a `ty` is needed.
    fn else_gives_nothing(&self, ty: &Type, binding: Option<&Ident>, block: &Block) -> Diagnostic {
        let message = format!("this block has to give a value of type `{ty}`, or leave");
        if let Some(Stmt { kind: StmtKind::Expr { has_semi: true, expr }, .. }) = block.stmts.last()
            && !matches!(expr.kind, ExprKind::If { .. } | ExprKind::When { .. })
        {
            return Diagnostic::error(message, block.span)
                .with_code("wrong-else")
                .with_help("if the last line is the value, leave out the `;` after it");
        }
        let name = binding.map(|b| format!("{} ", b.name)).unwrap_or_default();
        let simple = match ty {
            Type::Int(_) => Some("0"),
            Type::Float(_) => Some("0.0"),
            Type::Bool => Some("false"),
            Type::Str | Type::StrView => Some("\"\""),
            Type::Optional(_) => Some("none"),
            _ if wants_json(ty) => Some("none"),
            _ => None,
        };
        let help = match simple {
            Some(value) => format!("write the value in its last line, such as `else {name}{{ ...; {value} }}`"),
            None => "write the value in its last line".to_string(),
        };
        Diagnostic::error(message, block.span)
            .with_code("wrong-else")
            .with_help(format!("{help}, or leave with `return`, `fail`, `break` or `continue`"))
    }

    /// A new pointer to what the pointer `ty` leads to. That pointer is kept in the optional `kept`.
    fn borrow_behind(&mut self, kept: &ExprInfo, ty: &Type, mutable: bool, span: Span) -> ExprInfo {
        let Type::Ref { mutable: kept_mut, inner } = ty else {
            unreachable!("only used for pointers");
        };
        let (place, targets, value_depth, write_depth) = self.deref_once_place(kept, *kept_mut, span);
        let flat = !self.contains_borrow(inner);
        let info = ExprInfo {
            ty: (**inner).clone(),
            value_depth,
            write_depth,
            borrowed_vars: targets,
            ..ExprInfo::error()
        };
        ExprInfo {
            value_depth: match flat {
                true => place.place_depth,
                false => place.place_depth.max(self.place_content_depth(&place, &info)),
            },
            write_depth: if mutable { place.write_depth } else { usize::MAX },
            borrowed_vars: self.derive_place_borrows(&place, mutable, flat, true, span),
            ty: Type::make_ref(mutable, info.ty),
            ..ExprInfo::error()
        }
    }

    /// Reports `else err` after a `T?`, with the name and the block if it comes after an `if let`.
    fn no_error_of_optional(&mut self, after_if: Option<(&Ident, &Block)>, span: Span) {
        if let Some((name, block)) = after_if {
            return self.no_error_for_name("this can give `none`, but it", name, block);
        }
        let found = Diagnostic::error("optional `else` cannot bind an error variable", span)
            .with_code("optional-has-no-error")
            .with_help("use `else { ... }` without a name");
        self.report(found);
    }

    pub(super) fn unwrap_else_scrutinee_with_err(
        &mut self,
        inner: &'a Expr,
        way: Unwrap,
        expected: Option<&Type>,
        span: Span,
    ) -> (ExprInfo, Option<ErrMeta>, bool) {
        let after_if = way.name_after_if();
        let is_if = matches!(way, Unwrap::If { .. });
        let has_err_binding = matches!(way, Unwrap::Else { has_name: true }) || after_if.is_some();
        self.unwraps = Some(inner.span);
        // Special form: `&mut n1.next else { ... }` borrows `&mut Node` when `n1.next: Node?` (or `&mut Node?`).
        if let ExprKind::Unary {
            op: UnaryOp::RefMut,
            expr: place_expr,
        } = &inner.kind
        {
            let pinfo = self.check_place_no_lock(place_expr);
            if let Type::Optional(opt_inner) = &pinfo.ty {
                if has_err_binding {
                    self.no_error_of_optional(after_if, span);
                }
                // `&mut T` keeps the whole `T`, even when `T` is a pointer.
                self.copies_item(opt_inner, inner.span);
                let whole = self.findings.open_sites.contains(&inner.span);
                if let Some(p) = &pinfo.place {
                    if p.is_temporary() {
                        self.cannot_borrow_mut(place_expr, Some(p), false, inner.span);
                    } else if !p.mutable {
                        let found = self.cannot_change(Change::Borrow, Some(p), inner.span);
                        self.report(found.with_code("read-only-borrow"));
                    }
                    self.check_place_not_locked(p, true, "mutably borrow", inner.span);
                    if matches!(**opt_inner, Type::Ref { mutable: true, .. }) && !whole {
                        let found = self.borrow_behind(&pinfo, opt_inner, true, inner.span);
                        return (found, None, true);
                    }
                }
                let out_ty = Type::Ref {
                    mutable: true,
                    inner: opt_inner.clone(),
                };
                let pointee_flat = !self.contains_borrow(opt_inner);
                let (depth, wdepth, borrows) = if let Some(p) = &pinfo.place {
                    let bs = self.derive_place_borrows(p, true, pointee_flat, true, inner.span);
                    let d = if pointee_flat {
                        p.place_depth
                    } else {
                        p.place_depth.max(self.place_content_depth(p, &pinfo))
                    };
                    (d, p.write_depth, bs)
                } else {
                    self.cannot_borrow_mut(place_expr, None, false, inner.span);
                    (self.block_depth + 1, usize::MAX, pinfo.borrowed_vars.clone())
                };
                return (
                    ExprInfo {
                        ty: out_ty,
                        value_depth: depth,
                        write_depth: wdepth,
                        borrowed_vars: borrows,
                        ..ExprInfo::error()
                    },
                    None,
                    true,
                );
            }
        }

        let mut info = self.check_before_else(inner, expected, Some(way));
        if info.ty.is_error() {
            return (ExprInfo::error(), None, false);
        }

        self.keep_temp(&mut info);
        // In `f() else 0`, the `else` could also be about the optional that `f` gives.
        let is_about_both =
            !has_err_binding && matches!(&info.ty, Type::Fallible { ok, .. } if matches!(**ok, Type::Optional(_)));
        if !is_about_both && self.is_error_nothing(&info.ty, span) {
            return (info, None, false);
        }
        // `o else 0` is `*o else 0` if `o` is a pointer.
        if info.ty.points_at_optional() {
            info = self.behind_pointers(&info, inner.span);
        }
        if matches!(&info.ty, Type::Optional(item) if **item == Type::Unknown) {
            let help = match way {
                Unwrap::Else { .. } => "use only the part after `else`",
                Unwrap::If { .. } => "leave out this block, because it never runs",
            };
            self.report(
                Diagnostic::error("this is always `none`", inner.span)
                    .with_code("always-none")
                    .with_help(help),
            );
            return (ExprInfo::error(), None, false);
        }
        match info.ty.clone() {
            Type::Fallible { ok, err } if is_if && matches!(*ok, Type::Optional(_)) => {
                let Unwrap::If { name, other } = way else { unreachable!("`is_if` says so") };
                self.fails_or_none(name, inner, &err, other);
                (ExprInfo::error(), None, false)
            }
            Type::Fallible { ok, .. } if is_if && *ok == Type::Void && !self.has_nothing => {
                self.only_fails(inner);
                (ExprInfo::error(), None, false)
            }
            Type::Fallible { ok, err } => {
                if !has_err_binding && matches!(ok.as_ref(), Type::Optional(_)) {
                    let can_try = self.error_type.as_ref() == Some(&*err);
                    let help = if can_try { "with `try` or `else err { ... }`" } else { "with `else err { ... }`" };
                    let found = Diagnostic::error(format!("ambiguous `else` on `{ok} fails {err}`"), span)
                        .with_code("ambiguous-else")
                        .with_help(format!("handle the error first {help}"));
                    self.report(found);
                    return (ExprInfo::error(), None, false);
                }
                if !has_err_binding && self.registry.closing_of(&err) != Closing::Nothing {
                    self.close_later(ClosingValue {
                        types: vec![(*err).clone()],
                        borrows: info.err_borrows.clone(),
                        value_depth: info.err_depth,
                        place: None,
                    });
                }
                let em = ErrMeta {
                    ty: *err,
                    depth: info.err_depth,
                    borrows: info.err_borrows,
                };
                (
                    ExprInfo {
                        ty: *ok,
                        value_depth: info.value_depth,
                        write_depth: info.write_depth,
                        borrowed_vars: info.borrowed_vars,
                        ..ExprInfo::error()
                    },
                    Some(em),
                    true,
                )
            }
            Type::Optional(opt_inner) => {
                if has_err_binding {
                    self.no_error_of_optional(after_if, span);
                }
                if let Some(place) = &info.place
                    && place.kind != PlaceKind::DirectVar
                    && !self.copies_item(&opt_inner, inner.span)
                {
                    self.check_place_not_locked(place, false, "borrow", inner.span);
                    // `&T` keeps the whole `T`, even when `T` is a pointer.
                    let whole = self.findings.open_sites.contains(&inner.span);
                    if matches!(*opt_inner, Type::Ref { .. }) && !whole {
                        let found = self.borrow_behind(&info, &opt_inner, false, inner.span);
                        return (found, None, true);
                    }
                    let pointee_flat = !self.contains_borrow(&opt_inner);
                    let borrowed_ty = Type::make_ref(false, (*opt_inner).clone());
                    let mut borrows =
                        self.derive_place_borrows(place, false, pointee_flat, true, inner.span);
                    if !place.through_ref && place.root.is_none() {
                        for b in self.to_new_value(&info, false, inner.span) {
                            push_borrow_unique(&mut borrows, b);
                        }
                    }
                    let depth = if pointee_flat {
                        place.place_depth
                    } else {
                        place.place_depth.max(self.place_content_depth(place, &info))
                    };
                    return (
                        ExprInfo {
                            ty: borrowed_ty,
                            value_depth: depth,
                            borrowed_vars: borrows,
                            ..ExprInfo::error()
                        },
                        None,
                        true,
                    );
                }

                if let Some(place) = info.place.clone() {
                    self.check_place_not_locked(&place, false, "use", inner.span);
                    self.materialize_place_value(&mut info);
                }
                self.consume_value(&info, inner.span);
                let (out_depth, out_wdepth, out_borrows) = if self.contains_borrow(&opt_inner) {
                    (info.value_depth, info.write_depth, info.borrowed_vars)
                } else {
                    (0, usize::MAX, Vec::new())
                };
                (
                    ExprInfo {
                        ty: *opt_inner,
                        value_depth: out_depth,
                        write_depth: out_wdepth,
                        borrowed_vars: out_borrows,
                        ..ExprInfo::error()
                    },
                    None,
                    true,
                )
            }
            other => {
                let found = match way {
                    Unwrap::Else { .. } => {
                        let message = format!("`else` requires an optional (`T?`) or `fails` expression, found `{other}`");
                        let help = self.wait_first(&other, Some(inner), " else ...");
                        let help = help.or_else(|| self.parks_always(inner, "else"));
                        let found = Diagnostic::error(message, span).with_code("wrong-else").with_some_help(help);
                        self.why_no_error(inner, found)
                    }
                    Unwrap::If { .. } if other == Type::Void => self.gives_nothing(inner),
                    Unwrap::If { .. } if other.is_never() => {
                        Diagnostic::error("this never gives a value", inner.span).with_code("condition-type")
                    }
                    Unwrap::If { name: Ident { name, .. }, .. } => {
                        let message = format!("this `if` needs a condition, because `{other}` is never `none`");
                        let help = format!("write the condition after a `;`, as in `if let {name} = ...; {name} < 50 {{ ... }}`");
                        Diagnostic::error(message, inner.span).with_code("condition-type").with_help(help)
                    }
                };
                self.report(found);
                (ExprInfo::error(), None, false)
            }
        }
    }
}

/// What handles the error of a call.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum After {
    Try,
    /// `else err { .. }`
    NamedElse,
    Else,
}

/// What takes the value out of a `T?`.
#[derive(Clone, Copy)]
pub(super) enum Unwrap<'e> {
    /// `value else ..`, or `value else name { .. }`.
    Else { has_name: bool },
    /// `if let name = value { .. }`, with what comes after the block.
    If { name: &'e Ident, other: Option<&'e ElseBranch> },
}

impl<'e> Unwrap<'e> {
    /// The name of the error in `if let x = value { .. } else err { .. }`, and the block with it.
    fn name_after_if(&self) -> Option<(&'e Ident, &'e Block)> {
        match self {
            Unwrap::If { other: Some(ElseBranch::Named(name, block)), .. } => Some((name, block)),
            _ => None,
        }
    }
}

/// The variable of `if let x = value { .. }`, before the block.
struct IfLet<'a> {
    name: &'a Ident,
    mutable: bool,
    ty: Type,
    value: &'a Expr,
    info: ExprInfo,
    /// If `value` is a variable: that variable in the `else`.
    empty: Option<(VarId, SharedVar)>,
    /// If `value` can fail: its error.
    error: Option<ErrMeta>,
}

/// What an arm of a `when` leaves in the value that it is over.
struct Left {
    /// The variable that the value is in, as it was before the `when`.
    variable: Option<(VarId, SharedVar)>,
    /// True if no pointer can be in there.
    holds_nothing: bool,
    /// The types in there with values that use their pointers when they close.
    closing: Vec<Type>,
}

/// False if working out `expr`, which gives a `bool`, only reads variables.
fn can_change_variables(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(_) | ExprKind::Ident(_) => false,
        ExprKind::Field { object, .. } => can_change_variables(object),
        ExprKind::Index { object: a, index: b } | ExprKind::Binary { left: a, right: b, .. } => {
            can_change_variables(a) || can_change_variables(b)
        }
        ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => can_change_variables(expr),
        _ => true,
    }
}
