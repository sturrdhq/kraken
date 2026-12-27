use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::names::{REPORTED, without_modules};
use crate::span::{Diagnostic, Span};
use crate::types::{ConstDef, ConstVal, FloatType, IntType, Type, is_const_type};

use super::decls::{ProgramChecker, check_array_size_limits};
use super::wording::{count, how_to_fit, in_module_of, or_similar};
use super::{is_builtin_function, is_builtin_type};

/// The constants of the program.
#[derive(Default)]
pub(super) struct Consts<'p> {
    items: &'p [Item],
    decls: HashMap<&'p str, &'p ConstDecl>,
    order: Vec<&'p ConstDecl>,
    /// The ones that are being worked out now. Each needs the one after it.
    resolving: Vec<&'p str>,
    done: HashSet<&'p str>,
    /// Whether this is a part that doesn't count, as `b` in `true ? a : b`.
    is_skipped: bool,
}

impl Consts<'_> {
    /// Functions aren't in the registry yet when the length of an array is worked out.
    fn is_function(&self, name: &str) -> bool {
        self.items.iter().any(|item| matches!(item, Item::Fn(f) if f.name.name == name))
    }
}

impl<'p> ProgramChecker<'p> {
    /// Finds all constants, so that each can be worked out as soon as something needs it.
    pub(super) fn collect_consts(&mut self, program: &'p Program) {
        self.consts.items = &program.items;
        for item in &program.items {
            let Item::Const(c) = item else {
                continue;
            };
            let name = c.name.name.as_str();
            if is_builtin_type(name) || is_builtin_function(name) {
                let what = if is_builtin_type(name) { "type" } else { "function" };
                self.error(format!("cannot redefine built-in {what} `{name}`"), c.name.span);
                continue;
            }
            if c.value.is_none() && self.consts.decls.contains_key(name) {
                // `names::resolve` has reported it.
                continue;
            }
            if let Some(first) = self.consts.decls.get(name) {
                let found = Diagnostic::error(format!("duplicate constant `{name}`"), c.name.span)
                    .with_label(first.name.span, "first defined here");
                self.report(found);
                continue;
            }
            self.consts.decls.insert(name, c);
            self.consts.order.push(c);
        }
    }

    /// Works out the constants that no length needed, and compares all names with those of types and functions.
    pub(super) fn resolve_consts(&mut self) {
        let order = std::mem::take(&mut self.consts.order);
        for c in &order {
            let name = c.name.name.as_str();
            let function = self.registry.functions.get(name).map(|sig| sig.places.name);
            let function = function.or_else(|| self.templates.functions.get(name).map(|t| t.decl.name.span));
            let ty = self.registry.type_places.get(name).copied();
            if let Some((what, place)) = ty.map(|at| ("type", at)).or(function.map(|at| ("function", at))) {
                let message = format!("constant `{name}` conflicts with existing {what} `{name}`");
                self.report(Diagnostic::error(message, c.name.span).with_label(place, "defined here"));
                self.consts.decls.remove(name);
                self.registry.consts.remove(name);
            }
        }
        for c in &order {
            self.resolve_one_const(&c.name.name);
        }
    }

    /// Works out the length of an array, if that wasn't done yet.
    pub(super) fn work_out_length(&mut self, len: &ConstLen) {
        if len.value().is_none() {
            let outer = std::mem::take(&mut self.consts.is_skipped);
            let found = self.eval_length(&len.expr);
            self.consts.is_skipped = outer;
            len.set(found);
        }
    }

    fn eval_length(&mut self, expr: &Expr) -> Option<usize> {
        let (ty, value) = self.eval_const_expr(expr, None)?;
        let place = match &expr.kind {
            ExprKind::Ident(name) => self.consts.decls.get(name.as_str()).map(|c| c.name.span),
            _ => None,
        };
        let found = match value {
            ConstVal::Int(len, false, _) if len <= MAX_ARRAY_LEN as u128 => return Some(len as usize),
            ConstVal::Int(len, false, _) => array_too_long(len, expr.span),
            ConstVal::Int(len, true, _) => {
                Diagnostic::error(format!("the length of an array can't be negative, but this is `-{len}`"), expr.span)
            }
            _ => Diagnostic::error(format!("the length of an array must be an integer, but this is `{ty}`"), expr.span),
        };
        let found = found.with_code("array-length");
        self.report(match place {
            Some(place) => found.with_label(place, "defined here"),
            None => found,
        });
        None
    }

    fn resolve_one_const(&mut self, name: &str) -> Option<ConstDef> {
        let decl = *self.consts.decls.get(name)?;
        let name = decl.name.name.as_str();
        if self.consts.done.contains(name) {
            return self.registry.consts.get(name).cloned();
        }
        self.consts.resolving.push(name);
        let outer = std::mem::take(&mut self.consts.is_skipped);
        let def = self.eval_const(decl);
        self.consts.is_skipped = outer;
        self.consts.resolving.pop();
        self.consts.done.insert(name);
        if let Some(def) = &def {
            self.registry.consts.insert(name.to_string(), def.clone());
        } else {
            self.registry.wrong_consts.insert(name.to_string());
        }
        def
    }

