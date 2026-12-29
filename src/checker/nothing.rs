//! A type parameter that stands for nothing.
//!
//! `fn run[R, E](f: &fn() -> R fails E) -> R from f fails E from f { return try f() }` passes on the error of its closure.
//! If the closure can't fail, there is no error, and the call can't fail either: `E` is nothing. In the same way, `R` is
//! nothing if the closure gives no value.
//!
//! The version for such a call is an ordinary function. Its signature leaves out what is nothing, and so does its body:
//! `try f()` becomes `f()`, `let r = f()` becomes a statement, and `return r` becomes `return`. The later stages never see
//! that there was something.

use super::generics::{CATCH_PANIC_ONLY, RUNS_ONCE, Rewrite, Substitute, Template, fn_type_of, mentions, walk_type};
use super::limits::shown_name;
use super::*;
use crate::names::is_std;
use crate::types::{TASK, version_name};

/// What a type parameter is in a signature. As a value, it always needs a type.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    Result,
    Error,
    Value,
}

/// The message about `void` in a place for a value.
pub(super) const VOID_AS_VALUE: &str = "`void` cannot be used as a value type";

fn note_uses(ty: &TypeExpr, here: Use, param: &str, found: &mut Vec<Use>) {
    match &ty.kind {
        TypeKind::Named(name) if name == param => found.push(here),
        TypeKind::Fn(f) => {
            f.params.iter().for_each(|p| note_uses(&p.ty, Use::Value, param, found));
            f.return_type.iter().for_each(|ty| note_uses(ty, Use::Result, param, found));
            f.error_type.iter().for_each(|ty| note_uses(ty, Use::Error, param, found));
        }
        // `Task[void]` and `Task[int fails str]`: a task gives what its function gives.
        TypeKind::Generic { name, args } if name.name == TASK => {
            args.iter().for_each(|ty| note_uses(ty, Use::Result, param, found));
        }
        TypeKind::Fails { ok, err } => {
            note_uses(ok, here, param, found);
            note_uses(err, Use::Error, param, found);
        }
        TypeKind::Ref { inner, .. }
        | TypeKind::Optional(inner)
        | TypeKind::List(inner)
        | TypeKind::Array { elem: inner, .. } => {
            note_uses(inner, Use::Value, param, found);
        }
        _ if mentions(ty, &|name| name == param) => found.push(Use::Value),
        _ => {}
    }
}

/// Everything that `param` is in the signature of a function.
fn uses_of(f: &FnDecl, param: &str) -> Vec<Use> {
    let mut uses = Vec::new();
    f.params.iter().for_each(|p| note_uses(&p.ty, Use::Value, param, &mut uses));
    f.return_type.iter().for_each(|ty| note_uses(ty, Use::Result, param, &mut uses));
    f.error_type.iter().for_each(|ty| note_uses(ty, Use::Error, param, &mut uses));
    uses
}

/// True if the type parameter `param` of this function can be nothing: everywhere in the signature, it is only what a
/// function gives, or only what one fails with. Most functions of the library that get one are written in C, and they aren't
/// ready for it. The locks and `catch_panic` are.
fn can_be_nothing(f: &FnDecl, param: &str) -> bool {
    let key = f.key();
    let is_ready = RUNS_ONCE.contains(&&key[..]) || ["std/sync::catch_panic", CATCH_PANIC_ONLY].contains(&&key[..]);
    let uses = uses_of(f, param);
    let is_limited = f.type_limits.iter().any(|(i, _)| f.type_params[*i].name == param);
    // Then that one counts if nothing else decides the type.
    let has_default = f.type_defaults.iter().any(|(i, _)| f.type_params[*i].name == param);
    let first = uses.first().copied().filter(|first| uses.iter().all(|one| one == first));
    (!is_std(&key) || is_ready)
        && !has_default
        && match first {
            Some(Use::Error) => true,
            // A limit is about a value.
            Some(Use::Result) => !is_limited,
            Some(Use::Value) | None => false,
        }
}

