//! `encode` and `decode`: a type that is something else in JSON, such as a date that is a text.
//!
//! The trait can't say what these two take and give, because that is different for each type. So this reads their
//! signatures and compares them with each other. `json` then calls them in the code that it writes for the type.

use super::calls::built_in_owner;
use super::generics::{Rewrite, walk_type};
use super::json::{self, JSON, Way};
use super::*;
use crate::ast::fmt_type;
use crate::names::module_of;
use crate::types::{CODABLE, DECODABLE, ENCODABLE, EachMember, OwnForm, OwnHalf};

const ENCODE: &str = "encode";
const DECODE: &str = "decode";
const FIELDS: &str = "fields";
const LIST_OF: &str = "std/json::ListOf";
const OBJECT_OF: &str = "std/json::ObjectOf";
const ITEMS: &str = "std/json::Items";
const MEMBERS: &str = "std/json::Members";

/// Which of the two functions an `impl` of this trait can have, although the trait itself doesn't say so.
pub(crate) fn functions_of(of_trait: &str) -> &'static [&'static str] {
    match of_trait {
        CODABLE => &[ENCODE, DECODE],
        ENCODABLE => &[ENCODE],
        DECODABLE => &[DECODE],
        _ => &[],
    }
}

/// One `encode` or `decode`, and the `impl` that it belongs to.
struct Found<'p> {
    i: &'p ImplDecl,
    owner: &'p str,
    f: &'p FnDecl,
    way: Way,
}

/// The structs and enums of the program, by their names.
type Types<'p> = HashMap<&'p str, Declared<'p>>;

