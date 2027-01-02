//! Default values: `fn connect(host: &str, port: int = 8080)`, and the same for the fields of a struct.
//!
//! A call that leaves something out gets the default value written into it, and then its function is checked again. So every
//! later step sees a call that somebody could have written, and the C code is the same as for that one.

use std::collections::HashMap;

use crate::ast::*;
use crate::names::{module_of, without_impl};
use crate::span::{Diagnostic, Span};
use crate::types::{FnSig, SigPlaces, Type, TypeRegistry};

use super::c_structs::ZERO_REST;
use super::decls::ProgramChecker;
use super::generics::{Rewrite, mentions, type_params_of, walk_type};
use super::numbers::becomes_number;
use super::quoted::gives_only_quoted;
use super::stmts::is_assignable;
use super::temporary::name_with_length;
use super::traits::is_name_of;
use super::wording::{count, or_similar, short};
use super::{FnChecker, is_builtin_type, json, short_json};

/// The hidden places of default values in a function have the numbers from here on. The others that the checker makes are
/// smaller.
pub(super) const FIRST_PLACE: usize = 1 << 16;

/// True for a part of a default value that was put into a call. It was checked where it is written, and what is private there
/// can be used there.
pub(super) fn is_put_in(span: Span) -> bool {
    span.hidden_number().is_some_and(|n| (FIRST_PLACE..short_json::FIRST_PLACE).contains(&n))
}

/// The same for the ones in the code that reads JSON. A struct in one of them can leave out something as well, and that has
/// the numbers from `FIRST_PLACE` on.
const FIRST_IN_JSON: usize = 1 << 20;

/// Before the name of a constant in a default value. In a call, a variable can have the same name as the constant, but none
/// can have this in its name.
const OF_DEFAULT: &str = "#::";

/// Something that a call leaves out and that has a default value.
#[derive(Debug, Clone)]
pub(super) struct LeftOut {
    /// Where it belongs among the arguments.
    at: usize,
    /// The name of the field, if the call has names.
    field: Option<String>,
    /// Where the parameter or the field is, see `TypeRegistry::defaults`.
    of: Span,
}

/// Gives out hidden places. Each has a number of its own in this function.
pub(super) struct Copies<'n> {
    pub(super) next: &'n mut usize,
}

impl Copies<'_> {
    pub(super) fn place(&mut self, call: Span) -> Span {
        *self.next += 1;
        call.shown().hidden(*self.next - 1)
    }

    /// Gives each part of a copy a place of its own. Otherwise the checker would mix up what it notes about two copies.
    fn move_to(&mut self, value: &mut Expr, call: Span) {
        value.span = self.place(call);
        match &mut value.kind {
            ExprKind::Unary { expr, .. } | ExprKind::ArrayRepeat { value: expr, .. } => self.move_to(expr, call),
            ExprKind::Binary { left, right, .. } | ExprKind::Index { object: left, index: right } => {
                self.move_to(left, call);
                self.move_to(right, call);
            }
            ExprKind::List(items) => items.iter_mut().for_each(|item| self.move_to(item, call)),
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    self.move_to(key, call);
                    self.move_to(value, call);
                }
            }
            ExprKind::Call { callee, args } => {
                self.move_to(callee, call);
                for arg in args {
                    self.move_to(&mut arg.value, call);
                    arg.span = arg.value.span;
                    if let Some(name) = &mut arg.name {
                        name.span = self.place(call);
                    }
                }
            }
            ExprKind::Field { object, field } => {
                self.move_to(object, call);
                field.span = self.place(call);
            }
            ExprKind::TypeArgs { object, .. } => self.move_to(object, call),
            // The other kinds have nothing inside, or can't be in a default value: see `problem_in`.
            _ => {}
        }
    }
}

/// Puts the default values into the calls that leave something out.
pub(super) struct Defaults<'r> {
    pub(super) calls: HashMap<Span, Vec<LeftOut>>,
    pub(super) values: &'r HashMap<Span, Option<Expr>>,
    /// The number of the next hidden place in this function.
    pub(super) next: &'r mut usize,
}

/// Puts the default values into the code that reads JSON, where names stand for them.
pub(super) struct PutIn<'v, 'r> {
    values: &'v [&'r Expr],
    next: usize,
}

impl<'v, 'r> PutIn<'v, 'r> {
    pub(super) fn new(values: &'v [&'r Expr]) -> Self {
        Self { values, next: FIRST_IN_JSON }
    }
}

impl Rewrite for PutIn<'_, '_> {
    fn expr(&mut self, expr: &mut Expr) {
        let ExprKind::Ident(name) = &expr.kind else { return };
        let Some(value) = json::default_number(name).and_then(|i| self.values.get(i)) else { return };
        let place = expr.span;
        *expr = Expr::clone(value);
        Copies { next: &mut self.next }.move_to(expr, place);
    }
}

impl Rewrite for Defaults<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        let call = expr.span;
        let ExprKind::Call { args, .. } = &mut expr.kind else { return };
        for left_out in self.calls.remove(&call).into_iter().flatten() {
            let Some(Some(value)) = self.values.get(&left_out.of) else { continue };
            let mut value = value.clone();
            let mut copies = Copies { next: self.next };
            copies.move_to(&mut value, call);
            let name = left_out.field.map(|field| Ident::new(field, copies.place(call)));
            let span = value.span;
            args.insert(left_out.at, CallArg { name, value, span });
        }
    }
}

