//! `encode` and `decode`: a type that is something else in JSON, such as a date that is a text.
//!
//! The trait can't say what these two take and give, because that is different for each type. So this reads their
//! signatures and compares them with each other. `json` then calls them in the code that it writes for the type.

use super::calls::built_in_owner;
use super::generics::{Rewrite, walk_type};
use super::json::{self, JSON, Way};
use super::*;
use crate::names::module_of;
use crate::types::{CODABLE, DECODABLE, ENCODABLE, OwnForm, OwnHalf};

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
                let own = declared(program, owner).and_then(|of| of.function(stored));
                let f = i.functions.iter().find(|f| f.name.name == *stored).or(own);
                let way = if name == ENCODE { Way::Write } else { Way::Read };
                let form = f.filter(|_| !def.wrong.contains(name)).and_then(|f| self.form_of(program, i, f, way));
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
        self.find_circles(&all);
        for found in &all {
            self.check_form(found);
        }
    }

    /// False if something else says already how the type is written or read, which is reported.
    fn note_half(&mut self, owner: &str, half: OwnHalf, way: Way) -> bool {
        let known = self.registry.own_json.entry(owner.to_string()).or_default();
        let place = if way == Way::Write { &mut known.encode } else { &mut known.decode };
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
    fn form_of(&mut self, program: &'p Program, i: &ImplDecl, f: &FnDecl, way: Way) -> Option<OwnForm> {
        let owner = short(i.type_name()?);
        let (wrong, help) = match way {
            Way::Write => (wrong_encode(f), "write it like this: `fn encode(&self) -> str { ... }`".to_string()),
            Way::Read => {
                let help = format!("write it like this: `fn decode(text: &str) -> {owner} fails str {{ ... }}`");
                (wrong_decode(f, i), help)
            }
        };
        if let Some((message, at)) = wrong {
            let found = Diagnostic::error(message.replace("TYPE", owner), at).with_code("impl-signature").with_help(help);
            self.report(found);
            return None;
        }
        let ty = match way {
            Way::Write => f.return_type.as_ref()?,
            Way::Read => &f.params[0].ty,
        };
        let TypeKind::Generic { name, args } = &ty.kind else {
            return Some(OwnForm::Value(ty.clone()));
        };
        match (way, name.name.as_str(), args.as_slice()) {
            (Way::Read, ITEMS, [item]) => Some(OwnForm::Items(item.clone())),
            (Way::Read, MEMBERS, [key, value]) => {
                Some(OwnForm::Members { key: key.clone(), value: value.clone(), is_map: false })
            }
            (Way::Write, LIST_OF | OBJECT_OF, [values]) => {
                let form = looped(program, values, name.name == OBJECT_OF);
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
        let half = if name == ENCODE { &own.encode } else { &own.decode };
        let key = format!("{owner}.{}", half.as_ref()?.function);
        self.registry.functions.get(&key).cloned()
    }

    /// Reports the types that are encoded as themselves without an end: `encode` of A gives a B, and `encode` of B an A.
    fn find_circles(&mut self, all: &[Found]) {
        let mut known: HashSet<(Way, &str)> = HashSet::new();
        for found in all {
            let mut way_there = vec![found.owner.to_string()];
            while let Some(next) = self.encoded_as(way_there.last().expect("the first one"), found.way) {
                if let Some(start) = way_there.iter().position(|name| *name == next) {
                    let circle = &way_there[start..];
                    if start > 0 || circle.iter().any(|name| known.contains(&(found.way, name))) {
                        break;
                    }
                    let does = if found.way == Way::Write { "written as" } else { "read from" };
                    let rest: String = circle[1..].iter().map(|other| format!("`{other}`, which is {does} ")).collect();
                    let message = format!("`{}` is {does} {rest}`{0}` again", found.owner);
                    let at = match found.way {
                        Way::Write => found.f.return_type.as_ref().map_or(found.f.name.span, |ty| ty.span),
                        Way::Read => found.f.params[0].ty.span,
                    };
                    let wrong = Diagnostic::error(message, at)
                        .with_code("own-json")
                        .with_note("JSON needs a type at the end that is a text, a number, a list or a struct with fields");
                    self.report(wrong);
                    known.insert((found.way, found.owner));
                    break;
                }
                way_there.push(next);
            }
        }
        // Nothing may follow a circle later.
        for (way, owner) in known {
            let own = self.registry.own_json.get_mut(owner).expect("it is in the circle");
            let half = if way == Way::Write { &mut own.encode } else { &mut own.decode };
            half.as_mut().expect("it is in the circle").form = None;
        }
    }

    /// The type that `owner` is written as, if that type can have an `encode` too.
    fn encoded_as(&self, owner: &str, way: Way) -> Option<String> {
        let own = self.registry.own_json.get(owner)?;
        let half = if way == Way::Write { &own.encode } else { &own.decode };
        let Some(OwnForm::Value(ty)) = &half.as_ref()?.form else { return None };
        let mut ty = ty;
        while let TypeKind::Ref { inner, .. } | TypeKind::Optional(inner) = &ty.kind {
            ty = inner;
        }
        ty.item_name().filter(|name| self.registry.own_json.contains_key(*name)).map(str::to_string)
    }

    /// Reports a type inside that JSON has nothing for. For a generic type, only the actual types tell, so that is
    /// reported where it is used.
    fn check_form(&mut self, found: &Found) {
        let Found { i, owner, f, way } = *found;
        if self.registry.generic_types.contains_key(owner) {
            return;
        }
        let ty = self.type_called(owner);
        let half = |own: &'_ crate::types::OwnJson| if way == Way::Write { own.encode.clone() } else { own.decode.clone() };
        let Some(half) = self.registry.own_json.get(owner).and_then(half).filter(|half| half.form.is_some()) else { return };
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
        let own = self.registry.own_json.get_mut(owner).expect("it was found above");
        let half = if way == Way::Write { &mut own.encode } else { &mut own.decode };
        half.as_mut().expect("it was found above").form = None;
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

fn wrong_decode(f: &FnDecl, i: &ImplDecl) -> Option<(&'static str, Span)> {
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
    if !is_same_type(result, &i.ty) {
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

fn behind_pointers(ty: &TypeExpr) -> &TypeExpr {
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
            OwnForm::Members { key: (**key).clone(), value: (**value).clone(), is_map: true }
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

fn declared<'p>(program: &'p Program, name: &str) -> Option<Declared<'p>> {
    program.items.iter().find_map(|item| match item {
        Item::Struct(s) if s.name.name == name => {
            Some(Declared { params: &s.type_params, functions: &s.methods, fields: &s.fields })
        }
        Item::Enum(e) if e.name.name == name => {
            Some(Declared { params: &e.type_params, functions: &e.methods, fields: &[] })
        }
        _ => None,
    })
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

/// What a loop over a value of the type `values` gives. None if that is no loop, or if an object needs something else.
fn looped(program: &Program, values: &TypeExpr, is_object: bool) -> Option<OwnForm> {
    let of = behind_pointers(values);
    // A loop over one of these gives pointers.
    let pointer = |ty: &TypeExpr| TypeExpr {
        kind: TypeKind::Ref { mutable: false, inner: Box::new(ty.clone()) },
        span: ty.span,
    };
    match &of.kind {
        TypeKind::List(item) | TypeKind::Array { elem: item, .. } if !is_object => Some(OwnForm::Items(pointer(item))),
        TypeKind::Map(key, _) if !is_object => Some(OwnForm::Items(pointer(key))),
        TypeKind::Map(key, value) => Some(OwnForm::Members { key: pointer(key), value: pointer(value), is_map: true }),
        _ => {
            let own = declared(program, of.item_name()?)?;
            let next = own.function("next").filter(|f| f.has_self && f.params.len() == 1)?;
            let TypeKind::Optional(item) = &next.return_type.as_ref()?.kind else { return None };
            let item = own.for_types_of(of, item);
            if !is_object {
                return Some(OwnForm::Items(item));
            }
            let of = behind_pointers(&item);
            let entry = declared(program, of.item_name()?)?;
            let field = |name: &str| {
                let field = entry.fields.iter().find(|field| field.name.name == name)?;
                Some(entry.for_types_of(of, &field.ty))
            };
            Some(OwnForm::Members { key: field("key")?, value: field("value")?, is_map: false })
        }
    }
}