impl<'p> ProgramChecker<'p> {
    /// Adds `encode` and `decode` to the functions of an `impl`, if the type itself has them, and reports a missing one.
    /// Returns the missing ones, or None if the `impl` is about `fields` or about another trait.
    pub(super) fn own_json_in(
        &mut self,
        i: &ImplDecl,
        owner: &str,
        functions: &mut HashMap<String, String>,
    ) -> Option<Vec<&'static str>> {
        let of_trait = i.trait_name()?;
        let names = functions_of(of_trait);
        let is_written = names.iter().any(|name| functions.contains_key(*name));
        let has = |name: &&&str| self.own_function(owner, name, i).is_some();
        if of_trait == CODABLE && !is_written && (functions.contains_key(FIELDS) || has(&&FIELDS) || !names.iter().all(|n| has(&n))) {
            return None;
        }
        if names.is_empty() {
            return None;
        }
        let (own, missing): (Vec<&str>, Vec<&str>) =
            names.iter().filter(|name| !functions.contains_key(**name)).partition(|name| has(name));
        functions.extend(own.iter().map(|name| (name.to_string(), name.to_string())));
        if let Some(fields) = functions.get(FIELDS) {
            let at = i.functions.iter().find(|f| f.name.name == *fields).map_or(i.head(), |f| f.name.span);
            let found = Diagnostic::error("`fields` does nothing next to `encode` and `decode`", at)
                .with_code("own-json")
                .with_note("they already say everything about this type in JSON");
            self.report(found);
        }
        if let [name] = missing[..] {
            let is_half = of_trait == CODABLE;
            let (half, never) = if name == DECODE { ("Encodable", "read") } else { ("Decodable", "written") };
            let text = if name == DECODE { "fn decode(...) -> TYPE" } else { "fn encode(&self) -> ..." };
            let text = text.replace("TYPE", short(owner));
            let help = match is_half {
                true => format!("write `{text}` in it, or `impl {half}` if a `{}` is never {never}", short(owner)),
                false => format!("write `{text} {{ ... }}` in it"),
            };
            let message = format!("`{name}` of the trait `{of_trait}` is missing in this `impl`");
            self.report(Diagnostic::error(message, i.head()).with_code("missing-in-impl").with_help(help));
        }
        Some(missing)
    }

    /// Notes every `encode` and `decode`, and reports what can't be right.
    pub(super) fn read_own_json(&mut self, program: &'p Program) {
        let mut traits = program.items.iter().filter_map(|item| if let Item::Impl(i) = item { i.trait_name() } else { None });
        if traits.all(|of| functions_of(of).is_empty()) {
            return;
        }
        let types = declared(program);
        let mut all: Vec<Found<'p>> = Vec::new();
        for item in &program.items {
            let Item::Impl(i) = item else { continue };
            let (Some(of_trait), Some(owner)) = (i.trait_name(), i.type_name()) else { continue };
            if functions_of(of_trait).is_empty() {
                continue;
            }
            // Without this, the `impl` has a mistake that is reported already.
            let stored_as = built_in_owner(owner).unwrap_or(owner);
            let def = self.registry.impl_of(stored_as, of_trait).filter(|def| def.span == i.head());
            let Some(def) = def.cloned() else { continue };
            for &name in functions_of(of_trait) {
                let Some(stored) = def.functions.get(name) else { continue };
                if owner == JSON || is_builtin_type(owner) {
                    let found = Diagnostic::error(format!("`{owner}` has its own JSON already"), i.head())
                        .with_code("own-json")
                        .with_help("write the `impl` for a struct with this value in it");
                    self.report(found);
                    break;
                }
                let in_impl = i.functions.iter().find(|f| f.name.name == *stored);
                let of_type = types.get(owner).and_then(|of| Some((of, of.function(stored)?))).filter(|_| in_impl.is_none());
                let f = in_impl.or(of_type.map(|(_, f)| f));
                let way = if name == ENCODE { Way::Write } else { Way::Read };
                let params = of_type.map_or(&i.type_params[..], |(of, _)| of.params);
                let form = f.filter(|_| !def.wrong.contains(name)).and_then(|f| self.form_of(&types, i, f, way, params));
                let half = OwnHalf {
                    at: i.head(),
                    module: if f.is_some_and(|f| f.name.name == name) { module_of(owner).to_string() } else { i.module.clone() },
                    function: stored.clone(),
                    params: i.type_params.iter().map(|param| param.name.clone()).collect(),
                    form,
                    can_fail: f.is_some_and(|f| f.error_type.is_some()),
                };
                if self.note_half(owner, half, way)
                    && let Some(f) = f
                {
                    all.push(Found { i, owner, f, way });
                }
            }
        }
        for found in &all {
            self.compare_halves(found);
        }
        self.find_circles(&types, &all);
        for found in &all {
            self.check_form(found);
        }
    }

    /// False if something else says already how the type is written or read, which is reported.
    fn note_half(&mut self, owner: &str, half: OwnHalf, way: Way) -> bool {
        let known = self.registry.own_json.entry(owner.to_string()).or_default();
        let place = known.half_mut(way);
        let first = place.as_ref().map(|other| other.at);
        let fields = self.registry.json_fields.get(owner).map(|fields| fields.at);
        let first = first.or(fields.filter(|at| *at != half.at));
        let Some(first) = first else {
            *place = Some(half);
            return true;
        };
        let does = if way == Way::Write { "written as JSON" } else { "read from JSON" };
        let found = Diagnostic::error(format!("two `impl`s say how `{owner}` is {does}"), half.at)
            .with_code("own-json")
            .with_label(first, "the other one is here")
            .with_help("remove one of the two: `Codable` is `Encodable` and `Decodable` together");
        self.report(found);
        false
    }

    /// What `encode` gives or `decode` takes. None after a mistake in the signature, which is reported here or where the
    /// types in it are looked up.
    ///
    /// `params` are the types in the brackets as they are called around `f`. The type itself can have other names for them
    /// than the `impl`, and only those of the `impl` are noted.
    fn form_of(&mut self, types: &Types, i: &ImplDecl, f: &FnDecl, way: Way, params: &[Ident]) -> Option<OwnForm> {
        let in_impl = |ty: &TypeExpr| {
            let mut ty = ty.clone();
            walk_type(&mut ty, &mut Rename(params, &i.type_params));
            ty
        };
        let params: Vec<&str> = params.iter().map(|param| param.name.as_str()).collect();
        let types_in_it = if params.is_empty() { String::new() } else { format!("[{}]", params.join(", ")) };
        let owner = format!("{}{types_in_it}", short(i.type_name()?));
        let (wrong, help) = match way {
            Way::Write => (wrong_encode(f), "write it like this: `fn encode(&self) -> str { ... }`".to_string()),
            Way::Read => {
                let help = format!("write it like this: `fn decode(text: &str) -> {owner} fails str {{ ... }}`");
                (wrong_decode(f, i, in_impl), help)
            }
        };
        if let Some((message, at)) = wrong {
            let found = Diagnostic::error(message.replace("TYPE", &owner), at).with_code("impl-signature").with_help(help);
            self.report(found);
            return None;
        }
        let ty = &in_impl(match way {
            Way::Write => f.return_type.as_ref()?,
            Way::Read => &f.params[0].ty,
        });
        let TypeKind::Generic { name, args } = &ty.kind else {
            return Some(OwnForm::Value(ty.clone()));
        };
        match (way, name.name.as_str(), args.as_slice()) {
            (Way::Read, ITEMS, [item]) => Some(OwnForm::Items(item.clone())),
            (Way::Read, MEMBERS, [key, value]) => {
                Some(OwnForm::Members { key: key.clone(), value: value.clone(), each: EachMember::Struct { is_pointer: false } })
            }
            (Way::Write, LIST_OF | OBJECT_OF, [values]) => {
                let form = looped(types, values, name.name == OBJECT_OF);
                if form.is_none() {
                    let (what, needs) = match name.name == LIST_OF {
                        true => ("list", "a list, a map, or a type with `fn next(&mut self) -> T?`"),
                        false => ("object", "a map, or a type whose `next` gives a struct with a `key` and a `value`"),
                    };
                    let found = Diagnostic::error(format!("these values can't be written as {what}", what = with_article(what)), values.span)
                        .with_code("own-json")
                        .with_help(format!("`{}` needs {needs}", short(&name.name)));
                    self.report(found);
                }
                form
            }
            (Way::Read, LIST_OF | OBJECT_OF, _) | (Way::Write, ITEMS | MEMBERS, _) => {
                let (this, that) = match way {
                    Way::Read => ("`decode` can't take", "it can take `Items` or `Members`"),
                    Way::Write => ("`encode` can't give", "it can give `ListOf` or `ObjectOf`"),
                };
                let found = Diagnostic::error(format!("{this} `{}`", short(&name.name)), ty.span)
                    .with_code("own-json")
                    .with_help(that);
                self.report(found);
                None
            }
            _ => Some(OwnForm::Value(ty.clone())),
        }
    }

    /// With both halves in one `impl`, `decode` has to take what `encode` gives.
    fn compare_halves(&mut self, found: &Found) {
        if found.way == Way::Write || found.i.trait_name() != Some(CODABLE) {
            return;
        }
        let Some(own) = self.registry.own_json.get(found.owner) else { return };
        let form = |half: &'_ Option<OwnHalf>| half.as_ref().and_then(|half| half.form.clone());
        let (Some(gives), Some(takes)) = (form(&own.encode), form(&own.decode)) else { return };
        if are_same(&gives, &takes) {
            return;
        }
        let at = found.f.params[0].ty.span;
        let encode = self.function_called(ENCODE, found.owner).map(|sig| sig.places.result);
        let is_text = matches!(&gives, OwnForm::Value(ty) if is_text(ty));
        let mut wrong = Diagnostic::error("`decode` has to take what `encode` gives", at)
            .with_code("own-json")
            .with_help(if is_text { "for a text, it takes a `&str`" } else { "it takes the value itself, without a `&`" });
        if let Some(at) = encode {
            wrong = wrong.with_label(at, "`encode` gives this");
        }
        self.report(wrong);
    }

    /// The signature of `encode` or `decode` for the type `owner`, which may be generic.
    fn function_called(&self, name: &str, owner: &str) -> Option<FnSig> {
        let own = self.registry.own_json.get(owner)?;
        let half = own.half(if name == ENCODE { Way::Write } else { Way::Read });
        let key = format!("{owner}.{}", half?.function);
        self.registry.functions.get(&key).cloned()
    }

    /// Reports the types whose JSON has no end, because a value of the type is always inside of it again: `encode` of A
    /// gives a B, and `encode` of B an A.
    fn find_circles(&mut self, types: &Types<'p>, all: &[Found]) {
        let mut ended = HashSet::new();
        for found in all {
            let Found { owner, f, way, .. } = *found;
            let circle = [false, true].into_iter().find_map(|is_inside| {
                let registry = &self.registry;
                let (steps, seen) = (Vec::new(), HashSet::new());
                let mut search = Circle { registry, types, owner, way, is_inside, steps, seen, has_other: false };
                let is_found = search.goes_back_from(&found.i.ty, &ended);
                if !is_found && !search.has_other {
                    ended.extend(search.seen.into_iter().map(|ty| (way, is_inside, ty)));
                }
                is_found.then_some(search.steps)
            });
            let Some(steps) = circle else { continue };
            let does = if way == Way::Write { "written as" } else { "read from" };
            let mut message = format!("`{owner}` is {does} ");
            for step in &steps[1..] {
                message += &match step.field {
                    None => format!("`{}`, which is {does} ", step.ty),
                    Some(field) => format!("`{}`, whose field `{field}` is ", step.ty),
                };
            }
            let at = match way {
                Way::Write => f.return_type.as_ref().map_or(f.name.span, |ty| ty.span),
                Way::Read => f.params[0].ty.span,
            };
            let wrong = Diagnostic::error(format!("{message}`{owner}` again"), at)
                .with_code("own-json")
                .with_note("JSON needs a type at the end that is a text, a number, a list or a struct with fields");
            self.report(wrong);
            self.forget_form(owner, way);
        }
    }

    /// Reports a type inside that JSON has nothing for. For a generic type, only the actual types tell, so that is
    /// reported where it is used.
    fn check_form(&mut self, found: &Found) {
        let Found { i, owner, f, way } = *found;
        if self.registry.generic_types.contains_key(owner) {
            return;
        }
        let ty = self.type_called(owner);
        let half = self.registry.own_json.get(owner).and_then(|own| own.half(way)).cloned();
        let Some(half) = half.filter(|half| half.form.is_some()) else { return };
        let place = match way {
            Way::Write => f.return_type.as_ref().map_or(f.name.span, |ty| ty.span),
            Way::Read => f.params[0].ty.span,
        };
        let mut wrong = None;
        if way == Way::Read && self.registry.contains_borrow(&ty) {
            let message = format!("`decode` can't make a `{owner}`, because it has a pointer in it");
            let help = "use `str` and values without a `&` in it, or `impl Encodable` if it is only written";
            wrong = Some(
                Diagnostic::error(message, f.return_type.as_ref().map_or(place, |ty| ty.span))
                    .with_code("own-json")
                    .with_note("the text that is read is gone afterwards, so nothing can point into it")
                    .with_help(help),
            );
        } else if let Some(problem) = json::problem(&self.registry, &ty, way, &[]) {
            wrong = Some(problem.error(place));
        } else {
            let key = format!("{owner}.{}", half.function);
            let private = json::private_fields(&self.registry, &ty, way);
            if let Some((other, field)) = private.into_iter().find(|(other, field)| self.registry.is_private(&key, other, field, false)) {
                let private = json::PrivateInJson { way, owner: other, field, call: place };
                wrong = Some(private.error(&self.registry, place));
            }
        }
        let Some(wrong) = wrong else { return };
        self.report(wrong);
        debug_assert_eq!(half.at, i.head());
        self.forget_form(owner, way);
    }

    /// Nothing may follow the type of a half with a mistake later.
    fn forget_form(&mut self, owner: &str, way: Way) {
        let own = self.registry.own_json.get_mut(owner).expect("it was noted before");
        own.half_mut(way).as_mut().expect("it was noted before").form = None;
    }

    fn type_called(&self, name: &str) -> Type {
        let ty = TypeExpr { kind: TypeKind::Named(name.to_string()), span: Span::default() };
        resolve_type_with_registry(&self.registry, &ty, false, &mut Vec::new())
    }
}

