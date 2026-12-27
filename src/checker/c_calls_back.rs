//! Functions of Kraken that C calls: which types they can have in a declaration, and what can be given to C.

use super::c_types::{c_help, c_pointer, is_plain};
use super::*;
use crate::names::without_modules;

/// C functions that call what they get while anything else is only half done.
const SIGNALS: [&str; 4] = ["signal", "bsd_signal", "sigset", "ssignal"];

/// The function in the type of a parameter of a C function, if it is one that C calls.
fn called_by_c(ty: &Type) -> Option<&FnType> {
    match ty {
        Type::Fn(f) => Some(f),
        ty => ty.as_closure().map(|(_, f)| f),
    }
}

/// What C can give to a function, or get from it.
fn is_known_to_c(ty: &Type) -> bool {
    let is_reference = |ty: &Type| matches!(ty, Type::Ref { inner, .. } if is_plain(inner));
    match ty {
        ty if is_plain(ty) || c_pointer(ty).is_some() || is_reference(ty) => true,
        Type::Optional(inner) => is_reference(inner),
        _ => false,
    }
}

impl ProgramChecker<'_> {
    /// Checks the type of a parameter that is a function, in the declaration of the C function `c`. False if it is
    /// something else.
    pub(super) fn check_c_calls_back(&mut self, c: &Ident, written: &TypeExpr, ty: &Type) -> bool {
        let (Some(f), TypeKind::Fn(parts)) = (called_by_c(ty), &behind_pointer(written).kind) else {
            return false;
        };
        if SIGNALS.contains(&without_modules(&c.name).as_str()) {
            let found = Diagnostic::error("a function of Kraken can't handle a signal", written.span)
                .with_code("c-function")
                .with_note(
                    "a signal can come while a list grows or a text is printed, and then these are only half done",
                )
                .with_help("a server can use `net.stop_on_signals()`");
            self.report(found);
            return true;
        }
        if let Some(error) = &parts.error_type {
            let found = Diagnostic::error("a function that C calls can't fail", error.span)
                .with_code("c-type")
                .with_help("handle the error inside of it, and give C a number that says so");
            self.report(found);
        }
        for (written, ty) in parts.params.iter().zip(&f.params) {
            if !ty.is_error() && !is_known_to_c(ty) {
                self.report(unknown_to_c(&self.registry, ty, written.ty.span));
            }
        }
        if let Some(written) = &parts.return_type
            && !f.return_type.is_error()
            && !is_plain(&f.return_type)
            && c_pointer(&f.return_type).is_none()
        {
            self.report(unknown_to_c(&self.registry, &f.return_type, written.span));
        }
        true
    }
}

fn behind_pointer(written: &TypeExpr) -> &TypeExpr {
    match &written.kind {
        TypeKind::Ref { inner, .. } => inner,
        _ => written,
    }
}

fn unknown_to_c(registry: &TypeRegistry, ty: &Type, span: Span) -> Diagnostic {
    let help = match ty {
        Type::Ref { inner, .. } | Type::Optional(inner) if inner.as_fn().is_some() => {
            "a function that C calls can't get another function yet".to_string()
        }
        Type::Ref { mutable, inner } => match &**inner {
            Type::List(item) | Type::Array(item, _) => {
                let sign = if *mutable { "*mut " } else { "*" };
                format!("C doesn't say how many there are, so write `{sign}{item}`")
            }
            _ => c_help(registry, ty),
        },
        _ => c_help(registry, ty),
    };
    Diagnostic::error(format!("C doesn't know the type `{ty}`"), span).with_code("c-type").with_help(help)
}

fn uses_outside(name: &str, at: Span) -> Diagnostic {
    Diagnostic::error(format!("this closure can't use `{name}`"), at)
        .with_code("c-function")
        .with_note("C only gets the address of its code here, so nothing can come along")
}

impl<'a> FnChecker<'a> {
    /// The type that an argument needs, where a C function wants a function. C only gets an address, so that is the type
    /// of a function value, also for `&fn`.
    pub(super) fn wanted_by_c(wanted: &Type) -> Option<Type> {
        let f = called_by_c(wanted)?;
        Some(Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() })))
    }

    /// Reports the first variable from outside that a closure for C uses. This comes before the closure is checked, because
    /// the other rules for closures say nothing about C.
    pub(super) fn closure_uses_outside(&mut self, sig: &FnSig, args: &'a [CallArg]) -> bool {
        let mut found = Vec::new();
        for (arg, _) in args.iter().zip(&sig.params).filter(|(_, (_, wanted, _))| called_by_c(wanted).is_some()) {
            let ExprKind::Closure(closure) = &arg.value.kind else { continue };
            let mut names: Vec<&str> = Vec::new();
            in_block(&closure.body, &mut |node| match node {
                Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) if !names.contains(&&name[..]) => names.push(name),
                _ => {}
            });
            names.retain(|name| {
                self.lookup_var(name).is_some() && !closure.params.iter().any(|param| param.name.name == *name)
            });
            let used = names.iter().find_map(|name| {
                let at = match Search::new(&Uses::default(), name, &[]).next_use(&closure.body.stmts) {
                    NextUse::Read(at) => at,
                    NextUse::Gone(i) => closure.body.stmts[i].span,
                    NextUse::Hidden(_) | NextUse::None => return None,
                };
                Some((*name, at))
            });
            found.extend(used.map(|(name, at)| uses_outside(name, at)));
        }
        let is_wrong = !found.is_empty();
        found.into_iter().for_each(|found| self.report(found));
        is_wrong
    }

    /// Reports what C can't call, in the arguments of a call that has no other mistakes.
    pub(super) fn check_given_to_c(&mut self, sig: &FnSig, args: &'a [CallArg]) {
        for (arg, (_, wanted, _)) in args.iter().zip(&sig.params) {
            if called_by_c(wanted).is_none() {
                continue;
            }
            let arg = &arg.value;
            if let ExprKind::Closure(_) = &arg.kind {
                let along = self.findings.taken.get(&arg.span);
                if let Some(first) = along.and_then(|along| along.taken.first()) {
                    self.report(uses_outside(&first.name, first.place.span));
                }
            } else if !self.is_function_name(arg) {
                let found = Diagnostic::error("C can only get a function that is written here by its name", arg.span)
                    .with_code("c-function")
                    .with_note("C gets an address, which has to be known when the program is built")
                    .with_help("write the name of a function, or a closure that uses nothing from outside");
                self.report(found);
            }
        }
    }

    /// Whether an argument without mistakes, which is a function, is one by its name: `double`, `first[int]`, `User.new`.
    fn is_function_name(&mut self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Ident(name) => self.lookup_var(name).is_none() && !self.registry.consts.contains_key(name),
            ExprKind::Field { object, .. } => self.named_type(object).is_some(),
            _ => bracket_types(expr).is_some_and(|(function, _)| self.is_function_name(function)),
        }
    }
}