/// True if the types in brackets can end after the first `count`, because the others are only errors: the closure says what
/// it fails with. So `count.with_lock[int](..)` is enough.
pub(super) fn can_end_after(f: &FnDecl, count: usize) -> bool {
    let is_error = |p: &Ident| can_be_nothing(f, &p.name) && uses_of(f, &p.name).contains(&Use::Error);
    count > 0 && count < f.type_params.len() && f.type_params[count..].iter().all(is_error)
}

/// True if a function of the type `actual`, which is given for `written`, says that `param` is nothing.
fn says_nothing(written: &TypeExpr, actual: &Type, param: &str) -> bool {
    match (&written.kind, actual) {
        (TypeKind::Ref { inner, .. }, Type::Ref { inner: actual, .. })
        | (TypeKind::Optional(inner), Type::Optional(actual))
        | (TypeKind::List(inner) | TypeKind::Array { elem: inner, .. }, Type::List(actual) | Type::Array(actual, _)) => {
            says_nothing(inner, actual, param)
        }
        (TypeKind::Ref { inner, .. } | TypeKind::Optional(inner), _) => says_nothing(inner, actual, param),
        (TypeKind::Fn(f), Type::Fn(actual)) => {
            let mut params = f.params.iter().zip(&actual.params);
            let is_param = |ty: &Option<TypeExpr>| matches!(ty, Some(TypeExpr { kind: TypeKind::Named(name), .. }) if name == param);
            let inside = f.return_type.as_ref().is_some_and(|ty| says_nothing(ty, &actual.return_type, param));
            is_param(&f.return_type) && actual.return_type == Type::Void
                || is_param(&f.error_type) && actual.error_type.is_none()
                || inside
                || params.any(|(written, actual)| says_nothing(&written.ty, actual, param))
        }
        _ => false,
    }
}

/// The name of the version of `f` with these `types`. Errors at the end that are nothing aren't in it, so that a list of
/// calls says `with_lock[i64]` and not `with_lock[i64, void]`. If the owner is not a version, and no other type is left,
/// they stay, because without them it would be the name of `f` itself.
pub(super) fn name_of_version(name: &str, f: &FnDecl, types: &[Type], is_of_version: bool) -> String {
    let from_the_end = types.iter().rev().zip(f.type_params.iter().rev());
    let is_no_error = |(ty, p): &(&Type, &Ident)| **ty == Type::Void && uses_of(f, &p.name).contains(&Use::Error);
    let shown = &types[..types.len() - from_the_end.take_while(is_no_error).count()];
    version_name(name, if is_of_version || !shown.is_empty() { shown } else { types })
}

pub(super) fn is_void(ty: &TypeExpr) -> bool {
    matches!(&ty.kind, TypeKind::Named(name) if name == "void")
}

/// Where a message points at a function that a call gets: the `|x|` of a closure.
fn start_of(arg: &Expr) -> Span {
    match &arg.kind {
        ExprKind::Closure(closure) => closures::head_of(closure, arg.span),
        _ => arg.span,
    }
}

/// Leaves out what is nothing, after the types are written in place of the type parameters.
fn leave_out_results(
    (gives, from): (&mut Option<TypeExpr>, &mut Vec<FromPath>),
    (fails, error_from): (&mut Option<TypeExpr>, &mut Vec<FromPath>),
) {
    if gives.as_ref().is_some_and(is_void) {
        *gives = None;
        from.clear();
    }
    if fails.as_ref().is_some_and(is_void) {
        *fails = None;
        error_from.clear();
    }
}

pub(super) fn leave_out_of_type(ty: &mut TypeExpr) {
    match &mut ty.kind {
        TypeKind::Fn(f) => {
            leave_out_results((&mut f.return_type, &mut f.return_from), (&mut f.error_type, &mut f.error_from));
        }
        // `Task[int fails E]`
        TypeKind::Fails { ok, err } if is_void(err) => *ty = (**ok).clone(),
        _ => {}
    }
}

pub(super) fn leave_out_of_function(f: &mut FnDecl) {
    leave_out_results((&mut f.return_type, &mut f.return_from), (&mut f.error_type, &mut f.error_from));
}