fn with_article(what: &str) -> String {
    format!("{} {what}", if what.starts_with('o') { "an" } else { "a" })
}

fn wrong_encode(f: &FnDecl) -> Option<(&'static str, Span)> {
    let is_pointer = |p: &Param| matches!(p.ty.kind, TypeKind::Ref { mutable: false, .. });
    match (f.has_self, f.params.as_slice()) {
        (true, [this]) if is_pointer(this) => {}
        (true, [this, ..]) if !is_pointer(this) => return Some(("`encode` only looks at the value, so it takes `&self`", this.span)),
        (true, [_, more, ..]) => return Some(("`encode` takes nothing but `&self`", more.span)),
        _ => return Some(("`encode` has to take `&self`", f.name.span)),
    }
    if let Some(error) = &f.error_type {
        return Some(("`encode` can't fail", error.span));
    }
    f.return_type.is_none().then_some(("`encode` has to give the value that is written", f.name.span))
}

fn wrong_decode(f: &FnDecl, i: &ImplDecl, in_impl: impl Fn(&TypeExpr) -> TypeExpr) -> Option<(&'static str, Span)> {
    let param = match (f.has_self, f.params.as_slice()) {
        (true, params) => return Some(("`decode` makes a new `TYPE`, so it takes no `self`", params[0].span)),
        (false, [param]) => param,
        (false, [_, more, ..]) => return Some(("`decode` takes only the value from the JSON", more.span)),
        (false, []) => return Some(("`decode` has to take the value from the JSON", f.name.span)),
    };
    if matches!(param.ty.kind, TypeKind::Ref { .. }) && !is_view(&param.ty) {
        return Some(("`decode` takes the value itself, so there is no `&` before its type", param.ty.span));
    }
    // Often it only looks at the text, and then nothing has to be copied for it.
    if param.ty.item_name() == Some("str") {
        return Some(("`decode` takes a text as `&str`", param.ty.span));
    }
    let Some(result) = &f.return_type else {
        return Some(("`decode` has to give the type `TYPE`", f.name.span));
    };
    // A `Self` that is left stands where it can't, which is reported there.
    if !result.mentions_self() && !is_same_type(&in_impl(result), &i.ty) {
        return Some(("`decode` has to give the type `TYPE`", result.span));
    }
    let error = f.error_type.as_ref()?;
    (error.item_name() != Some("str")).then_some(("`decode` can only fail with a `str`", error.span))
}