/// How `value` is written, or `...` if that is too long.
fn text_of(value: &Expr) -> String {
    // `value_text` leaves out the module of a name, so the line would be wrong with one of another module.
    let with_operators = || {
        let mut has_module = false;
        in_expr(value, &mut |node| {
            has_module |= matches!(node, Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) if name.contains("::"));
        });
        Some(value_text(value)).filter(|text| !has_module && !text.contains("...") && text.chars().count() <= 70)
    };
    value.text_with(None).or_else(with_operators).unwrap_or("...".to_string())
}

/// Gives each type the name that it is written with, see `name_with_length`. One with another name from an `as` keeps its
/// full name.
struct AsWritten<'a> {
    registry: &'a TypeRegistry,
}

impl Rewrite for AsWritten<'_> {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        let whole = ty.span;
        // With a module in front, the place of a name with brackets is the whole type.
        let is_all = matches!(ty.kind, TypeKind::Generic { .. });
        let (name, span) = match &mut ty.kind {
            TypeKind::Named(name) => (name, whole),
            TypeKind::Generic { name: Ident { name, span }, .. } => (name, *span),
            _ => return,
        };
        if self.registry.renamed.contains(&span.end) {
            return;
        }
        let module = module_of(name).rsplit('/').next().unwrap_or_default();
        let written = if is_all && span == whole {
            Some(format!("{module}.{}", short(name)))
        } else {
            name_with_length(name, span.end - span.start)
        };
        if let Some(written) = written {
            *name = written;
        }
    }
}

/// How the optional of `ty` is written in the program, or `ty` itself if it is one. `None` if that isn't certain.
fn text_of_optional(ty: &TypeExpr, registry: &TypeRegistry) -> Option<String> {
    let mut ty = ty.clone();
    walk_type(&mut ty, &mut AsWritten { registry });
    let span = ty.span;
    if fmt_type(&ty).len() != span.end - span.start {
        return None;
    }
    let is_optional = matches!(ty.kind, TypeKind::Optional(_));
    Some(fmt_type(&if is_optional { ty } else { TypeExpr { kind: TypeKind::Optional(Box::new(ty)), span } }))
}

/// Where the name in front of the brackets of `call` ends, if the first value comes right after the bracket.
fn end_of_name(args: &[CallArg], call: Span) -> usize {
    let start = |arg: &CallArg| arg.name.as_ref().map_or(arg.span.start, |name| name.span.start);
    args.first().map_or(call.end.saturating_sub(1), start).saturating_sub(1)
}

/// That name as it is written: `connect` or `net.connect`. `None` if it isn't one of these.
fn name_in_call(full: &str, args: &[CallArg], call: Span) -> Option<String> {
    name_with_length(full, end_of_name(args, call).saturating_sub(call.start))
}

/// `host`, or `host` and `port`.
fn names_of(all: &[(&str, Span)]) -> String {
    let quoted: Vec<String> = all.iter().map(|(name, _)| format!("`{name}`")).collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, before)) => format!("{} and {last}", before.join(", ")),
        None => String::new(),
    }
}

/// Each of these is needed, but `what` leaves it out.
fn needs(what: &str, missing: &[(&str, Span)], span: Span) -> Diagnostic {
    let found = Diagnostic::error(format!("`{what}` needs {}", names_of(missing)), span);
    missing.iter().fold(found, |found, (_, place)| found.with_label(*place, "defined here"))
}

