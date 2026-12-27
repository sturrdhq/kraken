//! Functions of Kraken that C calls: which types they can have in a declaration, and what can be given to C.

use super::c_types::{c_help, c_pointer, is_plain};
use super::*;
use crate::names::without_modules;
use crate::types::CParam;

/// C functions that call what they get while anything else is only half done.
const SIGNALS: [&str; 4] = ["signal", "bsd_signal", "sigset", "ssignal"];

/// The function in the type of a parameter of a C function, if it is one that C calls.
fn called_by_c(ty: &Type) -> Option<&FnType> {
    match ty {
        Type::Fn(f) => Some(f),
        // C can also get no function, if it keeps it.
        Type::Optional(inner) => inner.as_fn(),
        ty => ty.as_closure().map(|(_, f)| f),
    }
}

/// The function type that is written for a parameter, and whether C can only call it during the call.
fn written_function(written: &TypeExpr) -> Option<(&FnTypeExpr, bool)> {
    match &behind_pointer(written).kind {
        TypeKind::Fn(f) => Some((f, matches!(written.kind, TypeKind::Ref { .. }))),
        _ => None,
    }
}

/// Where a function gets its `data`.
fn data_in(f: &FnTypeExpr) -> Option<usize> {
    f.params.iter().position(|param| param.ty.is_c_part())
}

/// What each parameter of a C function is, if there is a `clicked.data` in its declaration.
pub(super) fn c_params(f: &FnDecl) -> Option<Vec<CParam>> {
    let kind = |param: &Param| match &param.ty.kind {
        // If there is no such function, that is reported.
        TypeKind::CPart { of, .. } => {
            CParam::Data { of: f.params.iter().position(|param| param.name.name == of.name).unwrap_or(0) }
        }
        _ => match written_function(&param.ty).and_then(|(f, _)| data_in(f)) {
            Some(data) => CParam::Function { data },
            None => CParam::Given,
        },
    };
    let all: Vec<CParam> = f.params.iter().map(kind).collect();
    all.iter().any(|param| *param != CParam::Given).then_some(all)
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
    /// Checks each `clicked.data` in the declaration of a C function: `clicked` is a function that gets it once, and C
    /// takes it once.
    pub(super) fn check_c_parts(&mut self, f: &FnDecl) {
        let mut found = Vec::new();
        let mut add = |message: String, at: Span, help: String| {
            found.push(Diagnostic::error(message, at).with_code("c-type").with_help(help));
        };
        let function = |name: &str| f.params.iter().find(|p| p.name.name == name && !p.ty.is_c_part());
        for param in &f.params {
            if let TypeKind::CPart { of, part } = &param.ty.kind {
                let own = function(&of.name).map(|p| written_function(&p.ty));
                match own {
                    _ if part.name != DATA => add(no_part(of, part), part.span, about_data(of)),
                    None => add(format!("there is no parameter `{}` here", of.name), of.span, about_data(of)),
                    Some(None) => add(format!("`{}` is no function", of.name), of.span, about_data(of)),
                    Some(Some((own, _))) if data_in(own).is_none() => {
                        let help =
                            format!("write `{0}.data` in its type too, where C gives it back: `fn({0}.data)`", of.name);
                        add(format!("`{0}` doesn't get `{0}.data`", of.name), param.span, help);
                    }
                    _ => {}
                }
            }
            let Some((own, is_lent)) = written_function(&param.ty) else { continue };
            let name = &param.name;
            let parts = own.params.iter().filter_map(|given| match &given.ty.kind {
                TypeKind::CPart { of, part } => Some((of, part, given.ty.span)),
                _ => None,
            });
            for (i, (of, part, at)) in parts.enumerate() {
                let takes = |p: &Param| matches!(&p.ty.kind, TypeKind::CPart { of, .. } if of.name == name.name);
                if of.name != name.name {
                    add(format!("this belongs to `{}`, and not to `{}`", of.name, name.name), at, about_data(name));
                } else if part.name != DATA {
                    add(no_part(of, part), part.span, about_data(of));
                } else if i > 0 {
                    add(format!("`{}` gets its `data` twice", name.name), at, "C only gives it back once".to_string());
                } else if !f.params.iter().any(takes) {
                    let help =
                        format!("write `{0}.data` as a parameter too, where C takes the `void *` for `{0}`", name.name);
                    add(format!("C doesn't get `{}.data`", name.name), at, help);
                } else if !is_lent {
                    let own = fmt_type(behind_pointer(&param.ty));
                    let help = format!("if C only calls it during this call, write `{}: &{own}`", name.name);
                    add("C can't keep a closure with `data` yet".to_string(), at, help);
                }
            }
        }
        found.into_iter().for_each(|found| self.report(found));
    }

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
        TypeKind::Ref { inner, .. } | TypeKind::Optional(inner) => inner,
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

const DATA: &str = "data";

fn no_part(of: &Ident, part: &Ident) -> String {
    format!("`{}` has no `{}`", of.name, part.name)
}

fn about_data(of: &Ident) -> String {
    format!("`{}.data` is the `void *` of C that belongs to the function `{}`", of.name, of.name)
}

/// `function` is the name of the parameter that gets the closure.
fn uses_outside(name: &str, at: Span, function: &str) -> Diagnostic {
    let help = format!("if C has a `void *` for it, declare that: `{function}: &fn({function}.data), {function}.data`");
    Diagnostic::error(format!("this closure can't use `{name}`"), at)
        .with_code("c-function")
        .with_note("C only gets the address of its code here, so nothing can come along")
        .with_help(help)
}

/// `function` is the name of the parameter that gets the `none`, and has the type `f`.
fn cant_be_none(at: Span, function: &str, f: &FnType) -> Diagnostic {
    let wanted = Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() }));
    Diagnostic::error(format!("`{function}` can't be `none` here"), at)
        .with_code("c-function")
        .with_note("C headers don't say whether a function can be null")
        .with_help(format!("if it can, declare `{function}: ({wanted})?`"))
}