/// True for `&str`.
fn is_view(ty: &TypeExpr) -> bool {
    matches!(&ty.kind, TypeKind::Ref { mutable: false, inner } if inner.item_name() == Some("str"))
}

fn is_text(ty: &TypeExpr) -> bool {
    behind_pointers(ty).item_name() == Some("str")
}

pub(super) fn behind_pointers(ty: &TypeExpr) -> &TypeExpr {
    match &ty.kind {
        TypeKind::Ref { inner, .. } => behind_pointers(inner),
        _ => ty,
    }
}

/// The type with the values themselves instead of the pointers in it, because they are the same in JSON.
fn without_pointers(ty: &TypeExpr) -> TypeExpr {
    struct Remove;
    impl Rewrite for Remove {
        fn type_expr(&mut self, ty: &mut TypeExpr) {
            while let TypeKind::Ref { inner, .. } = &ty.kind {
                *ty = (**inner).clone();
            }
        }
    }
    let mut ty = ty.clone();
    walk_type(&mut ty, &mut Remove);
    ty
}

/// True for the same type, wherever the two are written.
fn is_same_type(a: &TypeExpr, b: &TypeExpr) -> bool {
    let one = |name: &str| built_in_owner(name).unwrap_or(name).to_string();
    let is_same = match (&a.kind, &b.kind) {
        (TypeKind::Qualified { item, .. }, _) => return is_same_type(item, b),
        (_, TypeKind::Qualified { item, .. }) => return is_same_type(a, item),
        (TypeKind::Named(a), TypeKind::Named(b)) => one(a) == one(b),
        (TypeKind::Generic { name: a, .. }, TypeKind::Generic { name: b, .. }) => a.name == b.name,
        (TypeKind::Array { len: a, .. }, TypeKind::Array { len: b, .. }) => a.get() == b.get(),
        (TypeKind::Ref { mutable: a, .. }, TypeKind::Ref { mutable: b, .. }) => a == b,
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    };
    let (a, b) = (a.parts(), b.parts());
    is_same && a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| is_same_type(a, b))
}