/// What a call of a function leaves out. `params` are the parameters without `self`.
fn left_out(
    function: &str,
    params: &[(&str, Span)],
    args: &[CallArg],
    span: Span,
    registry: &TypeRegistry,
) -> Result<Vec<LeftOut>, Box<Diagnostic>> {
    let wrong = |message: String, at: Span| Diagnostic::error(message, at).with_code("argument-form");
    let mut given: Vec<Option<&CallArg>> = vec![None; params.len()];
    let mut next = 0;
    // The first name that skips a parameter. After it, nobody can count.
    let mut skips: Option<&Ident> = None;
    for arg in args {
        let at = match &arg.name {
            Some(name) => {
                let Some(at) = params.iter().position(|(param, _)| is_name_of(&name.name, param)) else {
                    let found = wrong(format!("`{function}` has no parameter `{}`", name.name), name.span);
                    return Err(Box::new(or_similar(found, &name.name, params.iter().copied(), "defined here")));
                };
                if let Some(first) = given[at] {
                    let found = wrong(format!("`{}` gets two values", name.name), arg.span);
                    return Err(Box::new(found.with_label(first.span, "the first one")));
                }
                if at < next {
                    let later = (at + 1..next).find(|&i| given[i].is_some()).map_or("", |i| params[i].0);
                    let mut in_order: Vec<&str> = args.iter().filter_map(|arg| Some(arg.name.as_ref()?.name.as_str())).collect();
                    let place = |name: &str| params.iter().position(|(param, _)| is_name_of(name, param));
                    in_order.sort_by_key(|name| place(name));
                    let value_of = |name: &str| args.iter().find(|arg| arg.name.as_ref().is_some_and(|own| own.name == name)).map_or("...".to_string(), |arg| text_of(&arg.value));
                    let named: Vec<String> = in_order.iter().map(|name| format!("{name}: {}", value_of(name))).collect();
                    let before = args.iter().take_while(|arg| arg.name.is_none()).map(|arg| text_of(&arg.value));
                    let call: Vec<String> = before.chain(named).collect();
                    let found = wrong(format!("`{}` comes before `{later}`", name.name), name.span);
                    let help = "the arguments have the same order as the parameters";
                    // With another name from an `as`, the line would have the wrong one.
                    if registry.renamed.contains(&end_of_name(args, span)) {
                        return Err(Box::new(found.with_help(help)));
                    }
                    let function = name_in_call(function, args, span).unwrap_or(function.to_string());
                    return Err(Box::new(found.with_help(format!("{help}: `{function}({})`", call.join(", ")))));
                }
                if at > next {
                    skips = skips.or(Some(name));
                }
                at
            }
            None => {
                if let Some(name) = skips {
                    let found = wrong("this argument needs its name".to_string(), arg.span);
                    let why = "this name leaves out a parameter, so the ones after it can't be counted";
                    return Err(Box::new(found.with_label(name.span, why)));
                }
                if next == params.len() {
                    let most = count(params.len(), "argument");
                    let found = Diagnostic::error(format!("`{function}` takes at most {most}, found {}", args.len()), span);
                    return Err(Box::new(found.with_code("argument-count")));
                }
                next
            }
        };
        given[at] = Some(arg);
        next = at + 1;
    }
    let absent = || (0..params.len()).filter(|&i| given[i].is_none());
    let missing: Vec<(&str, Span)> = absent().map(|i| params[i]).filter(|(_, place)| !registry.defaults.contains_key(place)).collect();
    if !missing.is_empty() {
        return Err(Box::new(needs(function, &missing, span).with_code("argument-count")));
    }
    Ok(absent().map(|at| LeftOut { at, field: None, of: params[at].1 }).collect())
}

const NO_DEFAULTS: &str = "a function that is used as a value has no default values";

/// Adds the closure to write around the function at `at`: `|host| net.connect(host)` for `net.connect`.
fn in_closure(found: Diagnostic, names: &str, at: Span) -> Diagnostic {
    let mut found = found.with_note(NO_DEFAULTS).with_help("write a closure that calls it");
    found.change = vec![(Span::new(at.start, at.start), format!("|{names}| ")), (Span::new(at.end, at.end), format!("({names})"))];
    found
}

impl<'a> FnChecker<'a> {
    /// Whether one of these parameters has a default value. Nearly every function has none, so this comes first in every call.
    pub(super) fn has_default(&self, params: &[(String, Type, Span)]) -> bool {
        let defaults = &self.registry.defaults;
        !defaults.is_empty() && params.iter().any(|(.., place)| defaults.contains_key(place))
    }

    /// Looks for the parameters that a call leaves out. True if the call can't be checked as it is: the default values
    /// have to be put in first, or there is a mistake, which is reported here. The arguments are checked then.
    pub(super) fn leaves_out_params(&mut self, function: &str, params: &[(&str, Span)], args: &'a [CallArg], call: Span) -> bool {
        match left_out(function, params, args, call, self.registry) {
            Ok(all) if all.is_empty() => return false,
            Ok(all) => self.complete(call, all),
            Err(found) => self.report(*found),
        }
        self.check_args(args);
        true
    }

    /// The same for the fields of the struct `name`. Missing ones without a default are reported later, all together.
    pub(super) fn leaves_out_fields(&mut self, name: &str, args: &'a [CallArg], call: Span) -> bool {
        let defaults = &self.registry.defaults;
        let fields = &self.registry.structs[name].fields;
        if defaults.is_empty() || !fields.iter().any(|(.., place)| defaults.contains_key(place)) {
            return false;
        }
        let has_names = args.first().is_none_or(|arg| arg.name.is_some());
        if args.iter().any(|arg| arg.name.is_some() != has_names) {
            return false;
        }
        let is_given = |(i, (field, ..)): &(usize, &(String, Type, Span))| match has_names {
            true => args.iter().any(|arg| arg.name.as_ref().is_some_and(|name| name.name == *field)),
            false => *i < args.len(),
        };
        let absent = fields.iter().enumerate().filter(|field| !is_given(field));
        let absent: Vec<&(String, Type, Span)> = absent.map(|(_, field)| field).collect();
        if absent.is_empty() || absent.iter().any(|(.., place)| !defaults.contains_key(place)) {
            return false;
        }
        let left_out = |(i, (field, _, place)): (usize, &&(String, Type, Span))| LeftOut {
            at: args.len() + i,
            field: has_names.then(|| field.clone()),
            of: *place,
        };
        self.complete(call, absent.iter().enumerate().map(left_out).collect());
        self.check_args(args);
        true
    }

    /// Whether a field of the struct `name` has a default value.
    pub(super) fn has_defaults(&self, name: &str) -> bool {
        self.registry.structs[name].fields.iter().any(|(.., place)| self.registry.defaults.contains_key(place))
    }