impl<'a> FnChecker<'a> {
    /// The signature of a C function as a call sees it, without any `clicked.data`. A function with one can be any closure.
    /// For the others, C only gets an address, so they have the type of a function value, also for `&fn`.
    pub(super) fn without_c_parts(&self, sig: &FnSig) -> FnSig {
        let given = self.registry.given_to_c(sig);
        let param = |(i, kind): &(usize, CParam)| {
            let (name, ty, span) = sig.params[*i].clone();
            let own = |f: Type| if matches!(ty, Type::Optional(_)) { Type::Optional(Box::new(f)) } else { f };
            let ty = match (kind, called_by_c(&ty)) {
                (CParam::Function { data }, Some(f)) => {
                    let f = Type::Fn(Box::new(f.without_data(*data)));
                    ty.as_closure().map_or(own(f.clone()), |(mutable, _)| Type::make_ref(mutable, f))
                }
                (_, Some(f)) => own(Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() }))),
                (_, None) => ty.clone(),
            };
            (name, ty, span)
        };
        let param_from = given.iter().filter_map(|(i, _)| sig.param_from.get(*i).cloned()).collect();
        FnSig { params: given.iter().map(param).collect(), param_from, ..sig.clone() }
    }

    /// The arguments that are functions of which C only gets the address, with the names of their parameters.
    fn only_addresses(&self, sig: &FnSig, args: &'a [CallArg]) -> Vec<(&'a Expr, String)> {
        let given = self.registry.given_to_c(sig);
        let given = given.iter().filter(|_| given.len() == args.len());
        let is_address =
            |(i, kind): &(usize, CParam)| *kind == CParam::Given && called_by_c(&sig.params[*i].1).is_some();
        let all = args.iter().zip(given).filter(|(_, given)| is_address(given));
        all.map(|(arg, (i, _))| (&arg.value, sig.params[*i].0.clone())).collect()
    }

    /// Reports a `none` for a function that has to be there, and the first variable from outside that a closure for C uses.
    /// This comes before the arguments are checked, because the other rules say nothing about C.
    pub(super) fn cant_go_to_c(&mut self, sig: &FnSig, args: &'a [CallArg]) -> bool {
        let mut found = Vec::new();
        for (arg, function) in self.only_addresses(sig, args) {
            let wanted = sig.params.iter().find(|(name, ..)| *name == function).map(|(_, ty, _)| ty);
            if let (ExprKind::Literal(Literal::None), Some(f)) = (&arg.kind, wanted.and_then(Type::as_fn)) {
                found.push(cant_be_none(arg.span, &function, f));
            }
            let ExprKind::Closure(closure) = &arg.kind else { continue };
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
            found.extend(used.map(|(name, at)| uses_outside(name, at, &function)));
        }
        let is_wrong = !found.is_empty();
        found.into_iter().for_each(|found| self.report(found));
        is_wrong
    }

    /// Reports what C can't call, in the arguments of a call that has no other mistakes.
    pub(super) fn check_given_to_c(&mut self, sig: &FnSig, args: &'a [CallArg]) {
        for (arg, function) in self.only_addresses(sig, args) {
            if let ExprKind::Closure(_) = &arg.kind {
                let along = self.findings.taken.get(&arg.span);
                if let Some(first) = along.and_then(|along| along.taken.first()) {
                    self.report(uses_outside(&first.name, first.place.span, &function));
                }
            } else if !matches!(arg.kind, ExprKind::Literal(Literal::None)) && !self.is_function_name(arg) {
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