/// True if `decode` takes what `encode` gives.
fn are_same(gives: &OwnForm, takes: &OwnForm) -> bool {
    let is_same = |a: &TypeExpr, b: &TypeExpr| is_same_type(&without_pointers(a), &without_pointers(b));
    match (whole(gives), whole(takes)) {
        (OwnForm::Value(a), OwnForm::Value(b)) => is_same(&a, &b),
        (OwnForm::Items(a), OwnForm::Items(b)) => is_same(&a, &b),
        (OwnForm::Members { key, value, .. }, OwnForm::Members { key: k, value: v, .. }) => {
            is_same(&key, &k) && is_same(&value, &v)
        }
        _ => false,
    }
}

/// A list and a map as `Items` and `Members`, because they are the same in JSON.
fn whole(form: &OwnForm) -> OwnForm {
    let OwnForm::Value(ty) = form else { return form.clone() };
    match &behind_pointers(ty).kind {
        TypeKind::List(item) => OwnForm::Items((**item).clone()),
        TypeKind::Map(key, value) => {
            OwnForm::Members { key: (**key).clone(), value: (**value).clone(), each: EachMember::Two }
        }
        _ => form.clone(),
    }
}

/// A struct or an enum of the program.
struct Declared<'p> {
    params: &'p [Ident],
    functions: &'p [FnDecl],
    fields: &'p [Field],
}