    /// The message for the struct `name`, where `args` leave out fields without a default value. None if there are no such
    /// fields.
    pub(super) fn needs_fields(&self, name: &str, args: &[CallArg], call: Span) -> Option<Diagnostic> {
        let fields = &self.registry.structs[name].fields;
        let name_at = |(i, arg): (usize, &CallArg)| match &arg.name {
            Some(name) => name.name.clone(),
            None => fields[i].0.clone(),
        };
        let given: Vec<String> = args.iter().enumerate().map(name_at).collect();
        let is_missing = |(field, _, place): &&(String, Type, Span)| !given.contains(field) && !self.registry.defaults.contains_key(place);
        let missing: Vec<(&str, Span)> = fields.iter().filter(is_missing).map(|(field, _, place)| (field.as_str(), *place)).collect();
        if missing.is_empty() {
            return None;
        }
        let found = needs(name, &missing, call);
        if self.registry.c_layouts.contains_key(name) {
            return Some(found.with_help(ZERO_REST));
        }
        let given = given.iter().zip(args).filter(|(_, arg)| !is_put_in(arg.value.span)).map(|(field, arg)| format!("{field}: {}", text_of(&arg.value)));
        let all: Vec<String> = given.chain(missing.iter().map(|(field, _)| format!("{field}: ..."))).collect();
        // With another name from an `as`, the line would have the wrong one.
        let is_other = self.registry.renamed.contains(&end_of_name(args, call));
        let Some(written) = name_in_call(name, args, call).filter(|_| !is_other) else { return Some(found) };
        let line = format!("{written}({})", all.join(", "));
        let them = if missing.len() == 1 { "it" } else { "them" };
        // The types of `Stack[int]` belong to the version, and may not be written there. A wrong name has a message of its own.
        let is_wrong = |arg: &CallArg| arg.name.as_ref().is_some_and(|name| !fields.iter().any(|(field, ..)| *field == name.name));
        let is_short = line.len() < 100 && !name.contains('[') && !args.iter().any(is_wrong);
        Some(found.with_some_help(is_short.then(|| format!("write {them} too: `{line}`"))))
    }

    /// The value at `at` has the wrong type for the field in this place, because nothing says which field it is for. If it
    /// fits a later one, the help is to write the names: `Options(host: "a")` for `Options("a")`.
    pub(super) fn or_with_fields(&mut self, fields: &[(String, Type, Span)], args: &[CallArg], at: usize, given: &Type) {
        let (first, value) = (&fields[at].0, &args[at].value);
        let mut fitting = fields[at + 1..].iter().filter(|(_, ty, _)| self.can_be(value, given, ty));
        let Some((meant, ..)) = fitting.next() else { return };
        let is_last = args.get(at + 1).is_none_or(|next| is_put_in(next.value.span));
        // The line has to be a program that works, so nothing else can be missing.
        let others = fields[at..].iter().filter(|(field, ..)| field != meant);
        let has_all = others.map(|(.., place)| place).all(|place| self.registry.defaults.contains_key(place));
        let is_clear = is_last && has_all && fitting.next().is_none();
        let Some(found) = self.diagnostics.last_mut() else { return };
        found.help = Some(format!("without names, this value is for `{first}`, so write the names of the fields"));
        let names = fields[..at].iter().map(|(field, ..)| field).chain([meant]);
        let named = names.zip(args).map(|(field, arg)| (Span::new(arg.value.span.start, arg.value.span.start), format!("{field}: ")));
        found.change = if is_clear { named.collect() } else { Vec::new() };
    }

    /// The message for a function that is used as a value, where the type `wanted` has only the parameters without default
    /// values. Whoever calls the value can't know them.
    /// `at` is the place of its name, and `whole` also has a type in front and brackets behind.
    pub(super) fn takes_fewer(&self, sig: &FnSig, wanted: &Type, own: &Type, (at, whole): (Span, Span)) -> Option<Diagnostic> {
        let given = wanted.as_fn()?.params.len();
        let left_out = sig.params.get(given..)?;
        if left_out.is_empty() || !left_out.iter().all(|(.., place)| self.registry.defaults.contains_key(place)) {
            return None;
        }
        let names: Vec<&str> = sig.params[..given].iter().map(|(name, ..)| name.trim_start_matches('_')).collect();
        let found = Diagnostic::error(format!("type mismatch: expected `{wanted}`, found `{own}`"), at).with_code("type-mismatch");
        let ["self", others @ ..] = &names[..] else { return Some(in_closure(found, &names.join(", "), whole)) };
        // `Door.width` with a door is `door.width()`.
        let door = if others.contains(&"it") { "value" } else { "it" };
        let mut found = in_closure(found, &others.join(", "), whole);
        let names: Vec<&str> = [door].iter().chain(others).copied().collect();
        found.change[0] = (Span::new(whole.start, at.start), format!("|{}| {door}.", names.join(", ")));
        Some(found)
    }

    /// Adds the closure to write if a method gives one item to `function`, and all other parameters have default values.
    pub(super) fn or_in_closure(&self, found: Diagnostic, function: &str, at: Span) -> Diagnostic {
        let Some([(first, ..), others @ ..]) = self.registry.functions.get(function).map(|sig| &sig.params[..]) else { return found };
        if others.is_empty() || !others.iter().all(|(.., place)| self.registry.defaults.contains_key(place)) {
            return found;
        }
        in_closure(found, first.trim_start_matches('_'), at)
    }