    fn eval_const(&mut self, decl: &ConstDecl) -> Option<ConstDef> {
        let name = &decl.name.name;
        let Some(value) = &decl.value else {
            let ty = self.type_of_c_const(decl.ty.as_ref()?)?;
            return Some(ConstDef { name: name.to_string(), ty, value: ConstVal::InC, span: decl.name.span });
        };
        let mut expected: Option<Type> = None;
        let mut declared_invalid = false;
        if let Some(te) = &decl.ty {
            let ty = self.resolve_value_type(te);
            if ty.is_error() {
                declared_invalid = true;
            } else if !is_const_type(&ty) {
                self.report_non_const_type(&ty, te.span);
                declared_invalid = true;
            } else {
                check_array_size_limits(&self.registry, &ty, te.span, &mut self.diagnostics);
                expected = Some(ty);
            }
        }

        let evaluated = if declared_invalid {
            None
        } else {
            self.eval_const_expr(value, expected.as_ref())
        };

        let (val_ty, val) = evaluated?;
        let final_ty = if let Some(exp) = expected {
            if val_ty != exp {
                let message = format!("type mismatch in constant `{name}`: expected `{exp}`, found `{val_ty}`");
                let help = (exp.is_numeric() && val_ty.is_numeric()).then(|| format!("convert explicitly with `as {exp}`"));
                self.report(Diagnostic::error(message, value.span).with_some_help(help));
                return None;
            }
            exp
        } else {
            if !is_const_type(&val_ty) {
                self.report_non_const_type(&val_ty, value.span);
                return None;
            }
            check_array_size_limits(&self.registry, &val_ty, decl.span, &mut self.diagnostics);
            val_ty
        };

        Some(ConstDef {
            name: name.to_string(),
            ty: final_ty,
            value: val,
            span: decl.name.span,
        })
    }

    fn report_non_const_type(&mut self, ty: &Type, span: Span) {
        let mut diag = Diagnostic::error(format!("type `{ty}` cannot be a constant"), span);
        match ty {
            Type::Str => {
                diag = diag.with_help("use `&str` for a constant string");
            }
            Type::List(elem) => {
                diag = diag.with_help(format!("use a fixed array type such as `[{elem}; N]`"));
            }
            _ => {}
        }
        self.diagnostics.push(diag);
    }