impl<'p> Declared<'p> {
    fn function(&self, name: &str) -> Option<&'p FnDecl> {
        self.functions.iter().find(|f| f.name.name == name)
    }

    /// `ty` as it is for the types in the brackets of `of`.
    fn for_types_of(&self, of: &TypeExpr, ty: &TypeExpr) -> TypeExpr {
        let types = self.params.iter().map(|param| param.name.as_str()).zip(of.behind_module().parts());
        let mut ty = ty.clone();
        walk_type(&mut ty, &mut Replace(types.collect()));
        ty
    }
}

fn declared<'p>(program: &'p Program) -> Types<'p> {
    let one = |item: &'p Item| match item {
        Item::Struct(s) => {
            Some((s.name.name.as_str(), Declared { params: &s.type_params, functions: &s.methods, fields: &s.fields }))
        }
        Item::Enum(e) => {
            Some((e.name.name.as_str(), Declared { params: &e.type_params, functions: &e.methods, fields: &[] }))
        }
        _ => None,
    };
    program.items.iter().filter_map(one).collect()
}

/// Writes the second names for type parameters in place of the first ones.
struct Rename<'p>(&'p [Ident], &'p [Ident]);

impl Rewrite for Rename<'_> {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        if let TypeKind::Named(name) = &mut ty.kind
            && let Some((_, other)) = self.0.iter().zip(self.1).find(|(own, _)| own.name == *name)
        {
            name.clone_from(&other.name);
        }
    }
}

/// Writes other types in place of the type parameters.
struct Replace<'a>(HashMap<&'a str, &'a TypeExpr>);

impl Rewrite for Replace<'_> {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        if let TypeKind::Named(name) = &ty.kind
            && let Some(actual) = self.0.get(name.as_str())
        {
            *ty = (*actual).clone();
        }
    }
}

/// Goes from a type with its own JSON to the types in it, until the first one comes again.
///
/// A generic type starts with its own `T`, and then every type with its name is the same circle again: `G[T]` that is read
/// from `G[[T]]` has no end either. So this finds every circle, also those that need a certain type for `T`: at the smallest
/// type in such a circle, nothing depends on what its `T` stands for.
struct Circle<'a, 'p> {
    registry: &'a TypeRegistry,
    types: &'a Types<'p>,
    owner: &'a str,
    way: Way,
    /// True for the types that are always somewhere in the value: in an array, and in a field that can't be missing. False
    /// for the ones that are the whole value, also if it can be `none`: a `null` for `none` would be a `null` for the type.
    is_inside: bool,
    /// The way to the type that is looked at.
    steps: Vec<Step<'p>>,
    seen: HashSet<String>,
    /// There is a circle that the first type isn't in. It is found from there.
    has_other: bool,
}

/// One type on the way, and the field that the next one is in.
struct Step<'p> {
    ty: String,
    field: Option<&'p str>,
}

/// So many types, and so long names, are only there if they get longer without an end. That is found from another type.
const MOST_SEEN: usize = 2000;