    /// The first of `args` has the wrong type. If it fits a later parameter that has its default value, the name was
    /// forgotten: `connect("a", true)` for `connect("a", tls: true)`.
    pub(super) fn or_with_name(&mut self, params: &[(String, Type, Span)], args: &[CallArg], given: &Type) {
        let mut both = params.iter().zip(args);
        let Some(((skipped, _, place), arg)) = both.next() else { return };
        // One that has no default value can't be left out.
        if arg.name.is_some() || is_put_in(arg.value.span) || !self.registry.defaults.contains_key(place) {
            return;
        }
        let fits = both.filter(|((_, ty, _), later)| is_put_in(later.value.span) && self.can_be(&arg.value, given, ty));
        let fits: Vec<&str> = fits.map(|((name, ..), _)| name.trim_start_matches('_')).collect();
        let Some(found) = self.diagnostics.last_mut().filter(|_| !fits.is_empty()) else { return };
        let skipped = skipped.trim_start_matches('_');
        let start = arg.value.span.start;
        (found.help, found.change) = match &fits[..] {
            [meant] => {
                let help = format!("to leave out `{skipped}`, write the name of the other one");
                (Some(help), vec![(Span::new(start, start), format!("{meant}: "))])
            }
            // Only the reader knows which one it is for.
            _ => {
                let names: Vec<String> = fits.iter().map(|name| format!("`{name}`")).collect();
                (Some(format!("to leave out `{skipped}`, write the name of the one that it is for: {}", names.join(" or "))), Vec::new())
            }
        };
    }

    /// Whether `value` fits where a `ty` is needed. It has the type `given` where nothing says which one is needed.
    fn can_be(&self, value: &Expr, given: &Type, ty: &Type) -> bool {
        let wanted = ty.in_sum();
        let is_right_literal = match &value.kind {
            ExprKind::Literal(Literal::Int { suffix: None, .. }) => matches!(wanted, Type::Int(_)),
            _ => *wanted == Type::Str && gives_only_quoted(value),
        };
        !given.is_error() && (is_right_literal || is_assignable(self.registry, ty, given) || becomes_number(ty, given))
    }

    fn complete(&mut self, call: Span, left_out: Vec<LeftOut>) {
        let values: Option<Vec<&Expr>> = left_out.iter().map(|one| self.registry.defaults[&one.of].as_ref()).collect();
        // A wrong default value is reported where it is written.
        let Some(values) = values else { return };
        let hidden = values.into_iter().find_map(|value| self.hidden_type(value, call));
        match hidden {
            Some(found) => self.report(found),
            None => _ = self.findings.defaults.insert(call, left_out),
        }
    }

    /// The message for a call where a variable has the same name as a type in this default value.
    fn hidden_type(&self, value: &Expr, call: Span) -> Option<Diagnostic> {
        let mut hidden = None;
        in_expr(value, &mut |node| {
            if let Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) = node {
                hidden = hidden.or_else(|| self.lookup_var(name).map(|id| (name, id)));
            }
        });
        let (name, id) = hidden?;
        let found = Diagnostic::error(format!("a default value of this call needs the type `{name}`, but `{name}` is a variable here"), call)
            .with_code("default-value")
            .with_label(self.vars[id].decl_span, "hides the type")
            .with_help("give the variable another name");
        Some(found)
    }
}

/// A default value, and what is written around it.
pub(super) struct Written<'p> {
    name: &'p Ident,
    ty: &'p TypeExpr,
    value: &'p Expr,
    /// The key in `TypeRegistry::defaults`.
    place: Span,
    is_field: bool,
    /// The type has a type parameter in it. The value fits all of them then, see `fits_any`.
    depends: bool,
    /// The module that it is written in.
    module: &'p str,
}

/// The struct that `Options(..)` or `Stack[int](..)` makes, if `callee` is the name of one.
fn name_of_struct(callee: &Expr) -> Option<&str> {
    match &callee.kind {
        ExprKind::Ident(name) => Some(name),
        ExprKind::Index { object, .. } | ExprKind::TypeArgs { object, .. } => name_of_struct(object),
        _ => None,
    }
}

/// True for the values that fit a type with a type parameter in it, whatever that will be.
fn fits_any(ty: &TypeExpr, value: &Expr) -> bool {
    match (&ty.kind, &value.kind) {
        (TypeKind::Optional(_), ExprKind::Literal(Literal::None)) => true,
        (TypeKind::Optional(inner), _) => fits_any(inner, value),
        (TypeKind::List(_), ExprKind::List(items)) => items.is_empty(),
        (TypeKind::Map(..), ExprKind::Map(entries)) => entries.is_empty(),
        (TypeKind::Ref { inner, .. }, ExprKind::Unary { op: UnaryOp::Ref, expr }) => fits_any(inner, expr),
        (TypeKind::Generic { name, .. }, ExprKind::Call { callee, args }) => {
            args.is_empty() && name_of_struct(callee) == Some(&name.name)
        }
        _ => false,
    }
}