    fn eval_const_expr(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
    ) -> Option<(Type, ConstVal)> {
        match &expr.kind {
            ExprKind::Literal(lit) => self.eval_const_literal(lit, false, expected, expr.span),

            ExprKind::Ident(name) => {
                if name == REPORTED {
                    return None;
                }
                if let Some(pos) = self.consts.resolving.iter().position(|n| n == name) {
                    if self.consts.resolving.len() - pos == 1 {
                        self.error(format!("constant `{name}` depends on itself"), expr.span);
                    } else {
                        let mut chain = self.consts.resolving[pos..].to_vec();
                        chain.push(name.as_str());
                        self.error(format!("constant cycle: {}", chain.join(" -> ")), expr.span);
                    }
                    return None;
                }
                if self.consts.decls.contains_key(name.as_str()) {
                    let def = self.resolve_one_const(name)?;
                    if def.value == ConstVal::InC {
                        let message = format!("the value of `{}` is in a C header, so it isn't known yet here", without_modules(name));
                        let help = "work it out in a function, or write a constant with the number itself";
                        self.report(Diagnostic::error(message, expr.span).with_code("c-constant").with_help(help));
                        return None;
                    }
                    return Some((def.ty, def.value));
                }
                if self.consts.is_function(name) {
                    self.error("constant value must be known at compile time", expr.span);
                } else if self.registry.type_places.contains_key(name) || is_builtin_type(name) {
                    self.error(format!("`{name}` is a type, not a constant"), expr.span);
                } else {
                    let found = Diagnostic::error(format!("cannot find constant `{name}`"), expr.span);
                    let known = self.consts.decls.iter().map(|(name, decl)| (*name, decl.name.span));
                    self.report(or_similar(found, name, in_module_of(name, known), "defined here"));
                }
                None
            }

            ExprKind::Field { object, field } => {
                if let ExprKind::Ident(type_name) = &object.kind {
                    if let Some(it) = IntType::from_name(type_name) {
                        return match field.name.as_str() {
                            "min" => {
                                let val = if it.is_signed() {
                                    ConstVal::Int(it.max_neg_magnitude(), true, it)
                                } else {
                                    ConstVal::Int(0, false, it)
                                };
                                Some((Type::Int(it), val))
                            }
                            "max" => Some((Type::Int(it), ConstVal::Int(it.max_unsigned(), false, it))),
                            _ => {
                                let message = format!("integer type `{type_name}` has no constant `{}`", field.name);
                                let known = IntType::CONSTANTS.map(|name| (name, Span::default()));
                                let found = Diagnostic::error(message, field.span);
                                self.report(or_similar(found, &field.name, known, ""));
                                None
                            }
                        };
                    }
                    if let Some(ft) = FloatType::from_name(type_name) {
                        return match field.name.as_str() {
                            "min" => {
                                let v = match ft {
                                    FloatType::F32 => -(f32::MAX as f64),
                                    FloatType::F64 => -f64::MAX,
                                };
                                Some((Type::Float(ft), ConstVal::Float(v, ft)))
                            }
                            "max" => {
                                let v = match ft {
                                    FloatType::F32 => f32::MAX as f64,
                                    FloatType::F64 => f64::MAX,
                                };
                                Some((Type::Float(ft), ConstVal::Float(v, ft)))
                            }
                            "inf" => Some((Type::Float(ft), ConstVal::Float(f64::INFINITY, ft))),
                            "nan" => Some((Type::Float(ft), ConstVal::Float(f64::NAN, ft))),
                            _ => {
                                let message = format!("float type `{type_name}` has no constant `{}`", field.name);
                                let known = FloatType::CONSTANTS.map(|name| (name, Span::default()));
                                let found = Diagnostic::error(message, field.span);
                                self.report(or_similar(found, &field.name, known, ""));
                                None
                            }
                        };
                    }
                }
                self.error("constant value must be known at compile time", expr.span);
                None
            }

            ExprKind::Unary { op, expr: inner } => {
                self.eval_const_unary(*op, inner, expected, expr.span)
            }

            ExprKind::Binary { left, op, right } => {
                self.eval_const_binary(left, *op, right, expected, expr.span)
            }

            ExprKind::Cast { expr: inner, ty } => {
                let dst_ty = self.resolve_value_type(ty);
                let wanted = inner.cast_expects(&dst_ty);
                let (src_ty, src_val) = self.eval_const_expr(inner, wanted)?;
                if dst_ty.is_error() {
                    return None;
                }
                if !is_valid_const_cast(&src_ty, &dst_ty) {
                    self.error(format!("cannot cast `{src_ty}` to `{dst_ty}`"), expr.span);
                    return None;
                }
                let val = eval_cast_val(&src_val, &dst_ty)?;
                Some((dst_ty, val))
            }

            ExprKind::List(elems) => {
                let Some(Type::Array(elem_ty, exp_len)) = expected else {
                    let elem_hint = if let Some(first) = elems.first()
                        && let Some((t, _)) = self.eval_const_expr(first, None)
                    {
                        format!("{t}")
                    } else {
                        "T".to_string()
                    };
                    let mut diag = Diagnostic::error(
                        format!("type `[{elem_hint}]` cannot be a constant"),
                        expr.span,
                    );
                    diag = diag.with_help(format!(
                        "use a fixed array type such as `[{elem_hint}; {}]`",
                        elems.len()
                    ));
                    self.diagnostics.push(diag);
                    return None;
                };
                if elems.len() != *exp_len {
                    self.error(
                        format!(
                            "array length mismatch: expected {}, found {}",
                            count(*exp_len, "element"),
                            elems.len()
                        ),
                        expr.span,
                    );
                    return None;
                }
                let mut vals = Vec::with_capacity(elems.len());
                let mut ok = true;
                for elem in elems {
                    match self.eval_const_expr(elem, Some(elem_ty)) {
                        Some((et, ev)) => {
                            if et != **elem_ty {
                                self.error(
                                    format!("array element type mismatch: expected `{elem_ty}`, found `{et}`"),
                                    elem.span,
                                );
                                ok = false;
                            } else {
                                vals.push(ev);
                            }
                        }
                        None => ok = false,
                    }
                }
                if !ok {
                    return None;
                }
                Some((
                    Type::Array(elem_ty.clone(), *exp_len),
                    ConstVal::Array {
                        elem_ty: (**elem_ty).clone(),
                        elems: vals,
                    },
                ))
            }

            ExprKind::ArrayRepeat { value, len } => {
                if let ArrayLen::Constant(len) = len {
                    self.work_out_length(len);
                }
                let len = len.get()?;
                let elem_expected = match expected {
                    Some(Type::Array(elem_ty, exp_len)) => {
                        if len != *exp_len {
                            self.error(
                                format!("array length mismatch: expected {}, found {len}", count(*exp_len, "element")),
                                expr.span,
                            );
                            return None;
                        }
                        Some(elem_ty.as_ref())
                    }
                    _ => None,
                };
                let (elem_ty, elem_val) =
                    self.eval_const_expr(value, elem_expected)?;
                if let Some(exp) = elem_expected
                    && elem_ty != *exp
                {
                    self.error(
                        format!("array element type mismatch: expected `{exp}`, found `{elem_ty}`"),
                        value.span,
                    );
                    return None;
                }
                if !is_const_type(&elem_ty) {
                    self.report_non_const_type(&elem_ty, value.span);
                    return None;
                }
                Some((
                    Type::Array(Box::new(elem_ty.clone()), len),
                    ConstVal::ArrayRepeat {
                        elem_ty,
                        elem: Box::new(elem_val),
                        len,
                    },
                ))
            }

            ExprKind::Index { object, index } => {
                let (obj_ty, obj_val) = self.eval_const_expr(object, None)?;
                let Type::Array(elem_ty, len) = obj_ty else {
                    self.error("constant value must be known at compile time", expr.span);
                    return None;
                };
                let (idx_ty, idx_val) = self.eval_const_expr(
                    index,
                    Some(&Type::Int(IntType::Usize)))?;
                if !idx_ty.is_int() {
                    self.error(
                        format!("array index must be an integer, found `{idx_ty}`"),
                        index.span,
                    );
                    return None;
                }
                let ConstVal::Int(mag, neg, _) = idx_val else {
                    return None;
                };
                // The type counts here, and not which item it is.
                let (mag, neg) = if self.consts.is_skipped && len > 0 { (0, false) } else { (mag, neg) };
                if neg {
                    self.error(
                        format!("negative array index -{mag} is out of bounds for fixed array of length {len}"),
                        index.span,
                    );
                    return None;
                }
                if mag >= len as u128 {
                    self.error(
                        format!("array index {mag} is out of bounds for fixed array of length {len}"),
                        index.span,
                    );
                    return None;
                }
                let elem = match obj_val {
                    ConstVal::Array { mut elems, .. } => elems.swap_remove(mag as usize),
                    ConstVal::ArrayRepeat { elem, .. } => *elem,
                    _ => return None,
                };
                Some((*elem_ty, elem))
            }

            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let (cty, cval) = self.eval_const_expr(cond, Some(&Type::Bool))?;
                if cty != Type::Bool {
                    self.error(
                        format!("ternary condition must be `bool`, found `{cty}`"),
                        cond.span,
                    );
                    return None;
                }
                let is_true = matches!(cval, ConstVal::Bool(true));
                let (tty, tval) = self.eval_part(then_expr, expected, is_true)?;
                let else_exp = expected.or(Some(&tty));
                let (ety, eval) = self.eval_part(else_expr, else_exp, !is_true)?;
                if tty != ety {
                    self.error(
                        format!("ternary branches have incompatible types `{tty}` and `{ety}`"),
                        expr.span,
                    );
                    return None;
                }
                match cval {
                    ConstVal::Bool(true) => Some((tty, tval)),
                    ConstVal::Bool(false) => Some((ety, eval)),
                    _ => None,
                }
            }

            _ => {
                self.error("constant value must be known at compile time", expr.span);
                None
            }
        }
    }

    fn eval_const_literal(
        &mut self,
        lit: &Literal,
        neg: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> Option<(Type, ConstVal)> {
        match lit {
            Literal::Int { value, suffix } => {
                let it = match suffix {
                    Some(s) => IntType::from_suffix(*s),
                    None => match expected {
                        Some(Type::Int(it)) => *it,
                        _ => IntType::I64,
                    },
                };
                if neg {
                    if !it.is_signed() {
                        self.error(
                            format!("cannot negate unsigned integer type `{}`", it.as_str()),
                            span,
                        );
                        return None;
                    }
                    if !it.fits_negative(*value) {
                        self.error(
                            format!("integer literal `-{value}` does not fit in `{}`", it.as_str()),
                            span,
                        );
                        return None;
                    }
                    let is_neg = *value != 0;
                    Some((Type::Int(it), ConstVal::Int(*value, is_neg, it)))
                } else {
                    if !it.fits_positive(*value) {
                        self.error(
                            format!("integer literal `{value}` does not fit in `{}`", it.as_str()),
                            span,
                        );
                        return None;
                    }
                    Some((Type::Int(it), ConstVal::Int(*value, false, it)))
                }
            }
            Literal::Float { value, single, suffix } => {
                let ft = match suffix {
                    Some(s) => FloatType::from_suffix(*s),
                    None => match expected {
                        Some(Type::Float(ft)) => *ft,
                        _ => FloatType::F64,
                    },
                };
                if ft == FloatType::F32 && single.is_infinite() {
                    self.error("float literal is too large for `f32`", span);
                    return None;
                }
                Some((Type::Float(ft), ConstVal::Float(ft.of_literal(*value, *single, neg), ft)))
            }
            Literal::Char(c) => Some((Type::Char, ConstVal::Char(*c))),
            Literal::Bool(b) => Some((Type::Bool, ConstVal::Bool(*b))),
            Literal::Str(s) => Some((Type::StrView, ConstVal::StrView(s.clone()))),
            Literal::None => {
                self.error("`none` cannot be a constant", span);
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_const_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Option<(Type, ConstVal)> {
        match op {
            UnaryOp::Neg => {
                if let ExprKind::Literal(lit @ (Literal::Int { .. } | Literal::Float { .. })) = &inner.kind {
                    return self.eval_const_literal(lit, true, expected, span);
                }
                let (ty, val) = self.eval_const_expr(inner, expected)?;
                match val {
                    ConstVal::Int(mag, neg, it) => {
                        if !it.is_signed() {
                            self.error(
                                format!("cannot apply unary `-` to unsigned type `{}`", it.as_str()),
                                span,
                            );
                            return None;
                        }
                        if neg && mag == it.max_neg_magnitude() {
                            let found = does_not_fit(&format!("-(-{mag})"), it, span);
                            return Some((ty, self.not_calculated(found, it)?));
                        }
                        Some((ty, ConstVal::Int(mag, !neg && mag != 0, it)))
                    }
                    ConstVal::Float(v, ft) => {
                        let out = if ft == FloatType::F32 { ((-v) as f32) as f64 } else { -v };
                        Some((ty, ConstVal::Float(out, ft)))
                    }
                    _ => {
                        self.error(format!("cannot apply unary `-` to `{ty}`"), span);
                        None
                    }
                }
            }
            UnaryOp::Not => {
                let (ty, val) = self.eval_const_expr(inner, Some(&Type::Bool))?;
                match val {
                    ConstVal::Bool(b) => Some((Type::Bool, ConstVal::Bool(!b))),
                    _ => {
                        self.error(format!("`!` requires `bool`, found `{ty}`"), span);
                        None
                    }
                }
            }
            UnaryOp::BitNot => {
                let (ty, val) = self.eval_const_expr(inner, expected)?;
                match val {
                    ConstVal::Int(mag, neg, it) => {
                        let raw = !int_to_bits(mag, neg, it);
                        let (m, n) = bits_to_int(raw, it);
                        Some((ty, ConstVal::Int(m, n, it)))
                    }
                    _ => {
                        self.error(format!("`~` requires an integer, found `{ty}`"), span);
                        None
                    }
                }
            }
            UnaryOp::Ref | UnaryOp::RefMut | UnaryOp::Deref => {
                self.error("constant value must be known at compile time", span);
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_const_binary(
        &mut self,
        left: &Expr,
        op: BinaryOp,
        right: &Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Option<(Type, ConstVal)> {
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
            expected
        } else if matches!(op, BinaryOp::And | BinaryOp::Or) {
            Some(&Type::Bool)
        } else {
            None
        };

        let ((lty, lval), (rty, rval)) = if left_expected.is_none()
            && is_untyped_numeric(left)
            && !is_untyped_numeric(right)
        {
            let (rty, rval) = self.eval_const_expr(right, None)?;
            let l_exp = rty.is_numeric().then_some(&rty);
            let (lty, lval) = self.eval_const_expr(left, l_exp)?;
            ((lty, lval), (rty, rval))
        } else {
            let (lty, lval) = self.eval_const_expr(left, left_expected)?;
            let (right_expected, counts) = match op {
                BinaryOp::And => (Some(&Type::Bool), !matches!(lval, ConstVal::Bool(false))),
                BinaryOp::Or => (Some(&Type::Bool), !matches!(lval, ConstVal::Bool(true))),
                _ => (Some(&lty), true),
            };
            let (rty, rval) = self.eval_part(right, right_expected, counts)?;
            ((lty, lval), (rty, rval))
        };

        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                if !lty.is_numeric() || lty != rty {
                    let message = format!("cannot apply `{}` to `{lty}` and `{rty}`", op.as_str());
                    self.report(Diagnostic::error(message, span).with_some_help(how_to_fit(&lty, &rty)));
                    return None;
                }
                match (lval, rval) {
                    (ConstVal::Int(lm, ln, it), ConstVal::Int(rm, rn, _)) => {
                        let out = self.eval_int_arith(op, lm, ln, rm, rn, it, span)?;
                        Some((lty, out))
                    }
                    (ConstVal::Float(a, ft), ConstVal::Float(b, _)) => {
                        let raw = match op {
                            BinaryOp::Add => a + b,
                            BinaryOp::Sub => a - b,
                            BinaryOp::Mul => a * b,
                            BinaryOp::Div => a / b,
                            BinaryOp::Rem => a % b,
                            _ => unreachable!(),
                        };
                        let out = if ft == FloatType::F32 { (raw as f32) as f64 } else { raw };
                        Some((lty, ConstVal::Float(out, ft)))
                    }
                    _ => None,
                }
            }
            BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Shl | BinaryOp::Shr => {
                if !lty.is_int() || lty != rty {
                    let message = format!("cannot apply `{}` to `{lty}` and `{rty}`", op.as_str());
                    self.report(Diagnostic::error(message, span).with_some_help(how_to_fit(&lty, &rty)));
                    return None;
                }
                let (ConstVal::Int(lm, ln, it), ConstVal::Int(rm, rn, _)) = (lval, rval) else {
                    return None;
                };
                let out = self.eval_int_arith(op, lm, ln, rm, rn, it, span)?;
                Some((lty, out))
            }
            BinaryOp::Eq | BinaryOp::NotEq => {
                if lty != rty {
                    let message = format!("cannot compare `{lty}` and `{rty}` with `{}`", op.as_str());
                    self.report(Diagnostic::error(message, span).with_some_help(how_to_fit(&lty, &rty)));
                    return None;
                }
                let eq = const_val_eq(&lval, &rval);
                Some((Type::Bool, ConstVal::Bool(if op == BinaryOp::Eq { eq } else { !eq })))
            }
            BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                let ordered = lty.is_numeric() || matches!(lty, Type::Char | Type::StrView);
                if !ordered || lty != rty {
                    let message = format!("cannot order `{lty}` and `{rty}` with `{}`", op.as_str());
                    self.report(Diagnostic::error(message, span).with_some_help(how_to_fit(&lty, &rty)));
                    return None;
                }
                let res = match (lval, rval) {
                    (ConstVal::Int(lm, ln, it), ConstVal::Int(rm, rn, _)) => {
                        let ord = cmp_int(lm, ln, rm, rn, it);
                        match op {
                            BinaryOp::Lt => ord.is_lt(),
                            BinaryOp::LtEq => ord.is_le(),
                            BinaryOp::Gt => ord.is_gt(),
                            BinaryOp::GtEq => ord.is_ge(),
                            _ => unreachable!(),
                        }
                    }
                    (ConstVal::Float(a, _), ConstVal::Float(b, _)) => match op {
                        BinaryOp::Lt => a < b,
                        BinaryOp::LtEq => a <= b,
                        BinaryOp::Gt => a > b,
                        BinaryOp::GtEq => a >= b,
                        _ => unreachable!(),
                    },
                    (ConstVal::Char(a), ConstVal::Char(b)) => match op {
                        BinaryOp::Lt => a < b,
                        BinaryOp::LtEq => a <= b,
                        BinaryOp::Gt => a > b,
                        BinaryOp::GtEq => a >= b,
                        _ => unreachable!(),
                    },
                    (ConstVal::StrView(a), ConstVal::StrView(b)) => match op {
                        BinaryOp::Lt => a < b,
                        BinaryOp::LtEq => a <= b,
                        BinaryOp::Gt => a > b,
                        BinaryOp::GtEq => a >= b,
                        _ => unreachable!(),
                    },
                    _ => return None,
                };
                Some((Type::Bool, ConstVal::Bool(res)))
            }
            BinaryOp::And | BinaryOp::Or => {
                if lty != Type::Bool || rty != Type::Bool {
                    self.error(
                        format!("logical `{}` requires `bool` operands, found `{lty}` and `{rty}`", op.as_str()),
                        span,
                    );
                    return None;
                }
                let (ConstVal::Bool(a), ConstVal::Bool(b)) = (lval, rval) else {
                    return None;
                };
                let res = if op == BinaryOp::And { a && b } else { a || b };
                Some((Type::Bool, ConstVal::Bool(res)))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_int_arith(
        &mut self,
        op: BinaryOp,
        lm: u128,
        ln: bool,
        rm: u128,
        rn: bool,
        it: IntType,
        span: Span,
    ) -> Option<ConstVal> {
        let bits = it.bits();
        let lb = int_to_bits(lm, ln, it);
        let rb = int_to_bits(rm, rn, it);
        // Bits of the result, or None if it doesn't fit in 128 bits.
        let raw = match op {
            BinaryOp::BitAnd => Some(lb & rb),
            BinaryOp::BitOr => Some(lb | rb),
            BinaryOp::BitXor => Some(lb ^ rb),
            BinaryOp::Shl | BinaryOp::Shr if rn || rm >= bits as u128 => {
                let message = format!("cannot shift {} by {}", an(it), count_bits(rm, rn));
                let help = format!("the number of bits must be 0 to {}", bits - 1);
                return self.not_calculated(Diagnostic::error(message, span).with_help(help), it);
            }
            BinaryOp::Shl => Some(lb << rm),
            BinaryOp::Shr if it.is_signed() => Some((sign_extend_i128(lb, bits) >> rm) as u128),
            BinaryOp::Shr => Some(lb >> rm),
            BinaryOp::Div | BinaryOp::Rem if rm == 0 => {
                let what = if op == BinaryOp::Div { "division" } else { "remainder" };
                return self.not_calculated(Diagnostic::error(format!("{what} by zero in constant expression"), span), it);
            }
            _ if it.is_signed() => {
                let (a, b) = (sign_extend_i128(lb, bits), sign_extend_i128(rb, bits));
                let out = match op {
                    BinaryOp::Add => a.checked_add(b),
                    BinaryOp::Sub => a.checked_sub(b),
                    BinaryOp::Mul => a.checked_mul(b),
                    BinaryOp::Div => a.checked_div(b),
                    // The result would be 0, but the processor can't do it, and Rust refuses it too.
                    _ if b == -1 && a == sign_extend_i128(1 << (bits - 1), bits) => None,
                    _ => a.checked_rem(b),
                };
                out.filter(|&out| sign_extend_i128(out as u128, bits) == out).map(|out| out as u128)
            }
            _ => {
                let out = match op {
                    BinaryOp::Add => lb.checked_add(rb),
                    BinaryOp::Sub => lb.checked_sub(rb),
                    BinaryOp::Mul => lb.checked_mul(rb),
                    BinaryOp::Div => lb.checked_div(rb),
                    _ => lb.checked_rem(rb),
                };
                out.filter(|&out| out & !bit_mask(bits) == 0)
            }
        };
        let Some(raw) = raw else {
            let sign = |neg| if neg { "-" } else { "" };
            let calculation = format!("{}{lm} {} {}{rm}", sign(ln), op.as_str(), sign(rn));
            return self.not_calculated(does_not_fit(&calculation, it, span), it);
        };
        let (m, n) = bits_to_int(raw, it);
        Some(ConstVal::Int(m, n, it))
    }

    /// Reports a calculation without a result. In a part of a constant that doesn't count, such as `N - 5` in
    /// `N > 5 ? N - 5 : 0`, it only matters which type it has.
    fn not_calculated(&mut self, found: Diagnostic, it: IntType) -> Option<ConstVal> {
        if self.consts.is_skipped {
            return Some(ConstVal::Int(0, false, it));
        }
        self.report(found);
        None
    }

    /// Works out a part of a constant that only counts if `counts` is true.
    fn eval_part(&mut self, expr: &Expr, expected: Option<&Type>, counts: bool) -> Option<(Type, ConstVal)> {
        let outer = self.consts.is_skipped;
        self.consts.is_skipped = outer || !counts;
        let found = self.eval_const_expr(expr, expected);
        self.consts.is_skipped = outer;
        found
    }
}

fn an(it: IntType) -> String {
    format!("{} `{}`", if it.as_str().starts_with('i') { "an" } else { "a" }, it.as_str())
}

fn count_bits(amount: u128, is_negative: bool) -> String {
    format!("{}{amount} bits", if is_negative { "-" } else { "" })
}

fn does_not_fit(calculation: &str, it: IntType, span: Span) -> Diagnostic {
    let message = format!("integer overflow in a constant: `{calculation}` does not fit in `{}`", it.as_str());
    Diagnostic::error(message, span).with_code("constant-overflow")
}

fn is_untyped_numeric(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Int { suffix: None, .. } | Literal::Float { suffix: None, .. }) => true,
        ExprKind::Unary { op: UnaryOp::Neg, expr: inner } => matches!(
            inner.kind,
            ExprKind::Literal(Literal::Int { suffix: None, .. } | Literal::Float { suffix: None, .. })
        ),
        _ => false,
    }
}

fn bit_mask(bits: u32) -> u128 {
    if bits == 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

fn int_to_bits(mag: u128, neg: bool, it: IntType) -> u128 {
    let mask = bit_mask(it.bits());
    if neg {
        mag.wrapping_neg() & mask
    } else {
        mag & mask
    }
}

fn bits_to_int(raw: u128, it: IntType) -> (u128, bool) {
    let bits = it.bits();
    let mask = bit_mask(bits);
    let masked = raw & mask;
    if !it.is_signed() {
        return (masked, false);
    }
    let sign_bit = 1u128 << (bits - 1);
    if (masked & sign_bit) == 0 {
        (masked, false)
    } else {
        let mag = masked.wrapping_neg() & mask;
        (mag, true)
    }
}

fn sign_extend_i128(raw: u128, bits: u32) -> i128 {
    let shift = 128 - bits;
    ((raw << shift) as i128) >> shift
}

fn cmp_int(lm: u128, ln: bool, rm: u128, rn: bool, it: IntType) -> std::cmp::Ordering {
    if it.is_signed() {
        let a = sign_extend_i128(int_to_bits(lm, ln, it), it.bits());
        let b = sign_extend_i128(int_to_bits(rm, rn, it), it.bits());
        a.cmp(&b)
    } else {
        lm.cmp(&rm)
    }
}

fn is_valid_const_cast(src: &Type, dst: &Type) -> bool {
    matches!(
        (src, dst),
        (Type::Int(_) | Type::Float(_), Type::Int(_) | Type::Float(_))
            | (Type::Char, Type::Int(_) | Type::Char)
            | (Type::Int(IntType::U8), Type::Char)
            | (Type::Bool, Type::Int(_) | Type::Bool)
    )
}

fn eval_cast_val(src: &ConstVal, dst: &Type) -> Option<ConstVal> {
    match (src, dst) {
        (ConstVal::Int(mag, neg, sit), Type::Int(dit)) => {
            let bits = int_to_bits(*mag, *neg, *sit);
            let extended = if sit.is_signed() {
                sign_extend_i128(bits, sit.bits()) as u128
            } else {
                bits
            };
            let (m, n) = bits_to_int(extended, *dit);
            Some(ConstVal::Int(m, n, *dit))
        }
        (ConstVal::Int(mag, neg, _), Type::Float(ft)) => {
            // Straight to an `f32`, because a stop at `f64` would round twice.
            let size = match ft {
                FloatType::F32 => (*mag as f32) as f64,
                FloatType::F64 => *mag as f64,
            };
            Some(ConstVal::Float(if *neg { -size } else { size }, *ft))
        }
        (ConstVal::Float(v, _), Type::Float(ft)) => {
            let out = if *ft == FloatType::F32 { (*v as f32) as f64 } else { *v };
            Some(ConstVal::Float(out, *ft))
        }
        (ConstVal::Float(v, _), Type::Int(dit)) => {
            if v.is_nan() {
                return Some(ConstVal::Int(0, false, *dit));
            }
            if dit.is_signed() {
                let min_f = -(dit.max_neg_magnitude() as f64);
                let max_f = dit.max_unsigned() as f64;
                if *v <= min_f {
                    Some(ConstVal::Int(dit.max_neg_magnitude(), true, *dit))
                } else if *v >= max_f {
                    Some(ConstVal::Int(dit.max_unsigned(), false, *dit))
                } else {
                    let iv = *v as i128;
                    let (m, n) = bits_to_int(iv as u128, *dit);
                    Some(ConstVal::Int(m, n, *dit))
                }
            } else {
                let max_f = dit.max_unsigned() as f64;
                if *v <= 0.0 {
                    Some(ConstVal::Int(0, false, *dit))
                } else if *v >= max_f {
                    Some(ConstVal::Int(dit.max_unsigned(), false, *dit))
                } else {
                    let uv = *v as u128;
                    let (m, n) = bits_to_int(uv, *dit);
                    Some(ConstVal::Int(m, n, *dit))
                }
            }
        }
        (ConstVal::Char(c), Type::Char) => Some(ConstVal::Char(*c)),
        (ConstVal::Char(c), Type::Int(dit)) => {
            let (m, n) = bits_to_int(*c as u32 as u128, *dit);
            Some(ConstVal::Int(m, n, *dit))
        }
        (ConstVal::Int(mag, false, IntType::U8), Type::Char) => {
            Some(ConstVal::Char((*mag as u8) as char))
        }
        (ConstVal::Bool(b), Type::Bool) => Some(ConstVal::Bool(*b)),
        (ConstVal::Bool(b), Type::Int(dit)) => Some(ConstVal::Int(u128::from(*b), false, *dit)),
        _ => None,
    }
}

fn const_val_eq(a: &ConstVal, b: &ConstVal) -> bool {
    match (a, b) {
        (ConstVal::Int(lm, ln, _), ConstVal::Int(rm, rn, _)) => lm == rm && ln == rn,
        (ConstVal::Float(x, _), ConstVal::Float(y, _)) => x == y,
        (ConstVal::Char(x), ConstVal::Char(y)) => x == y,
        (ConstVal::Bool(x), ConstVal::Bool(y)) => x == y,
        (ConstVal::StrView(x), ConstVal::StrView(y)) => x == y,
        (ConstVal::Array { elems: a, .. }, ConstVal::Array { elems: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| const_val_eq(x, y))
        }
        (
            ConstVal::ArrayRepeat { elem: a, len: la, .. },
            ConstVal::ArrayRepeat { elem: b, len: lb, .. },
        ) => la == lb && (*la == 0 || const_val_eq(a, b)),
        (
            ConstVal::Array { elems, .. },
            ConstVal::ArrayRepeat { elem, len, .. },
        )
        | (
            ConstVal::ArrayRepeat { elem, len, .. },
            ConstVal::Array { elems, .. },
        ) => elems.len() == *len && elems.iter().all(|x| const_val_eq(x, elem)),
        _ => false,
    }
}