impl<'p> Circle<'_, 'p> {
    fn goes_back(&mut self, ty: &TypeExpr, ended: &HashSet<(Way, bool, String)>) -> bool {
        match &ty.kind {
            TypeKind::Ref { inner, .. } | TypeKind::Qualified { item: inner, .. } => self.goes_back(inner, ended),
            TypeKind::Optional(inner) => !self.is_inside && self.goes_back(inner, ended),
            TypeKind::Array { elem, len } => self.is_inside && len.get() != Some(0) && self.goes_back(elem, ended),
            TypeKind::Named(name) | TypeKind::Generic { name: Ident { name, .. }, .. } => {
                name == self.owner || self.goes_back_from(ty, ended)
            }
            _ => false,
        }
    }

    /// The same from what is in the type `ty`.
    fn goes_back_from(&mut self, ty: &TypeExpr, ended: &HashSet<(Way, bool, String)>) -> bool {
        let Some(name) = ty.item_name() else { return false };
        let (own, declared) = (self.registry.own_json.get(name), self.types.get(name));
        if own.is_none() && (!self.is_inside || declared.is_none_or(|of| of.fields.is_empty())) {
            return false;
        }
        let known = (self.way, self.is_inside, fmt_type(ty));
        if ended.contains(&known) {
            return false;
        }
        let (.., text) = known;
        let is_endless = text.len() > MOST_SEEN || self.seen.len() > MOST_SEEN;
        if is_endless || !self.seen.insert(text.clone()) {
            self.has_other |= is_endless || self.steps.iter().any(|step| step.ty == text);
            return false;
        }
        self.steps.push(Step { ty: text, field: None });
        if let Some(own) = own {
            if let Some(OwnHalf { params, form: Some(OwnForm::Value(form)), .. }) = own.half(self.way) {
                let types = params.iter().map(String::as_str).zip(ty.behind_module().parts());
                let mut form = form.clone();
                walk_type(&mut form, &mut Replace(types.collect()));
                if self.goes_back(&form, ended) {
                    return true;
                }
            }
        } else if let Some(of) = declared {
            let said = self.registry.json_fields.get(name);
            for field in of.fields {
                let is_left_out = said.and_then(|said| said.fields.get(&field.name.name));
                if is_left_out.is_some_and(|one| one.omit_empty || one.omit && self.way == Way::Write) {
                    continue;
                }
                self.steps.last_mut().expect("it was just added").field = Some(&field.name.name);
                if self.goes_back(&of.for_types_of(ty, &field.ty), ended) {
                    return true;
                }
            }
        }
        self.steps.pop();
        false
    }
}

/// What a loop over a value of the type `values` gives. None if that is no loop, or if an object needs something else.
fn looped(types: &Types, values: &TypeExpr, is_object: bool) -> Option<OwnForm> {
    let of = behind_pointers(values);
    // A loop over one of these gives pointers.
    let pointer = |ty: &TypeExpr| TypeExpr {
        kind: TypeKind::Ref { mutable: false, inner: Box::new(ty.clone()) },
        span: ty.span,
    };
    match &of.kind {
        TypeKind::List(item) | TypeKind::Array { elem: item, .. } if !is_object => Some(OwnForm::Items(pointer(item))),
        TypeKind::Map(key, _) if !is_object => Some(OwnForm::Items(pointer(key))),
        TypeKind::Map(key, value) => Some(OwnForm::Members { key: pointer(key), value: pointer(value), each: EachMember::Two }),
        _ => {
            let own = types.get(of.item_name()?)?;
            let next = own.function("next").filter(|f| f.has_self && f.params.len() == 1)?;
            let TypeKind::Optional(item) = &next.return_type.as_ref()?.kind else { return None };
            let item = own.for_types_of(of, item);
            if !is_object {
                return Some(OwnForm::Items(item));
            }
            let of = behind_pointers(&item);
            let entry = types.get(of.item_name()?)?;
            let field = |name: &str| {
                let field = entry.fields.iter().find(|field| field.name.name == name)?;
                Some(entry.for_types_of(of, &field.ty))
            };
            let each = EachMember::Struct { is_pointer: matches!(item.kind, TypeKind::Ref { .. }) };
            Some(OwnForm::Members { key: field("key")?, value: field("value")?, each })
        }
    }
}