/// The advice for a wrong default value has to lead to a right one. In a function, some other things are possible.
fn advice_for(one: &Written, found: &mut Diagnostic) {
    let value = one.value.span;
    if found.change.iter().any(|(_, text)| text.contains("f\"")) {
        // `4` for a text can be `"4"`. Formatted text is no default value.
        found.change.clear();
        match one.value.kind {
            ExprKind::Literal(Literal::Int { .. } | Literal::Float { .. }) => {
                let quote = |at: usize| (Span::new(at, at), "\"".to_string());
                found.change = vec![quote(value.start), quote(value.end)];
            }
            _ => found.help = None,
        }
    } else if one.is_field && matches!(one.value.kind, ExprKind::Unary { op: UnaryOp::Ref, .. }) && found.code == Some("borrowed-temporary") {
        let and = |at: usize| (Span::new(at, at + 1), String::new());
        found.help = Some("without the `&`, the field has a value of its own".to_string());
        found.change = vec![and(one.ty.span.start), and(value.start)];
    }
}

impl<'p> ProgramChecker<'p> {
    /// Notes the default values of all parameters and fields. The names and the constants of the program are known by now.
    pub(super) fn collect_defaults(&mut self, program: &'p Program) -> Vec<Written<'p>> {
        let mut all = Vec::new();
        for item in &program.items {
            let of_type = type_params_of(item);
            if let Item::Struct(s) = item {
                let fields: Vec<&Ident> = s.fields.iter().map(|f| &f.name).collect();
                for f in &s.fields {
                    let Some(value) = f.default.as_deref() else { continue };
                    let one = Written { name: &f.name, ty: &f.ty, value, place: f.name.span, is_field: true, depends: false, module: module_of(&s.name.name) };
                    self.note_default(one, &[of_type], &fields, &mut all);
                }
            }
            if let Item::Trait(t) = item {
                t.functions.iter().for_each(|f| self.note_defaults_of(f, module_of(&t.name.name), of_type, true, &mut all));
            }
            for f in item.functions() {
                let Item::Impl(i) = item else {
                    let owner = f.owner.as_ref().unwrap_or(&f.name.name);
                    self.note_defaults_of(f, module_of(owner), of_type, false, &mut all);
                    continue;
                };
                for value in f.params.iter().filter_map(|p| p.default.as_deref()) {
                    let of_trait = i.trait_name().unwrap_or_default();
                    let found = Diagnostic::error("the function of an `impl` can't have default values", value.span)
                        .with_code("default-value")
                        .with_note("with a value of its own for each type, the same call would mean different things")
                        .with_help(format!("write it in the trait `{of_trait}`, and leave it out here"));
                    self.report(found);
                }
            }
        }
        if self.registry.defaults.is_empty() {
            return all;
        }
        for item in &program.items {
            let Item::Impl(i) = item else { continue };
            let Some(of_trait) = i.trait_name().filter(|name| self.registry.traits.contains_key(*name)) else { continue };
            for f in &i.functions {
                let declared = self.trait_decl(of_trait).functions.iter().find(|d| d.name.name == without_impl(&f.name.name));
                for (declared, param) in declared.into_iter().flat_map(|d| &d.params).zip(&f.params) {
                    if let Some(value) = self.registry.defaults.get(&declared.span).cloned() {
                        self.registry.defaults.insert(param.span, value);
                    }
                }
            }
        }
        self.find_endless_defaults(program, &all);
        all
    }

    fn note_defaults_of(&mut self, f: &'p FnDecl, module: &'p str, of_type: &[Ident], in_trait: bool, all: &mut Vec<Written<'p>>) {
        let this = [Ident::new("Self".to_string(), f.name.span)];
        let type_params = [of_type, &f.type_params[..], if in_trait { &this[..] } else { &[] }];
        let mut first: Option<&Param> = None;
        for p in &f.params {
            let Some(value) = p.default.as_deref() else {
                if let Some(first) = first {
                    let message = format!("`{}` has no default value, so it has to come before `{}`", p.name.name, first.name.name);
                    let found = Diagnostic::error(message, p.span).with_code("default-value").with_label(first.span, "has a default value");
                    self.report(found);
                }
                continue;
            };
            first = first.or(Some(p));
            let one = Written { name: &p.name, ty: &p.ty, value, place: p.span, is_field: false, depends: false, module };
            let params: Vec<&Ident> = f.params.iter().map(|p| &p.name).collect();
            self.note_default(one, &type_params, &params, all);
        }
    }

    /// `params` are the parameters of the function, or the fields of the struct.
    fn note_default(&mut self, one: Written<'p>, type_params: &[&[Ident]], params: &[&Ident], all: &mut Vec<Written<'p>>) {
        let is_open = |name: &str| type_params.iter().any(|own| own.iter().any(|p| p.name == name));
        let depends = mentions(one.ty, &is_open);
        let wrong = |message: String, at: Span| Diagnostic::error(message, at).with_code("default-value");
        let name = &one.name.name;
        let problem = if !one.is_field && matches!(one.ty.kind, TypeKind::Ref { mutable: true, .. }) {
            let found = wrong(format!("`{name}` can't have a default value, because the function changes it"), one.value.span);
            Some(found.with_note("in a call without it, nobody could see what is changed"))
        } else if let Some(found) = self.problem_in(one.value, &one, params) {
            Some(found)
        } else if depends && !fits_any(one.ty, one.value) {
            let found = wrong(format!("this default value doesn't fit every type that `{name}` can have"), one.value.span);
            Some(found.with_label(one.ty.span, "depends on a type parameter").with_help("`none`, `[]` and `[:]` fit, as in `first: T? = none`"))
        } else {
            None
        };
        let mut value = one.value.clone();
        self.name_constants(&mut value);
        self.registry.defaults.insert(one.place, problem.is_none().then_some(value));
        match problem {
            Some(found) => self.report(found),
            None => all.push(Written { depends, ..one }),
        }
    }

    /// Gives the constants in a default value a name that no variable has, see `OF_DEFAULT`.
    fn name_constants(&mut self, value: &mut Expr) {
        match &mut value.kind {
            // One of another module already has its module in the name.
            ExprKind::Ident(name) if !name.contains("::") => {
                let Some(constant) = self.registry.consts.get(name).cloned() else { return };
                name.insert_str(0, OF_DEFAULT);
                self.registry.consts.insert(name.clone(), constant);
            }
            ExprKind::Unary { expr, .. } | ExprKind::ArrayRepeat { value: expr, .. } => self.name_constants(expr),
            ExprKind::Binary { left, right, .. } => {
                self.name_constants(left);
                self.name_constants(right);
            }
            ExprKind::List(items) => items.iter_mut().for_each(|item| self.name_constants(item)),
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    self.name_constants(key);
                    self.name_constants(value);
                }
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Field { object, .. } = &mut callee.kind {
                    self.name_constants(object);
                }
                args.iter_mut().for_each(|arg| self.name_constants(&mut arg.value));
            }
            // The other kinds have no constant inside, or can't be in a default value: see `problem_in`.
            _ => {}
        }
    }

    /// The help for a value that can only be worked out in the function.
    fn in_function(&self, one: &Written, does: &str) -> String {
        let name = &one.name.name;
        if one.is_field {
            return format!("leave out the default value, and {does} in a function that makes the struct, such as `new`");
        }
        let first = match text_of_optional(one.ty, &self.registry) {
            Some(ty) => format!("use an optional, `{name}: {ty} = none`"),
            None => "use an optional with the default value `none`".to_string(),
        };
        format!("{first}, and {does} in the function: `let {name} = {name} else {}`", text_of(one.value))
    }

    /// Why `value`, a part of the default value `one`, can't be there. It has to be the same in every call, without any work.
    fn problem_in(&self, value: &Expr, one: &Written, params: &[&Ident]) -> Option<Diagnostic> {
        let wrong = |message: String, at: Span| Some(Diagnostic::error(message, at).with_code("default-value"));
        let inside = |value: &Expr| self.problem_in(value, one, params);
        match &value.kind {
            ExprKind::Literal(_) => None,
            ExprKind::Format(parts) if parts.iter().all(|part| matches!(part, FormatPart::Text(_))) => None,
            ExprKind::Ident(name) if !one.is_field && params.iter().any(|p| p.name == *name) => {
                let found = wrong(format!("a default value can't use another parameter, here `{name}`"), value.span)?;
                Some(found.with_help(self.in_function(one, "work out the value")))
            }
            // A mistake in a constant is reported where the constant is.
            ExprKind::Ident(name) if self.registry.consts.contains_key(name) || self.registry.wrong_consts.contains(name) => None,
            ExprKind::Ident(name) if one.is_field && params.iter().any(|field| field.name == *name) => {
                let found = wrong(format!("a default value can't use another field, here `{name}`"), value.span)?;
                Some(found.with_help(self.in_function(one, "work out the value")))
            }
            // `int.max`, or a variant without values.
            ExprKind::Field { object, .. } if matches!(&object.kind, ExprKind::Ident(name) if is_builtin_type(name) || self.is_enum(name)) => None,
            ExprKind::Unary { op: UnaryOp::Neg | UnaryOp::Not | UnaryOp::BitNot | UnaryOp::Ref, expr } => inside(expr),
            ExprKind::ArrayRepeat { value, .. } => inside(value),
            ExprKind::Binary { left, right, .. } => inside(left).or_else(|| inside(right)),
            ExprKind::List(items) => items.iter().find_map(inside),
            ExprKind::Map(entries) => entries.iter().find_map(|(key, value)| inside(key).or_else(|| inside(value))),
            ExprKind::Call { callee, args } if self.makes_value(callee) => args.iter().find_map(|arg| inside(&arg.value)),
            // A constant text becomes a `str` with `HOST.copy()`.
            ExprKind::Call { callee, args } if args.is_empty() && self.is_copy_of_constant(callee) => None,
            ExprKind::Call { .. } => {
                let found = wrong("a default value can't call a function".to_string(), value.span)?;
                let why = "the call would run each time the value is left out, and nobody would see it there";
                Some(found.with_note(why).with_help(self.in_function(one, "call it")))
            }
            _ => {
                let found = wrong("this can't be a default value".to_string(), value.span)?;
                Some(found.with_note(
                    "it can be a number, a text, a `bool`, a `char`, `none`, a constant, and a list, a map, a struct or a variant of an enum made of these",
                ))
            }
        }
    }

    fn is_enum(&self, name: &str) -> bool {
        self.registry.enums.contains_key(name) || self.templates.types.get(name).is_some_and(|item| matches!(item, Item::Enum(_)))
    }

    fn is_struct(&self, name: &str) -> bool {
        self.registry.structs.contains_key(name) || self.templates.types.get(name).is_some_and(|item| matches!(item, Item::Struct(_)))
    }

    fn is_copy_of_constant(&self, callee: &Expr) -> bool {
        let ExprKind::Field { object, field } = &callee.kind else { return false };
        field.name == "copy" && matches!(&object.kind, ExprKind::Ident(name) if self.registry.consts.contains_key(name))
    }

    /// True for `Options` in `Options(port: 1)`, and for `Shape.Circle` in `Shape.Circle(1.0)`, but not for a function in
    /// the type.
    fn makes_value(&self, callee: &Expr) -> bool {
        match &callee.kind {
            ExprKind::Field { object, field } => {
                name_of_struct(object).is_some_and(|name| self.is_enum(name) && !self.registry.functions.contains_key(&format!("{name}.{}", field.name)))
            }
            _ => name_of_struct(callee).is_some_and(|name| self.is_struct(name)),
        }
    }

    /// Reports each field whose default value makes a struct that needs the same default value again.
    fn find_endless_defaults(&mut self, program: &'p Program, all: &[Written<'p>]) {
        let structs = program.items.iter().filter_map(|item| match item {
            Item::Struct(s) => Some((s.name.name.as_str(), s)),
            _ => None,
        });
        let structs: HashMap<&str, &StructDecl> = structs.collect();
        for one in all.iter().filter(|one| one.is_field) {
            let mut seen = vec![one.place];
            let mut open = vec![one.place];
            let mut is_endless = false;
            while let Some(place) = open.pop() {
                let Some(Some(value)) = self.registry.defaults.get(&place) else { continue };
                in_expr(value, &mut |node| {
                    let Node::Expr(Expr { kind: ExprKind::Call { callee, args }, .. }) = node else { return };
                    let Some(made) = name_of_struct(callee).and_then(|name| structs.get(name)) else { return };
                    let has_names = args.first().is_none_or(|arg| arg.name.is_some());
                    for (i, f) in made.fields.iter().enumerate() {
                        let is_given = match has_names {
                            true => args.iter().any(|arg| arg.name.as_ref().is_some_and(|name| name.name == f.name.name)),
                            false => i < args.len(),
                        };
                        if is_given || f.default.is_none() {
                            continue;
                        }
                        is_endless |= f.name.span == one.place;
                        if !seen.contains(&f.name.span) {
                            seen.push(f.name.span);
                            open.push(f.name.span);
                        }
                    }
                });
            }
            if is_endless {
                let found = Diagnostic::error(format!("the default value of `{}` needs itself", one.name.name), one.value.span)
                    .with_code("default-value")
                    .with_note("it makes a struct that leaves this field out again, and that would never end");
                self.report(found);
                self.registry.defaults.insert(one.place, None);
            }
        }
    }

    /// Checks each default value once, as if somebody wrote it where the parameter or the field is. Otherwise a mistake would
    /// only show up in a call, maybe in another module.
    pub(super) fn check_defaults(&mut self, all: Vec<Written<'p>>) {
        for (i, one) in all.into_iter().enumerate() {
            // `none`, `[]` and `[:]` fit every type.
            if one.depends || !matches!(self.registry.defaults.get(&one.place), Some(Some(_))) {
                continue;
            }
            let span = one.value.span;
            let key = format!("default#{i}");
            let value = one.value.clone();
            // Without a reference to the program: a mistake in the type is reported where the type is.
            let kind = if one.is_field {
                StmtKind::Let { mutable: false, name: one.name.clone(), ty: Some(one.ty.clone()), value }
            } else {
                let ty = self.resolve_value_type(one.ty);
                let sig = FnSig {
                    name: key.clone(),
                    has_self: false,
                    params: vec![(one.name.name.clone(), ty, one.ty.span)],
                    param_from: vec![Vec::new()],
                    return_type: Type::Void,
                    return_from: None,
                    error_type: None,
                    error_from: None,
                    gives_held: Vec::new(),
                    is_closure: false,
                    span,
                    places: SigPlaces::default(),
                };
                self.registry.functions.insert(key.clone(), sig);
                let callee = Box::new(Expr { kind: ExprKind::Ident(key.clone()), span: span.hidden(0) });
                let args = vec![CallArg { name: None, value, span }];
                StmtKind::Expr { expr: Expr { kind: ExprKind::Call { callee, args }, span: span.hidden(1) }, has_semi: false }
            };
            let test = TestDecl {
                name: Ident::new(key.clone(), span),
                body: Block { stmts: vec![Stmt { kind, span }], span },
                span,
            };
            let mut around = test.as_fn(0);
            around.name.name = if one.module.is_empty() { format!("{key} around") } else { format!("{}::{key} around", one.module) };
            let before = self.diagnostics.len();
            self.check_function(&around, &HashMap::new());
            self.registry.functions.remove(&key);
            if self.diagnostics.len() > before {
                self.registry.defaults.insert(one.place, None);
                self.diagnostics[before..].iter_mut().for_each(|found| advice_for(&one, found));
            }
        }
    }
}