/// What a body does with nothing, in a version where something is nothing. It goes away before the body is checked again.
#[derive(Default)]
pub(super) struct Nothing {
    /// Every `try f()` and every `f() else ..` where `f()` can't fail.
    pub(super) handled: HashSet<Span>,
    /// Every value of a `let` or an assignment that is nothing.
    pub(super) lets: HashSet<Span>,
    /// Every `return` with a value that is nothing.
    pub(super) returns: HashSet<Span>,
    /// Every place with the name of a variable that is nothing. The variable goes away too.
    pub(super) names: HashSet<Span>,
}

impl Nothing {
    pub(super) fn is_empty(&self) -> bool {
        self.handled.is_empty() && self.lets.is_empty() && self.returns.is_empty() && self.names.is_empty()
    }
}

/// `{ let x = f(); { .. } }` for `if let x = f() { .. } else err { .. }`, if `f` can't fail.
fn without_else(cond: Expr, block: Block, span: Span) -> Option<Block> {
    let ExprKind::Let { mutable, name, ty, value } = cond.kind else { return None };
    let first = StmtKind::Let { mutable, name, ty: ty.map(|ty| *ty), value: *value };
    let block = Expr { span: block.span, kind: ExprKind::Block(block) };
    let second = Stmt { span: block.span, kind: StmtKind::Expr { expr: block, has_semi: false } };
    Some(Block { stmts: vec![Stmt { kind: first, span: cond.span }, second], span })
}

impl Rewrite for Nothing {
    fn expr(&mut self, expr: &mut Expr) {
        if let ExprKind::If { cond, then_branch, .. } = &mut expr.kind
            && self.handled.contains(&cond.span)
        {
            let empty = Block { stmts: Vec::new(), span: then_branch.span };
            let nothing = Expr { kind: ExprKind::Literal(Literal::None), span: cond.span };
            let cond = std::mem::replace(&mut **cond, nothing);
            if let Some(block) = without_else(cond, std::mem::replace(then_branch, empty), expr.span) {
                expr.kind = ExprKind::Block(block);
            }
            return;
        }
        if !self.handled.contains(&expr.span) {
            return;
        }
        if let ExprKind::Try(inner)
        | ExprKind::ElseValue { expr: inner, .. }
        | ExprKind::ElseBlock { expr: inner, .. } = &mut expr.kind
        {
            let nothing = Expr { kind: ExprKind::Literal(Literal::None), span: expr.span };
            *expr = std::mem::replace(&mut **inner, nothing);
        }
    }

    fn block(&mut self, stmts: &mut Vec<Stmt>) {
        // Without its `try`, a value has another place. So all of those go first, and the next round finds the rest.
        if !self.handled.is_empty() {
            return;
        }
        for stmt in std::mem::take(stmts) {
            let span = stmt.span;
            let alone = |expr: Expr| Stmt { kind: StmtKind::Expr { expr, has_semi: true }, span };
            match stmt.kind {
                StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } if self.lets.contains(&value.span) => {
                    if !self.names.contains(&value.span) {
                        stmts.push(alone(value));
                    }
                }
                StmtKind::Return(Some(value)) if self.returns.contains(&span) => {
                    if !self.names.contains(&value.span) {
                        stmts.push(alone(value));
                    }
                    stmts.push(Stmt { kind: StmtKind::Return(None), span });
                }
                StmtKind::Expr { expr, .. } if self.names.contains(&expr.span) => {}
                kind => stmts.push(Stmt { kind, span }),
            }
        }
    }
}

/// True for a mistake that is only there because something is nothing.
pub(super) fn is_about_nothing(d: &Diagnostic) -> bool {
    matches!(d.code, Some("no-value" | "return-in-void")) || d.message == VOID_AS_VALUE
}

/// Makes one error for the call out of the mistakes in the version of `f` with the types `env` that are only there because
/// something is nothing. The function needs it. All other mistakes stay.
pub(super) fn explain(found: Vec<Diagnostic>, f: &FnDecl, env: &HashMap<String, Type>, call: Span) -> Vec<Diagnostic> {
    let (about_nothing, mut others): (Vec<Diagnostic>, Vec<Diagnostic>) = found.into_iter().partition(is_about_nothing);
    let Some(first) = about_nothing.first() else {
        return others;
    };
    let is_nothing = |what: Use| {
        let mut params = f.type_params.iter().filter(|p| env.get(&p.name) == Some(&Type::Void));
        params.any(|p| uses_of(f, &p.name).contains(&what))
    };
    let (works_with, is_not) = match (is_nothing(Use::Result), is_nothing(Use::Error)) {
        (false, _) => ("can fail", "can't fail"),
        (true, false) => ("gives a value", "gives nothing"),
        (true, true) => ("gives a value and can fail", "gives nothing and can't fail"),
    };
    let function = shown_name(&f.key());
    let one = Diagnostic::error(format!("`{function}` only works with a function that {works_with}"), call)
        .with_code("needs-a-result")
        .with_primary_label(format!("this one {is_not}"))
        .with_label(first.span, "it needs that here");
    others.insert(0, one);
    others
}

impl<'a> FnChecker<'a> {
    /// The type parameters of a function that can be nothing, and that a closure can say this of by giving no value.
    pub(super) fn results_that_can_be_nothing(&self, f: &FnDecl) -> Vec<String> {
        f.type_params.iter().map(|p| p.name.clone()).filter(|param| can_be_nothing(f, param)).collect()
    }

    /// True if the error of the `try` or `else` at `span` is a type parameter that is nothing here, so that a value of the
    /// type `ty` is all there is.
    pub(super) fn is_error_nothing(&mut self, ty: &Type, span: Span) -> bool {
        if let Type::Fallible { err, .. } = ty {
            if self.kind == BodyKind::Alone
                && matches!(&**err, Type::Struct(name) if self.registry.stand_ins.contains(name))
            {
                self.findings.open_errors.insert(span);
            }
            return false;
        }
        let is_nothing = self.has_nothing && self.registry.open_errors.contains(&span);
        if is_nothing {
            self.findings.nothing.handled.insert(span);
        }
        is_nothing
    }

    /// Reads the types in the brackets of a call. `void` is right for what can be nothing: `each[void](none)`.
    pub(super) fn written_types_for(
        &mut self,
        of: Template,
        written: &[TypeExpr],
        are_results: bool,
    ) -> Option<Vec<Type>> {
        if are_results {
            return self.written_types_of(written, true);
        }
        let mut types = Vec::new();
        for (ty, param) in written.iter().zip(&of.decl.type_params) {
            // Only once: a type can have the same name as a type parameter.
            let mut actual = ty.clone();
            walk_type(&mut actual, &mut Substitute(self.env));
            if is_void(&actual) && can_be_nothing(of.decl, &param.name) {
                types.push(Type::Void);
            } else {
                types.extend(self.written_types_of(std::slice::from_ref(ty), false)?);
            }
        }
        Some(types)
    }

    /// What `arg` says about the type `written`, if it is a function.
    fn given_for(
        &mut self,
        of: Template,
        found: &HashMap<String, Type>,
        written: &TypeExpr,
        arg: &'a Expr,
    ) -> Option<Type> {
        if let ExprKind::Closure(_) = &arg.kind {
            return self.probed.get(&arg.span).map(|(ty, _)| ty.clone());
        }
        let own: Vec<String> = of.decl.type_params.iter().map(|p| p.name.clone()).collect();
        self.type_of_version(&own, found, written, arg).or_else(|| Some(self.type_of(arg).0))
    }

    /// True if every argument that could tell the type of `param` says that there is none.
    fn all_say_nothing(
        &mut self,
        of: Template,
        param: &str,
        found: &HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
    ) -> bool {
        let mut telling = args.iter().filter(|(written, _)| mentions(written, &|name| name == param)).peekable();
        telling.peek().is_some()
            && telling.all(|(written, arg)| {
                self.given_for(of, found, written, arg).is_some_and(|ty| says_nothing(written, &ty, param))
            })
    }

    /// Fills in nothing for the type parameters that are still open, if that is what the arguments say.
    pub(super) fn fill_with_nothing(
        &mut self,
        of: Template,
        found: &mut HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
        call: Span,
    ) {
        for param in &of.decl.type_params {
            let param = param.name.as_str();
            if found.contains_key(param)
                || !can_be_nothing(of.decl, param)
                || !self.all_say_nothing(of, param, found, args)
            {
                continue;
            }
            found.insert(param.to_string(), Type::Void);
            let telling = args.iter().find(|(written, _)| mentions(written, &|name| name == param));
            if let Some((_, arg)) = telling {
                let is_error = uses_of(of.decl, param).contains(&Use::Error);
                let because = if is_error { &mut self.cannot_fail_because } else { &mut self.gives_nothing_because };
                because.insert(call, start_of(arg));
            }
        }
    }

    /// `fail "not found"` in a closure gives a `&str`. That becomes a `str` if nothing else can come out: from a lock, which
    /// no pointer leaves, and after `try` in a function that fails with a `str`. Then the closure can also build the text.
    pub(super) fn own_the_error(
        &self,
        template: &str,
        found: &mut HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
        call: Span,
    ) {
        let decl = self.templates.functions[template].decl;
        let Some(TypeExpr { kind: TypeKind::Named(error), .. }) = &decl.error_type else { return };
        let is_open = decl.type_params.iter().any(|p| p.name == *error);
        let is_tried = matches!(self.call_before_else, Some((name, After::Try)) if name == call);
        let has_to_be_owned = RUNS_ONCE.contains(&template) || is_tried && self.error_type == Some(Type::Str);
        let mut telling = args.iter().filter(|(written, _)| mentions(written, &|name| name == error));
        if is_open
            && has_to_be_owned
            && found.get(error) == Some(&Type::StrView)
            && telling.all(|(_, arg)| matches!(arg.kind, ExprKind::Closure(_)))
        {
            found.insert(error.clone(), Type::Str);
        }
    }

    /// The same for a function as a value, where the type `expected` says what it has to be.
    pub(super) fn fill_from_type(&self, of: &FnDecl, found: &mut HashMap<String, Type>, expected: Option<&Type>) {
        let expected = match expected.map(Type::in_sum) {
            Some(Type::Fn(f)) => Some(&**f),
            ty => ty.and_then(Type::as_closure).map(|(_, f)| f),
        };
        let Some(expected) = expected else { return };
        let (written, expected) = (fn_type_of(of), Type::Fn(Box::new(expected.clone())));
        for param in &of.type_params {
            let param = param.name.as_str();
            if !found.contains_key(param) && can_be_nothing(of, param) && says_nothing(&written, &expected, param) {
                found.insert(param.to_string(), Type::Void);
            }
        }
    }

    /// The error for a type parameter that needs a type, if the arguments only say that there is none.
    pub(super) fn no_type_from_nothing(
        &mut self,
        of: Template,
        found: &HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
        call: Span,
    ) -> Option<Diagnostic> {
        let param = of.decl.type_params.iter().map(|p| p.name.as_str()).find(|param| !found.contains_key(*param))?;
        if !self.all_say_nothing(of, param, found, args) {
            return None;
        }
        let (written, arg) = args.iter().find(|(written, _)| mentions(written, &|name| name == param))?;
        let given = self.given_for(of, found, written, arg)?;
        let can_fail = match given.in_sum() {
            Type::Fn(f) => f.error_type.is_some(),
            ty => ty.as_closure()?.1.error_type.is_some(),
        };
        let is_error = !can_fail && uses_of(of.decl, param).contains(&Use::Error);
        let name = &of.decl.name.name;
        let blanks = vec!["..."; of.decl.type_params.len()].join(", ");
        let label = if is_error {
            "can't fail, so there is no type for it"
        } else {
            "gives nothing, so there is no type for it"
        };
        let value = uses_of(of.decl, param).contains(&Use::Value) && !is_std(&of.decl.key());
        let note = value.then(|| format!("`{param}` is also the type of a value in `{name}`, so it can't be nothing"));
        let mut one = Diagnostic::error(format!("cannot infer type parameter `{param}` for `{name}`"), call)
            .with_code("unknown-type-argument")
            .with_label(start_of(arg), label)
            .with_help(format!("specify it in brackets: `{name}[{blanks}]`"));
        if let Some(note) = note {
            one = one.with_note(note);
        }
        Some(one)
    }
}
