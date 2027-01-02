//! Traits, and the `impl`s that give their functions to a type.
//!
//! A function of an `impl` is stored like a method of the type, under a name that nobody can write (see
//! `names::name_functions`). `circle.area()` is looked up here once. After that it has this name, so moving,
//! borrowing, closing and the later stages treat it like any other method, and the call costs nothing more.

use super::decls::resolve_type_with_registry;
use super::generics::{Template, TemplateOrigin, rename_type_params, type_params_of, type_to_expr, wrong_count};
use super::limits::{has_mistake, lacks_trait};
use super::own_names::Used;
use super::wording::built_in_methods;
use super::*;
use crate::names::{IN_MODULE, module_of, name_functions, name_in_trait, name_now, without_impls};
use crate::types::{CODABLE, DEBUG, EQUALS, EQUATABLE, FROM, FROM_FN, FloatType, HASHABLE, HasTrait, ImplDef, Limit, STRING, TraitDef, TraitFn, version_name};
use std::sync::Arc;

/// What a limit is, for something else after the `:`.
pub(super) const LIMIT_HELP: &str = "a limit is a trait, such as `T: Shape`";

/// The declarations behind `TypeRegistry::traits` and `TypeRegistry::impls`.
#[derive(Default, Clone)]
pub(super) struct Traits<'p> {
    decls: HashMap<&'p str, &'p TraitDecl>,
    impls: Vec<&'p ImplDecl>,
    /// The functions of every `impl` with a mistake in its first line. No type gets them, so calls of them would be
    /// reported too.
    lost: HashSet<&'p str>,
    /// The functions with a mistake after a `from`, as `Circle.name` and `Shape.name`. What they borrow from isn't
    /// known then.
    pub(super) wrong_from: HashSet<String>,
    /// The functions of an `impl` whose trait has a `from` for a result with a `Self`. They can repeat it, also if the
    /// type can't hold a borrow: `fn read(text: &str) -> Self from text` for `int`.
    pub(super) repeated_from: HashSet<Span>,
}

/// What a trait or an `impl` says about one of its functions, where the two differ.
struct Difference {
    /// `it gives `i64`, but the trait says `f64``
    message: String,
    at: Span,
    in_trait: Span,
    help: Option<String>,
}

fn other_type_params(f: &FnDecl, at: Span, has: usize) -> Difference {
    let message = format!("it has {}, but the trait says {}", count(has, "type parameter"), f.type_params.len());
    Difference { message, at, in_trait: f.name.span, help: None }
}

/// The program with a name for every function of an `impl`, if it doesn't come from `names::join`.
pub(crate) fn with_names(program: &Program) -> Option<Program> {
    let lacks_name = |item: &Item| match item {
        Item::Impl(i) => i.functions.iter().any(|f| !f.name.name.contains(IN_MODULE)),
        _ => false,
    };
    if !program.items.iter().any(lacks_name) {
        return None;
    }
    let mut program = program.clone();
    for item in &mut program.items {
        if let Item::Impl(i) = item {
            i.replace_self();
            name_functions(i);
        }
    }
    Some(program)
}

/// Writes `Circle.area` in a message, and not the name that the function is stored under.
pub(super) fn show_names(diagnostic: &mut Diagnostic) {
    let labels = diagnostic.labels.iter_mut().map(|label| &mut label.message);
    let remarks = diagnostic.notes.iter_mut().chain(&mut diagnostic.help);
    for text in std::iter::once(&mut diagnostic.message).chain(remarks).chain(labels) {
        if text.contains(IN_MODULE)
            && let Some(shown) = without_impls(text)
        {
            *text = shown;
        }
    }
}

/// `&self`, `&mut self` or `self`.
fn form_of_self(sig: &FnSig) -> &'static str {
    match sig.params.first() {
        Some((_, Type::Ref { mutable: true, .. }, _)) => "&mut self",
        Some((_, Type::Ref { .. } | Type::StrView, _)) => "&self",
        _ => "self",
    }
}

/// What to write before the value in `Shape.area(&circle)`.
fn sign_for(f: &FnDecl) -> &'static str {
    match f.params.first().map(|p| &p.ty.kind) {
        Some(TypeKind::Ref { mutable: true, .. }) => "&mut ",
        Some(TypeKind::Ref { .. }) => "&",
        _ => "",
    }
}

pub(super) fn no_self_here(at: Span) -> Diagnostic {
    Diagnostic::error("`Self` only stands for a type in a trait or an `impl`", at)
        .with_code("unknown-type")
        .with_help("write the name of the type")
}

pub(super) fn type_named(registry: &TypeRegistry, name: &str) -> Type {
    let ty = TypeExpr { kind: TypeKind::Named(name.to_string()), span: Span::default() };
    resolve_type_with_registry(registry, &ty, false, &mut Vec::new())
}

/// The type parameter that every function with a body in a trait has.
fn self_param() -> &'static [Ident] {
    static PARAM: std::sync::LazyLock<[Ident; 1]> = std::sync::LazyLock::new(|| [Ident::new(SELF, Span::default())]);
    &*PARAM
}

impl<'p> ProgramChecker<'p> {
    /// Leaves out calls that only fail because their `impl` has a mistake, which is in the list too.
    pub(super) fn drop_lost_calls(&mut self) {
        let is_lost = |d: &Diagnostic| {
            let name = d.message.rsplit_once("has no method `").and_then(|(_, rest)| rest.strip_suffix('`'));
            d.code == Some("no-such-member") && name.is_some_and(|name| self.traits.lost.contains(name))
        };
        self.diagnostics.retain(|d| !is_lost(d));
    }

    /// True if names in function bodies change while they are checked: `first` to `first[i64]`, and `area` to
    /// the name of the function in an `impl`.
    pub(super) fn has_new_names(&self) -> bool {
        self.has_generics() || !self.registry.impls.is_empty()
    }

    /// Notes a trait, so that every `impl` and every call can look it up.
    pub(super) fn collect_trait(&mut self, t: &'p TraitDecl) {
        let one = |f: &FnDecl| TraitFn { name: f.name.clone(), has_self: f.has_self, sign: sign_for(f) };
        let def = TraitDef {
            is_pub: t.is_pub,
            span: t.name.span,
            functions: t.functions.iter().map(one).collect(),
            seen_in: t.seen_in.clone(),
        };
        self.registry.traits.insert(t.name.name.clone(), def);
        self.traits.decls.insert(&t.name.name, t);
    }

    /// False for a trait whose name was taken already. Nothing else looks at it, so that is the only mistake.
    pub(super) fn is_known_trait(&self, t: &TraitDecl) -> bool {
        self.traits.decls.get(t.name.name.as_str()).is_some_and(|known| std::ptr::eq(*known, t))
    }

    /// Reports mistakes in a trait that don't need any `impl` to see them.
    pub(super) fn check_trait(&mut self, t: &'p TraitDecl) {
        if !self.is_known_trait(t) {
            return;
        }
        let of_trait = self.add_stand_ins(t.type_params.iter());
        for (i, f) in t.functions.iter().enumerate() {
            let name = &f.name;
            self.check_type_params(&f.type_params, &[]);
            if let Some(first) = t.functions[..i].iter().find(|other| other.name.name == name.name) {
                let found = Diagnostic::error(format!("`{}` is twice in this trait", name.name), name.span)
                    .with_code("duplicate-declaration")
                    .with_label(first.name.span, "first declared here");
                self.report(found);
            }
            if name.name == "copy" {
                let found = Diagnostic::error("a trait can't have a function named `copy`", name.span)
                    .with_code("method-named-copy")
                    .with_note("every type already has a built-in `.copy()` method");
                self.report(found);
            }
            // `Self` stands for each type with an `impl`, which can hold a borrow.
            let added = self.add_stand_ins(self_param().iter().chain(&f.type_params));
            let outer = std::mem::replace(&mut self.impossible, Impossible::RefuseIfCertain);
            let key = format!("{}.{}", t.name.name, name.name);
            let mut sig = self.signature_of(f, key);
            if !self.resolve_from_in(f, &mut sig) {
                self.traits.wrong_from.insert(sig.name.clone());
            }
            self.impossible = outer;
            added.iter().for_each(|name| self.registry.remove_stand_in(name));
        }
        of_trait.iter().for_each(|name| self.registry.remove_stand_in(name));
    }

    /// Adds a stand-in for each of these type parameters that has none, and returns their names.
    fn add_stand_ins<'i>(&mut self, params: impl Iterator<Item = &'i Ident>) -> Vec<String> {
        let mut added = Vec::new();
        for p in params {
            if !self.registry.is_type_name(&p.name) && !is_builtin_type(&p.name) {
                self.registry.add_stand_in(&p.name, true);
                added.push(p.name.clone());
            }
        }
        added
    }

    /// Notes the functions with a body, which are checked like a function with the limit `[Self: Shape]`.
    pub(super) fn collect_bodies(&mut self, t: &'p TraitDecl) {
        for f in t.functions.iter().filter(|f| f.has_body()) {
            let key = format!("{}.{}", t.name.name, f.name.name);
            let template = Template { decl: f, owner_params: self_param(), origin: TemplateOrigin::Trait };
            self.templates.functions.entry(key).or_insert(template);
        }
    }

    /// Fills in what a `Self` holds that a function of a trait gives, where `f` is how the trait has it and `of_self` is
    /// the type. Without a `from`, it can only hold pointers that were in another `Self` before. So the text that
    /// `fn read(text: &str) -> Self` reads can go away, whatever type it is for.
    pub(super) fn settle_self(&self, f: &FnDecl, of_self: &Type, sig: &mut FnSig) {
        let with_self = f.params.iter().enumerate().filter(|(_, p)| p.ty.mentions_self());
        let sources: Vec<FromSource> = with_self.map(|(param, _)| FromSource { param, fields: Vec::new() }).collect();
        let is_only_self = |written: &Option<TypeExpr>, ty: &Type| {
            written.as_ref().is_some_and(TypeExpr::holds_self) && !self.registry.holds_more_than(ty, of_self)
        };
        if f.return_from.is_empty() && is_only_self(&f.return_type, &sig.return_type) {
            sig.return_from = Some(sources.clone());
            sig.gives_held.push(Gives::Result);
        }
        if f.error_from.is_empty() && sig.error_type.as_ref().is_some_and(|ty| is_only_self(&f.error_type, ty)) {
            sig.error_from = Some(sources);
            sig.gives_held.push(Gives::Error);
        }
    }

    /// Notes an `impl` and declares its functions. All traits, types and methods are known by now.
    pub(super) fn declare_impl(&mut self, i: &'p ImplDecl, seen_fns: &mut HashMap<String, Span>) {
        let names = i.functions.iter().map(|f| crate::names::without_impl(&f.name.name));
        let help = "the trait goes before `for`: `impl Shape for Circle`";
        let (of_trait, owner) = (self.trait_named(&i.of_trait, "after `impl`", help), self.owner_of(i));
        let (Some(t), Some(owner)) = (of_trait, owner) else {
            self.traits.lost.extend(names);
            return;
        };
        let of_trait = &t.name.name;
        if of_trait == DEBUG && is_builtin_type(&owner) {
            let found = Diagnostic::error(format!("`{owner}` already has the trait `Debug`"), i.head())
                .with_code("built-in-impl")
                .with_help("only a struct or an enum can say itself how its values are shown");
            self.report(found);
            self.traits.lost.extend(names);
            return;
        }
        if let Some(found) = wrong_rule(of_trait, &owner, i) {
            self.report(found);
            self.traits.lost.extend(names);
            return;
        }
        if let Some(found) = self.useless_from(of_trait, &owner, i) {
            self.report(found);
            self.traits.lost.extend(names);
            return;
        }
        if let Some(first) = self.registry.impl_of(&owner, of_trait) {
            let first = first.span;
            let message = format!("there are two `impl {of_trait} for {owner}`");
            // The one next to the trait or the type belongs there, and its file may not know the other one. Then the
            // one in the main module is the user's own.
            let known = self.traits.impls.iter().find(|other| other.head() == first);
            let known = known.map_or("", |other| other.module.as_str());
            let is_next_to = |name: &str, module: &str| !is_builtin_type(name) && module_of(name) == module;
            let belongs = |module: &str| is_next_to(of_trait, module) || is_next_to(&owner, module);
            let is_first_extra = match (belongs(known), belongs(&i.module)) {
                (true, _) => false,
                (false, true) => true,
                (false, false) => known.is_empty() && !i.module.is_empty(),
            };
            let (extra, other, label) = match is_first_extra {
                true => (first, i.head(), "the other one is here"),
                false => (i.head(), first, "the first one is here"),
            };
            let found = Diagnostic::error(message, extra)
                .with_code("duplicate-impl")
                .with_label(other, label)
                .with_note(match of_trait.starts_with(FROM) {
                    true => "a type can have `From` only once for each type in brackets",
                    false => "a type can have a trait only once in the whole program",
                });
            self.report(found);
            return;
        }
        let mut functions = HashMap::new();
        for f in &i.functions {
            let name = crate::names::without_impl(&f.name.name);
            let of = t.functions.iter().find(|of| of.name.name == name);
            if of.is_some() || json_own::functions_of(of_trait).contains(&name) || hashable::is_key(of_trait, name) {
                let has_self = |ty: &Option<TypeExpr>| ty.as_ref().is_some_and(TypeExpr::mentions_self);
                let repeats_from = |of: &FnDecl| {
                    !of.return_from.is_empty() && has_self(&of.return_type)
                        || !of.error_from.is_empty() && has_self(&of.error_type)
                };
                if of.is_some_and(repeats_from) {
                    self.traits.repeated_from.insert(f.span);
                }
                functions.entry(name.to_string()).or_insert_with(|| f.name.name.clone());
                self.declare_fn(f, &i.type_params, seen_fns);
            } else {
                let found = Diagnostic::error(format!("the trait `{of_trait}` has no function `{name}`"), f.name.span)
                    .with_code("not-in-trait");
                let known = t.functions.iter().map(|f| (f.name.name.as_str(), f.name.span));
                self.report(match of_trait.as_str() {
                    HASHABLE => found.with_help("only `key` can be in it, which says what counts: `fn key(&self) -> int { return self.id }`"),
                    _ => or_similar(found, name, known, "declared here"),
                });
            }
        }
        self.read_own_key(i, &owner);
        // JSON has two ways to write an `impl`, and only one of them is in the trait.
        let own_json = self.own_json_in(i, &owner, &mut functions);
        let asked = if own_json.is_some() { &[][..] } else { &t.functions };
        let mut missing: Vec<&FnDecl> = Vec::new();
        for f in asked {
            let name = &f.name.name;
            if functions.contains_key(name) {
                continue;
            }
            let of_the_trait = name_in_trait(of_trait, name);
            if f.has_body() {
                let template = Template { decl: f, owner_params: &i.type_params, origin: TemplateOrigin::OfType };
                self.templates.functions.entry(format!("{owner}.{of_the_trait}")).or_insert(template);
            }
            if self.own_function(&owner, name, i).is_some() {
                functions.insert(name.clone(), name.clone());
            } else if f.has_body() {
                functions.insert(name.clone(), of_the_trait);
            } else if missing.iter().all(|m| m.name.name != *name) {
                missing.push(f);
            }
        }
        if !missing.is_empty() {
            let names: Vec<&str> = missing.iter().map(|f| f.name.name.as_str()).collect();
            let are = if names.len() == 1 { "is" } else { "are" };
            let message = format!("{} of the trait `{of_trait}` {are} missing in this `impl`", listed(&names));
            let mut found = Diagnostic::error(message, i.head()).with_code("missing-in-impl");
            for f in &missing {
                let key = format!("{owner}.{}", f.name.name);
                let is_private = self.registry.private.get(&format!("{key}()"));
                found = found.with_label(f.name.span, "declared here");
                if let Some(own) = is_private {
                    found = found.with_label(*own, "this one is private to its module");
                }
            }
            if !json_own::functions_of(of_trait).is_empty() {
                found = found.with_note("a type that is something else in JSON, such as a text, has `encode` and `decode` instead");
            }
            let first = crate::names::as_written(&signature_text(missing[0]), &i.module);
            self.report(found.with_help(format!("write `{first} {{ ... }}` in it")));
        }
        let mut wrong: HashSet<String> = missing.iter().map(|f| f.name.name.clone()).collect();
        wrong.extend(own_json.into_iter().flatten().map(str::to_string));
        functions.extend(wrong.iter().map(|name| (name.clone(), name.clone())));
        // `collect_limits` reports the ones that aren't a trait.
        let limit = |(param, written): &(usize, TypeExpr)| {
            let t = self.traits.decls.get(written.item_name()?)?;
            Some((*param, t.name.name.clone()))
        };
        let limits = i.type_limits.iter().filter_map(limit).collect();
        let def = ImplDef { of_trait: of_trait.clone(), span: i.head(), functions, wrong, limits };
        Arc::make_mut(self.registry.impls.entry(owner).or_default()).push(def);
        self.traits.impls.push(i);
    }

    /// The error for an `impl From[..]` that `try` would never use.
    fn useless_from(&self, of_trait: &str, owner: &str, i: &ImplDecl) -> Option<Diagnostic> {
        if !of_trait.starts_with(FROM) {
            return None;
        }
        let of_owner = crate::names::from_trait(&TypeExpr { kind: TypeKind::Named(owner.to_string()), ..i.ty.clone() });
        let (message, help) = if is_builtin_type(owner) {
            let help = "with `fails str`, `try` takes the text of an error that has an `impl Debug`";
            (format!("`{owner}` can't have the trait `From`"), (owner == "str").then_some(help))
        } else if of_owner == *of_trait {
            let help = "`try` gives an error on as it is if the function has the same one";
            (format!("`impl {of_trait} for {owner}` would never be used"), Some(help))
        } else {
            return None;
        };
        let found = Diagnostic::error(message, i.head()).with_code("built-in-impl");
        Some(found.with_some_help(help.map(str::to_string)))
    }

    pub(super) fn trait_decl(&self, of_trait: &str) -> &'p TraitDecl {
        self.traits.decls[of_trait]
    }

    /// The trait that is written `place`, such as after `impl`. Reports anything else that is written there.
    pub(super) fn trait_named(&mut self, written: &TypeExpr, place: &str, help: &str) -> Option<&'p TraitDecl> {
        let at = written.span;
        let Some(name) = written.item_name() else {
            self.report(Diagnostic::error(format!("expected the name of a trait {place}"), at));
            return None;
        };
        let Some(t) = self.traits.decls.get(name).copied() else {
            let is_type = self.registry.is_type_name(name) || self.registry.generic_types.contains_key(name);
            let found = if is_type || is_builtin_type(name) {
                Diagnostic::error(format!("`{name}` is a type, not a trait"), at)
                    .with_code("unknown-trait")
                    .with_help(help)
            } else {
                let found = Diagnostic::error(format!("cannot find trait `{name}`"), at).with_code("unknown-trait");
                let known = self.registry.traits.iter().map(|(name, def)| (name.as_str(), def.span));
                or_similar(found, name, in_module_of(name, known), "defined here")
            };
            self.report(found);
            return None;
        };
        if !t.type_params.is_empty() {
            // `names::open_traits` has replaced the ones that are right. The ones of the user are reported there.
            if name == FROM {
                let found = Diagnostic::error("the trait `From` needs one type in brackets", at)
                    .with_code("type-argument-count")
                    .with_help("write the type of the other error: `From[ParseError]`");
                self.report(found);
            }
            return None;
        }
        if matches!(written.behind_module().kind, TypeKind::Generic { .. }) {
            let found = Diagnostic::error(format!("the trait `{name}` has no type parameters"), at)
                .with_code("type-argument-count");
            self.report(found);
        }
        Some(t)
    }

    /// The name of the type after `for`, as its methods have it. Reports a type that can't have an `impl`.
    fn owner_of(&mut self, i: &ImplDecl) -> Option<String> {
        let at = i.ty.span;
        // The type parameters are written here for the first time, so they can't be looked up.
        if let TypeKind::Generic { name, args } = &i.ty.kind
            && let Some(params) = self.registry.generic_types.get(&name.name)
        {
            if let Some(problem) = wrong_count(&name.name, params.len(), args.len()) {
                self.report(Diagnostic::error(problem, at).with_code("type-argument-count"));
                return None;
            }
            let is_type = |p: &&Ident| {
                let registry = &self.registry;
                is_builtin_type(&p.name) || registry.type_places.contains_key(&p.name)
            };
            if let Some(p) = i.type_params.iter().find(is_type) {
                let letters = params.iter().map(|p| short(p)).collect::<Vec<_>>().join(", ");
                let message = format!("an `impl` can't be for `{}[{}]` alone", name.name, p.name);
                let found = Diagnostic::error(message, at)
                    .with_code("impl-type")
                    .with_help(format!("write it for all of them: `{}[{letters}]`", name.name));
                self.report(found);
                return None;
            }
            return Some(name.name.clone());
        }
        let before = self.diagnostics.len();
        let ty = resolve_type_with_registry(&self.registry, &i.ty, false, &mut self.diagnostics);
        if ty.is_error() || self.diagnostics.len() > before {
            return None;
        }
        let is_plain = matches!(i.ty.kind, TypeKind::Named(_) | TypeKind::Qualified { .. });
        let owner = TypeRegistry::owner_name(&ty).filter(|_| is_plain).map(str::to_string);
        if owner.is_none() {
            let found = Diagnostic::error(format!("an `impl` can't be for `{ty}`"), at)
                .with_code("impl-type")
                .with_help("it can be for a struct, an enum, a number, `bool`, `char` or `str`");
            self.report(found);
        }
        owner
    }

    /// The function that the type itself has under this name, if the module of the `impl` can use it.
    pub(super) fn own_function(&self, owner: &str, name: &str, i: &ImplDecl) -> Option<Span> {
        let key = format!("{owner}.{name}");
        let is_private = self.registry.private.contains_key(&format!("{key}()"));
        if is_private && module_of(owner) != i.module {
            return None;
        }
        let ordinary = self.registry.functions.get(&key).map(|sig| sig.places.name);
        ordinary.or_else(|| self.templates.functions.get(&key).map(|t| t.decl.name.span))
    }

    /// Compares the functions of every `impl` with the ones in its trait. For generic types, that needs their
    /// stand-ins: then this runs while generic code is checked by itself.
    pub(super) fn check_impls(&mut self) {
        let before = self.diagnostics.len();
        let mut all = Vec::new();
        for i in self.traits.impls.clone() {
            let (Some(of_trait), Some(owner)) = (i.trait_name(), i.type_name()) else {
                continue;
            };
            let is_generic = self.registry.generic_types.contains_key(owner);
            if is_generic == self.alone {
                let owner = TypeRegistry::owner_name(&type_named(&self.registry, owner)).unwrap_or(owner).to_string();
                all.extend(self.check_impl(i, self.traits.decls[of_trait], &owner));
            }
        }
        // What the trait itself says wrong is reported there.
        self.diagnostics.truncate(before);
        self.diagnostics.extend(all);
    }

    fn check_impl(&mut self, i: &ImplDecl, t: &TraitDecl, owner: &str) -> Vec<Diagnostic> {
        let of_trait = &t.name.name;
        // `declare_fn` has compared every `equals` with the one that `==` needs.
        let known = self.registry.impl_of(owner, of_trait).filter(|_| of_trait != EQUATABLE);
        let Some(def) = known.cloned() else {
            return Vec::new();
        };
        let mut all = Vec::new();
        let mut wrong = Vec::new();
        let mut of_the_trait = Vec::new();
        for f in &t.functions {
            let name = &f.name.name;
            let Some(stored) = def.functions.get(name) else {
                continue;
            };
            let is_own = stored == name;
            let own = self.own_function(owner, name, i);
            let fits = own.and_then(|_| self.compare(f, of_trait, owner, name, i));
            let written = i.functions.iter().find(|of| of.name.name == *stored);
            // An `impl` in the module of the trait has its functions under the same name.
            if *stored == name_in_trait(of_trait, name) && f.has_body() && written.is_none() {
                continue;
            }
            if is_own {
                if let (Some(own), Some(Some(other))) = (own, fits) {
                    if f.has_body() {
                        of_the_trait.push(name.clone());
                        continue;
                    }
                    let here = format!("write `{} {{ ... }}` for the trait in this `impl`", signature_text(f));
                    let help = other.help.map_or(here.clone(), |help| format!("{help}; or {here}"));
                    let message =
                        format!("`{owner}` has a function `{name}`, but it doesn't fit the trait `{of_trait}`");
                    let found = Diagnostic::error(message, i.head())
                        .with_code("impl-signature")
                        .with_label(if other.at == Span::default() { own } else { other.at }, other.message)
                        .with_label(other.in_trait, "the trait says this")
                        .with_help(help);
                    all.push(found);
                    wrong.push(name.clone());
                }
                continue;
            }
            let at = written.map_or(i.head(), |f| f.name.span);
            if let (Some(own), Some(None)) = (own, fits) {
                let message = format!("`{owner}` already has a function `{name}` that fits the trait `{of_trait}`");
                let found = Diagnostic::error(message, at)
                    .with_code("duplicate-declaration")
                    .with_label(own, "defined here")
                    .with_help("remove one of the two: the trait uses the function of the type if there is no other");
                all.push(found);
                continue;
            }
            if let Some(Some(other)) = self.compare(f, of_trait, owner, stored, i) {
                let message = format!("`{name}` doesn't fit the trait `{of_trait}`: {}", other.message);
                let found = Diagnostic::error(message, if other.at == Span::default() { at } else { other.at })
                    .with_code("impl-signature")
                    .with_label(other.in_trait, "the trait says this")
                    .with_some_help(other.help);
                all.push(found);
                wrong.push(name.clone());
            }
        }
        if !(wrong.is_empty() && of_the_trait.is_empty())
            && let Some(all) = self.registry.impls.get_mut(owner).map(Arc::make_mut)
        {
            // The type has another function with this name, so the trait uses the one with a body.
            let stored = of_the_trait.iter().map(|name| (name.clone(), name_in_trait(of_trait, name)));
            all.store_under(of_trait, stored);
            if let Some(def) = all.of_mut(of_trait) {
                def.wrong.extend(wrong);
            }
        }
        all
    }

    /// Compares the function `stored` of a type with `f` of a trait. None if one of the two has a mistake that is
    /// reported already, and `Some(None)` if it fits.
    fn compare(
        &mut self,
        f: &FnDecl,
        of_trait: &str,
        owner: &str,
        stored: &str,
        i: &ImplDecl,
    ) -> Option<Option<Difference>> {
        let key_of_template = format!("{owner}.{stored}");
        let mut owner = owner.to_string();
        if self.alone {
            // The version with the stand-ins of the type itself, or with those of the `impl`.
            let own = self.templates.types.get(owner.as_str()).map(|item| type_params_of(item));
            let params = if stored.contains(IN_MODULE) { &i.type_params } else { own? };
            let types: Vec<Type> = params.iter().map(|p| Type::Struct(p.name.clone())).collect();
            owner = version_name(&owner, &types);
        }
        let of_self = type_named(&self.registry, &owner);
        let mut wanted = f.with_self_type(&type_to_expr(&of_self, Span::default()).kind);
        let own = self.templates.functions.get(&key_of_template).filter(|t| !t.decl.type_params.is_empty()).copied();
        let mut added = Vec::new();
        let outer = std::mem::replace(&mut self.impossible, Impossible::LeaveOut);
        let sig = match own {
            None if !f.type_params.is_empty() => {
                let sig = self.registry.functions.get(&format!("{owner}.{stored}"));
                sig.map(|sig| Err(other_type_params(f, sig.places.name, 0)))
            }
            None => self.registry.functions.get(&format!("{owner}.{stored}")).cloned().map(Ok),
            Some(own) if own.decl.type_params.len() != f.type_params.len() => {
                Some(Err(other_type_params(f, own.decl.name.span, own.decl.type_params.len())))
            }
            Some(own) => {
                // Both get the same names for their type parameters, which nobody can write.
                let names: Vec<Ident> =
                    f.type_params.iter().map(|p| Ident::new(format!("{} of the trait", p.name), p.span)).collect();
                added = self.add_stand_ins(names.iter());
                let mut decl = own.decl.with_self_type(&TypeKind::Named(owner.clone()));
                rename_type_params(&mut wanted, &names);
                rename_type_params(&mut decl, &names);
                let mut sig = self.signature_of(&decl, format!("{owner}.{stored}"));
                self.resolve_from_in(&decl, &mut sig);
                Some(
                    self.other_limit(&key_of_template, own, &format!("{of_trait}.{}", f.name.name), f)
                        .map_or(Ok(sig), Err),
                )
            }
        };
        let mut wanted = self.signature_of(&wanted, format!("{of_trait}.{}", f.name.name));
        self.resolve_from_in(f, &mut wanted);
        self.settle_self(f, &of_self, &mut wanted);
        self.impossible = outer;
        added.iter().for_each(|name| self.registry.remove_stand_in(name));
        let sig = match sig? {
            Ok(sig) => sig,
            Err(other) => return Some(Some(other)),
        };
        if has_mistake(&sig) || has_mistake(&wanted) {
            return None;
        }
        let key = format!("{owner}.{stored}");
        let is_known = [&key, &wanted.name].iter().all(|name| !self.traits.wrong_from.contains(*name));
        Some(self.difference(&wanted, &sig, is_known))
    }

    /// A limit of a function in an `impl` that the trait doesn't have. Whoever calls it through the trait can't know it.
    fn other_limit(&self, key: &str, own: Template, key_in_trait: &str, f: &FnDecl) -> Option<Difference> {
        let of_trait = |param: usize, limit: &Limit| limit.param == param + 1;
        let known = self.registry.limits_in(key_in_trait);
        for limit in self.registry.limits_in(key) {
            let Some(param) = limit.param.checked_sub(own.owner_params.len()) else { continue };
            let Some(name) = &limit.of_trait else { continue };
            if !known.iter().any(|k| of_trait(param, k) && k.of_trait.as_ref() == Some(name)) {
                let message = format!("`{}` needs the trait `{name}`, but the trait doesn't say that", limit.name);
                let in_trait = f.type_params[param].span;
                return Some(Difference { message, at: limit.at, in_trait, help: None });
            }
        }
        None
    }

    /// `is_known` is false if a mistake after a `from` hides what the results borrow from.
    fn difference(&self, wanted: &FnSig, sig: &FnSig, is_known: bool) -> Option<Difference> {
        let differ = |message: String, at: Span, in_trait: Span| Some(Difference { message, at, in_trait, help: None });
        let whole = |sig: &FnSig| sig.places.name;
        let of_self = |sig: &FnSig| sig.params[0].2;
        match (wanted.has_self, sig.has_self) {
            (true, false) => {
                let message = format!("it has no `self`, but the trait says `{}`", form_of_self(wanted));
                return differ(message, whole(sig), of_self(wanted));
            }
            (false, true) => {
                let message = format!("it takes `{}`, but the trait has no `self` there", form_of_self(sig));
                return differ(message, of_self(sig), whole(wanted));
            }
            (true, true) if form_of_self(wanted) != form_of_self(sig) => {
                let (this, that) = (form_of_self(sig), form_of_self(wanted));
                return differ(
                    format!("it takes `{this}`, but the trait says `{that}`"),
                    of_self(sig),
                    of_self(wanted),
                );
            }
            _ => {}
        }
        let skip = usize::from(sig.has_self);
        if sig.params.len() != wanted.params.len() {
            let (has, wants) = (sig.params.len() - skip, wanted.params.len() - skip);
            let message = format!("it takes {}, but the trait says {wants}", count(has, "argument"));
            return differ(message, whole(sig), whole(wanted));
        }
        for ((name, ty, at), (_, other, in_trait)) in sig.params.iter().zip(&wanted.params).skip(skip) {
            if ty != other {
                return differ(format!("`{name}` is `{ty}`, but the trait says `{other}`"), *at, *in_trait);
            }
        }
        let or_name = |place: Span, sig: &FnSig| if place == Span::default() { whole(sig) } else { place };
        let result = |sig: &FnSig| or_name(sig.places.result, sig);
        if sig.return_type != wanted.return_type {
            let gives = |ty: &Type| {
                if *ty == Type::Void { "nothing".to_string() } else { format!("`{ty}`") }
            };
            let (this, that) = (gives(&sig.return_type), gives(&wanted.return_type));
            return differ(format!("it gives {this}, but the trait says {that}"), result(sig), result(wanted));
        }
        let error = |sig: &FnSig| or_name(sig.places.error, sig);
        if sig.error_type != wanted.error_type {
            let message = match (&sig.error_type, &wanted.error_type) {
                (None, Some(that)) => format!("it can't fail, but the trait says `fails {that}`"),
                (Some(this), Some(that)) => format!("it fails with `{this}`, but the trait says `{that}`"),
                (Some(_), None) => "it can fail, but the trait doesn't say that".to_string(),
                (None, None) => unreachable!("they are the same"),
            };
            return differ(message, error(sig), error(wanted));
        }
        for what in sig.gives().filter(|_| is_known) {
            let Some(source) = self.registry.gives_more(wanted, sig, what) else {
                continue;
            };
            let from = sig.source_name(source.param, &source.fields);
            let (message, at) = match what {
                Gives::Result => (format!("its result can point into `{from}`"), result(sig)),
                Gives::Error => (format!("its error can point into `{from}`"), error(sig)),
                Gives::Stored(param) => {
                    let (name, _, at) = &sig.params[param];
                    (format!("it can store `{from}` in `{name}`"), *at)
                }
            };
            let in_trait = match what {
                Gives::Result => result(wanted),
                Gives::Error => error(wanted),
                Gives::Stored(param) => wanted.params[param].2,
            };
            return differ(format!("{message}, but the trait doesn't say that"), at, in_trait);
        }
        // A call can name its arguments, and it uses the names of the trait.
        let names = |sig: &FnSig| -> Vec<String> { sig.params[skip..].iter().map(|(name, ..)| name.clone()).collect() };
        let (this, that) = (names(sig), names(wanted));
        let i = this.iter().zip(&that).position(|(this, that)| !is_name_of(that, this))?;
        let help = match that.iter().any(|that| is_name_of(that, &this[i])) {
            true => format!("the trait has them in this order: `{}`", that.join(", ")),
            false if that[i] == format!("_{}", this[i]) => {
                format!("call it `{0}` in the trait too, or `_{0}` here", this[i])
            }
            false if that[i].starts_with('_') => format!("call it `{}`", that[i]),
            false => format!("call it `{0}`, or `_{0}` if nothing uses it", that[i]),
        };
        let message = format!("the trait calls this parameter `{}`", that[i]);
        let (at, in_trait) = (sig.params[skip + i].2, wanted.params[skip + i].2);
        Some(Difference { message, at, in_trait, help: Some(help) })
    }
}

/// True if an argument with this name in a call is for the parameter `param`. A parameter that nothing uses is called
/// `_by`, and a call still says `by: 3`.
pub(crate) fn is_name_of(name: &str, param: &str) -> bool {
    param == name || param.strip_prefix('_') == Some(name)
}

/// `fn area(&self) -> float`, as it is written in a trait.
fn signature_text(f: &FnDecl) -> String {
    f.signature_text()
}

/// The function that a call means because of a trait, or because it has another name now.
pub(super) struct ByTrait {
    /// The name that it is stored under, at the place where it is written.
    pub(super) name: Ident,
    /// The trait, if a type parameter has it because of a limit. Every version of the code uses the same one.
    pub(super) of_limit: Option<String>,
}

/// None if a function is one of the type itself, or if there is none. An error without a message is about an `impl`
/// with a mistake, which is reported there.
type Lookup = Result<Option<ByTrait>, Option<Box<Diagnostic>>>;

impl<'a> FnChecker<'a> {
    /// The function behind `value.name()`, if the type of the value has it because of an `impl`.
    pub(super) fn method_by_trait(&self, ty: &Type, name: &Ident) -> Lookup {
        if self.registry.impls.is_empty() && name_now(&name.name).is_none() {
            return Ok(None);
        }
        let Some(owner) = TypeRegistry::owner_name(ty) else {
            return Ok(None);
        };
        if let Some(found) = self.of_limit(owner, name) {
            return found;
        }
        // A struct or an enum can have its own `string`, and it can have one from a trait.
        let is_own = name.name == STRING && TypeRegistry::named(ty).is_some();
        if !is_own && built_in_methods(ty).any(|method| method == name.name) {
            // The methods of a letter came after the traits. With one of its own, a program still does the same as before.
            let gives_way = LetterOp::is_for(ty.behind_pointers()) && LetterOp::method(&name.name).is_some();
            let is_usable = |i: &ImplDef| self.registry.traits.get(&i.of_trait).is_some_and(|t| t.is_seen_at(name.span));
            let known = self.registry.impls.get(owner).filter(|_| gives_way);
            if !known.is_some_and(|all| all.with_function(&name.name).any(is_usable)) {
                return Ok(None);
            }
        }
        self.of_impls(owner, name)
    }

    /// The new name of a function in a type of the library, if `old` is the one from before. The caller puts it into the
    /// program, so both names are the same function from there on.
    pub(super) fn by_old_name(&self, owner: &str, old: &str) -> Option<&'static str> {
        let now = name_now(old)?;
        let has = |name: &str| {
            self.registry.functions.contains_key(&format!("{owner}.{name}")) || self.method_template(owner, name).is_some()
        };
        let is_renamed = self.registry.declared_name(owner).starts_with("std/") && has(now) && !has(old);
        is_renamed.then_some(now)
    }

    /// The function that a limit has decided on, if this is a version of generic code. None if it has not.
    fn of_limit(&self, owner: &str, name: &Ident) -> Option<Lookup> {
        let of_trait = self.registry.by_limit.get(&name.span)?;
        let Some(stored) = self.registry.function_of_trait(owner, of_trait, &name.name) else {
            // `T: Equatable` and `T: Debug` also take a type without an `impl`. Then no other trait is meant.
            return matches!(of_trait.as_str(), EQUATABLE | DEBUG).then_some(Ok(None));
        };
        if self.registry.is_wrong_impl(owner, of_trait, &name.name) {
            return Some(Err(None));
        }
        Some(Ok(Some(ByTrait { name: Ident::new(stored, name.span), of_limit: None })))
    }

    /// True if `owner.name` is something that the language gives the built-in type `owner`.
    pub(super) fn is_of_language(&self, owner: &str, name: &Ident) -> bool {
        !self.registry.by_limit.contains_key(&name.span) && is_built_in_member(owner, &name.name)
    }

    /// The same for `Type.name`, where `owner` is the full name of the type. `Shape.Circle(3.0)` is the variant, also if
    /// a trait has a function with that name.
    pub(super) fn by_trait(&self, owner: &str, name: &Ident) -> Lookup {
        if let Some(found) = self.of_limit(owner, name) {
            return found;
        }
        if self.is_variant(owner, &name.name) {
            return Ok(None);
        }
        self.of_impls(owner, name)
    }

    /// The function behind `AppError.from(error)` if the type has several. The argument says which one it is.
    pub(super) fn which_from(&mut self, owner: &str, name: &Ident, args: &'a [CallArg]) -> Option<Option<ByTrait>> {
        let ([arg], FROM_FN) = (args, name.name.as_str()) else { return None };
        let known = self.registry.impls.get(self.registry.declared_name(owner))?;
        // With only one, there is nothing to decide.
        known.with_function(FROM_FN).filter(|i| i.of_trait.starts_with(FROM)).nth(1)?;
        let (ty, _) = self.type_of(&arg.value);
        let to = Type::Struct(owner.to_string());
        let Conversion::From { function, of_trait, .. } = self.registry.conversion(&ty, &to)? else { return None };
        let of_limit = self.registry.stand_ins.contains(owner).then_some(of_trait);
        Some(Some(ByTrait { name: Ident::new(function, name.span), of_limit }))
    }

    fn is_variant(&self, owner: &str, name: &str) -> bool {
        let def = self.registry.enums.get(owner);
        def.is_some_and(|def| def.variants.iter().any(|variant| variant.name == name))
    }

    /// The error for `value.create()`, where the function doesn't take `self`. If a trait asks for it, `Type.create` can
    /// be something else.
    pub(super) fn not_on_a_value(&self, name: &str, owner: &str, at: Span) -> Diagnostic {
        let mut found = takes_no_self(name, owner, at);
        let written = crate::names::without_impl(name);
        if self.is_variant(owner, written) || is_built_in_member(owner, written) {
            found.help = None;
        }
        found
    }

    fn of_impls(&self, owner: &str, name: &Ident) -> Lookup {
        if let Some(now) = self.by_old_name(owner, &name.name) {
            return Ok(Some(ByTrait { name: Ident::new(now, name.span), of_limit: None }));
        }
        let registry = self.registry;
        let is_own = registry.functions.contains_key(&format!("{owner}.{}", name.name))
            || self.method_template(owner, &name.name).is_some();
        if is_own && !registry.is_private(&self.fn_name, owner, &name.name, true) {
            return Ok(None);
        }
        let is_param = registry.stand_ins.contains(owner);
        let known = registry.impls.get(registry.declared_name(owner)).into_iter();
        let with_it: Vec<(&ImplDef, &TraitDef, &String)> = known
            .flat_map(|all| all.with_function(&name.name))
            .filter(|i| !is_param || self.is_limited_to(owner, &i.of_trait))
            .filter_map(|i| Some((i, registry.traits.get(&i.of_trait)?, i.functions.get(&name.name)?)))
            .collect();
        let is_seen = |t: &TraitDef| is_param || t.is_seen_at(name.span);
        let lacks = |i: &ImplDef| matches!(registry.fits_impl(owner, i, self.limits), HasTrait::No { .. });
        let seen = with_it.iter().filter(|(_, t, _)| is_seen(t));
        let (lacking, seen): (Vec<_>, Vec<&(&ImplDef, &TraitDef, &String)>) = seen.partition(|(i, ..)| lacks(i));
        match seen.as_slice() {
            [(i, ..)] if i.wrong.contains(&name.name) => Err(None),
            [(i, ..)] if is_param && i.of_trait == CODABLE => {
                let message = format!("`{}` can't be called on a `{owner}`", name.name);
                let note = "a type also has `Codable` without an `impl`, and then it has no such function";
                let found = Diagnostic::error(message, name.span).with_code("codable-without-impl").with_note(note);
                Err(Some(Box::new(found)))
            }
            [(i, _, stored)] => {
                let of_limit = is_param.then(|| i.of_trait.clone());
                Ok(Some(ByTrait { name: Ident::new(stored.as_str(), name.span), of_limit }))
            }
            [first, second, ..] => {
                let place = |(_, t, _): &(&ImplDef, &TraitDef, &String)| {
                    t.functions
                        .iter()
                        .find(|f| f.name.name == name.name)
                        .map_or((Span::default(), None), |f| (f.name.span, f.has_self.then_some(f.sign)))
                };
                let message = format!("two traits give `{owner}` a function `{}`", name.name);
                let ((one, sign), (other, _)) = (place(first), place(second));
                let mut found = Diagnostic::error(message, name.span).with_code("ambiguous-method");
                found = found.with_label(one, format!("one is from `{}`", first.0.of_trait));
                found = found.with_label(other, format!("one is from `{}`", second.0.of_trait));
                let help = sign
                    .map(|sign| format!("say which one: `{}.{}({sign}value)`", short(&first.0.of_trait), name.name));
                Err(Some(Box::new(found.with_some_help(help))))
            }
            [] if !lacking.is_empty() && !is_own => {
                // `Pair[int]` has it only if `int` has the trait too.
                let is_enum = registry.enums.contains_key(owner);
                let ty = if is_enum { Type::Enum(owner.to_string()) } else { Type::Struct(owner.to_string()) };
                Err(lacks_trait(registry, &ty, &lacking[0].0.of_trait, self.limits, name.span).map(Box::new))
            }
            [] => {
                // The private function of the type is the better thing to report.
                let public = with_it.iter().find(|(_, t, _)| t.is_pub).filter(|_| !is_own);
                let Some((i, t, _)) = public else { return Ok(None) };
                let of_trait = short(&i.of_trait);
                let message = format!(
                    "`{}` is a function of the trait `{of_trait}`, which isn't imported in this file",
                    name.name
                );
                let module = module_of(&i.of_trait);
                let help = (!module.is_empty()).then(|| format!("add `import {of_trait} from \"{module}\"`"));
                let found = Diagnostic::error(message, name.span)
                    .with_code("trait-not-imported")
                    .with_label(t.span, "the trait is defined here");
                Err(Some(Box::new(found.with_some_help(help))))
            }
        }
    }

    /// The `impl`s for a type, or the limits of a type parameter in this function.
    pub(super) fn impls_of(&self, owner: &str) -> impl Iterator<Item = &'a ImplDef> {
        let registry = self.registry;
        let is_param = registry.stand_ins.contains(owner);
        let limits: HashSet<&str> =
            self.limits.iter().filter(|l| l.name == owner).filter_map(|l| l.of_trait.as_deref()).collect();
        let all = registry.impls.get(registry.declared_name(owner)).into_iter().flat_map(|all| all.iter());
        all.filter(move |i| !is_param || limits.contains(i.of_trait.as_str()))
    }

    /// True if the type parameter `name` has this trait as a limit in the function that is checked.
    fn is_limited_to(&self, name: &str, of_trait: &str) -> bool {
        self.limits.iter().any(|limit| limit.of_trait.as_deref() == Some(of_trait) && limit.name == name)
    }

    /// The functions that a type has because of the traits that can be used at `at`, each with the place in the trait.
    pub(super) fn functions_by_traits(&self, owner: &str, on_value: bool, at: Span) -> Vec<(&str, Span)> {
        let is_param = self.registry.stand_ins.contains(owner);
        let traits = self.impls_of(owner).filter_map(|i| self.registry.traits.get(&i.of_trait));
        let traits = traits.filter(|t| is_param || t.is_seen_at(at));
        let functions = traits.flat_map(|t| &t.functions).filter(|f| f.has_self == on_value);
        functions.map(|f| (f.name.name.as_str(), f.name.span)).collect()
    }

    /// Checks `Shape.area(&circle)`. The type of the first argument says which `impl` it is.
    pub(super) fn check_trait_call(
        &mut self,
        (object, of_trait): (&Expr, &str),
        member: &Ident,
        has_types: bool,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let name = &member.name;
        let Some(f) = self.function_of_values(of_trait, member) else {
            self.check_args(args);
            return ExprInfo::error();
        };
        if has_types {
            self.report(Diagnostic::error(not_generic(name), member.span).with_code("not-generic"));
            self.check_args(args);
            return ExprInfo::error();
        }
        let Some(first) = args.first() else {
            let help = format!("write the value first: `{}.{name}({}value)`", short(of_trait), f.sign);
            let found = Diagnostic::error(format!("`{of_trait}.{name}` needs a value"), span)
                .with_code("argument-count")
                .with_help(help);
            self.report(found);
            return ExprInfo::error();
        };
        let (ty, _) = self.type_of(&first.value);
        if self.has_string_of_language(of_trait, &ty) {
            self.findings.shown.insert(span);
            self.use_strings(&ty, span);
            // A `&str` is a pointer to a `str` here, and a value of its own behind another pointer.
            let value = if ty == Type::StrView { &Type::Str } else { ty.behind_pointers() };
            return self.check_user_fn_call(&FnSig::string_of(value), None, args, span);
        }
        if self.compares_by_language(of_trait, &ty) {
            return self.check_two_equal(value_behind(&ty), None, args, span);
        }
        let Some((owner, stored)) = self.owner_with_trait(&ty, of_trait, name, first.span) else {
            self.check_args(args);
            return ExprInfo::error();
        };
        self.findings.names.insert(object.span, owner.clone());
        self.findings.names.insert(member.span, stored.clone());
        let sig = match self.method_template(&owner, &stored) {
            Some(template) => {
                let name = Ident::new(stored, member.span);
                self.function_version(&template, Some(&owner), None, false, args, expected, &name, span)
            }
            None => self.registry.functions.get(&format!("{owner}.{stored}")).cloned(),
        };
        match sig {
            Some(sig) => self.check_user_fn_call(&sig, None, args, span),
            None => ExprInfo::error(),
        }
    }

    /// Checks `Shape.area` as a value. The function type that is expected says which `impl` it is.
    pub(super) fn check_trait_value(
        &mut self,
        (object, of_trait): (&Expr, &str),
        member: &Ident,
        expected: Option<&Type>,
    ) -> ExprInfo {
        let name = &member.name;
        let Some(f) = self.function_of_values(of_trait, member) else {
            return ExprInfo::error();
        };
        let mut wanted = expected;
        while let Some(Type::Optional(inner)) = wanted {
            wanted = Some(inner);
        }
        let first = match wanted {
            Some(Type::Fn(wanted)) => wanted.params.first(),
            _ => None,
        };
        let Some(first) = first.filter(|ty| !matches!(ty.behind_pointers(), Type::Unknown)) else {
            let message = format!("cannot tell which `{name}` this is, because each type with the trait has its own");
            let help = format!("give it a type with the value first: `let f: fn({}...) = {of_trait}.{name}`", f.sign);
            self.report(Diagnostic::error(message, member.span).with_code("cannot-infer").with_help(help));
            return ExprInfo::error();
        };
        let by_language = match () {
            _ if self.has_string_of_language(of_trait, first) => Some("write a function that gives `f\"{x}\"` and use that one"),
            _ if self.compares_by_language(of_trait, first) => Some("write a function that gives `*a == *b` and use that one"),
            _ => None,
        };
        if let Some(help) = by_language {
            let message = format!("`{}` has no function of its own for this", first.behind_pointers());
            self.report(Diagnostic::error(message, member.span).with_code("no-such-member").with_help(help));
            return ExprInfo::error();
        }
        let Some((owner, stored)) = self.owner_with_trait(first, of_trait, name, member.span) else {
            return ExprInfo::error();
        };
        self.findings.names.insert(object.span, owner.clone());
        self.findings.names.insert(member.span, stored.clone());
        let stored = Ident::new(stored, member.span);
        let whole = Span::new(object.span.start, member.span.end);
        self.check_member_value(&owner, &stored, None, expected, whole).unwrap_or_else(ExprInfo::error)
    }

    /// True if the trait is `Debug` and the type has it without an `impl`.
    fn has_string_of_language(&self, of_trait: &str, ty: &Type) -> bool {
        let value = ty.behind_pointers();
        let has_impl =
            || TypeRegistry::owner_name(value).is_some_and(|owner| self.registry.impl_of(owner, DEBUG).is_some());
        of_trait == DEBUG && self.registry.has_trait(value, DEBUG, self.limits) == HasTrait::Yes && !has_impl()
    }

    /// Checks `value.string()` for a type that has no such function itself. It means the same as `f"{value}"`. None if
    /// the type has one.
    pub(super) fn check_string(
        &mut self,
        object: &Expr,
        recv: &ExprInfo,
        args: &'a [CallArg],
        span: Span,
        name: &Ident,
    ) -> Option<ExprInfo> {
        let registry = self.registry;
        let owner = TypeRegistry::named(&recv.ty);
        // Only the actual type tells what this is for a `T` without a limit.
        if recv.ty.points_at_optional()
            || matches!(recv.ty, Type::Optional(_))
            || owner.is_some_and(|o| self.is_open_param(o))
        {
            return None;
        }
        let is_limited = owner.is_some_and(|owner| registry.stand_ins.contains(owner));
        let by_limit = registry.by_limit.get(&name.span).is_some_and(|of_trait| of_trait == DEBUG);
        let has_own = owner.is_some_and(|owner| self.method_template(owner, STRING).is_some())
            || registry.method(&recv.ty, STRING).is_some();
        if has_own && !by_limit {
            return None;
        }
        if let Some(owner) = owner.filter(|_| is_limited) {
            // Then this is the one of `Debug` in every version.
            self.findings.by_limit.insert(name.span, (owner.to_string(), DEBUG.to_string()));
        }
        if !args.is_empty() {
            self.mistake("argument-form", "`.string()` takes no arguments", span);
            self.check_args(args);
        }
        if let Some(place) = &recv.place {
            self.check_place_not_locked(place, false, "use", object.span);
        }
        if let Some(owner) = TypeRegistry::owner_name(&recv.ty) {
            self.note_use(owner, name, Used::Text);
        }
        self.findings.shown.insert(span);
        self.use_strings(&recv.ty, span);
        Some(ExprInfo::primitive(Type::Str))
    }

    /// True if the trait is `Equatable`, and what a `ty` points at has it without an `equals`: `==` compares every field, or
    /// what two pointers lead to.
    fn compares_by_language(&self, of_trait: &str, ty: &Type) -> bool {
        let value = value_behind(ty);
        let has_own = matches!(value, Type::Struct(name) | Type::Enum(name)
            if self.registry.has_equals(name) || self.registry.stand_ins.contains(name));
        of_trait == EQUATABLE
            && !has_own
            && self.registry.has_trait(value, EQUATABLE, self.limits) == HasTrait::Yes
    }

    /// The mistake in using the function `name` of `owner` here, if it is private. In generic code, `T: Equatable` says that
    /// `a.equals(b)` is the same as `a == b`, and for that it doesn't matter who can call the `equals` of the type.
    pub(super) fn private_function(&self, owner: &str, name: &Ident) -> Option<Diagnostic> {
        let by_limit = name.name == EQUALS && self.registry.by_limit.get(&name.span).is_some_and(|of_trait| of_trait == EQUATABLE);
        if by_limit { None } else { self.registry.private_member(&self.fn_name, owner, name, true) }
    }

    /// Checks `a.equals(b)` in a version of generic code for a type without an `equals`. The limit `T: Equatable` has
    /// decided what it means, and here that is `*a == *b`. None for every other call.
    pub(super) fn check_equals_by_limit(
        &mut self,
        object: &Expr,
        recv: &ExprInfo,
        args: &'a [CallArg],
        span: Span,
        name: &Ident,
    ) -> Option<ExprInfo> {
        let of_trait = self.registry.by_limit.get(&name.span).filter(|_| name.name == EQUALS)?;
        // A `T` that is a `&str` looks the same here as a pointer to a `T` that is a `str`. The argument tells which it is.
        let other = args.last().map_or_else(|| recv.ty.clone(), |arg| self.type_of(&arg.value).0);
        if !self.compares_by_language(of_trait, &other) {
            return None;
        }
        if let Some(place) = &recv.place {
            self.check_place_not_locked(place, false, "use", object.span);
        }
        Some(self.check_two_equal(value_behind(&other), Some(&recv.ty), args, span))
    }

    /// Checks the arguments of `a.equals(b)` or `Equatable.equals(a, b)` for two values that `==` compares by itself.
    /// `ty` is their type, and `recv` is what `a` is in a method.
    fn check_two_equal(&mut self, ty: &Type, recv: Option<&Type>, args: &'a [CallArg], span: Span) -> ExprInfo {
        let names = if recv.is_some() { &["other"][..] } else { &["self", "other"] };
        let sig = FnSig::equals_of(ty, names);
        let mut pointers: Vec<usize> = recv.iter().map(|ty| pointers_of(ty)).collect();
        for arg in args {
            let (ty, _) = self.type_of(&arg.value);
            pointers.push(pointers_of(&ty));
        }
        self.use_compared(self.registry.compared(ty), span);
        self.findings.compared.insert(span, pointers);
        self.check_user_fn_call(&sig, None, args, span)
    }

    /// The function `member` of a trait, if it takes `self`. Reports anything else.
    fn function_of_values(&mut self, of_trait: &str, member: &Ident) -> Option<&'a TraitFn> {
        let (def, name) = (&self.registry.traits[of_trait], &member.name);
        let found = match def.functions.iter().find(|f| f.name.name == *name) {
            Some(f) if f.has_self => return Some(f),
            Some(f) => Diagnostic::error(format!("`{name}` does not take `self`"), member.span)
                .with_code("takes-no-self")
                .with_label(f.name.span, "declared here")
                .with_help(format!("write the type that you mean: `Type.{name}(...)`")),
            None => {
                let message = format!("the trait `{of_trait}` has no function `{name}`");
                let found = Diagnostic::error(message, member.span).with_code("no-such-member");
                let known = def.functions.iter().map(|f| (f.name.name.as_str(), f.name.span));
                or_similar(found, name, known, "declared here")
            }
        };
        self.report(found);
        None
    }

    /// The type of the value behind `ty`, and the name that it has the function `name` of a trait under. Reports a
    /// type that doesn't have the trait.
    fn owner_with_trait(&mut self, ty: &Type, of_trait: &str, name: &str, at: Span) -> Option<(String, String)> {
        let registry = self.registry;
        let value = match ty.behind_pointers() {
            Type::StrView => &Type::Str,
            ty => ty,
        };
        if registry.has_trait(value, of_trait, self.limits) != HasTrait::Yes {
            // Without a limit, only the actual type tells, and then there is nothing to report.
            if let Some(found) = lacks_trait(registry, value, of_trait, self.limits, at) {
                self.report(found.with_label(registry.traits[of_trait].span, "the trait is defined here"));
            }
            return None;
        }
        let owner = TypeRegistry::owner_name(value)?;
        // An `equals` that the type has itself counts without an `impl Equatable`.
        let own = || (of_trait == EQUATABLE && registry.has_equals(owner)).then_some(EQUALS);
        let stored = registry.function_of_trait(owner, of_trait, name).or_else(own)?;
        // A mistake in the `impl` is reported there.
        (!registry.is_wrong_impl(owner, of_trait, name)).then(|| (owner.to_string(), stored.to_string()))
    }

    /// Notes which function of the type `owner` a use of `name` means: the one that `by_trait` found, or an own one.
    pub(super) fn use_function(&mut self, owner: &str, name: &Ident, by_trait: &Option<ByTrait>) {
        let stored = by_trait.as_ref().map_or(&name.name, |found| &found.name.name);
        self.note_use(owner, name, Used::Function(stored));
        if let Some(found) = by_trait {
            self.use_by_trait(owner, found);
        }
    }

    /// Notes that the name at this place means a function of an `impl`.
    fn use_by_trait(&mut self, owner: &str, found: &ByTrait) {
        self.findings.names.insert(found.name.span, found.name.name.clone());
        if let Some(of_trait) = &found.of_limit {
            self.findings.by_limit.insert(found.name.span, (owner.to_string(), of_trait.clone()));
        }
    }
}

/// The error for an `impl Equatable` or `impl Hashable` that can't be the rule of the type for `==` or for keys.
fn wrong_rule(of_trait: &str, owner: &str, i: &ImplDecl) -> Option<Diagnostic> {
    let (says, what) = match of_trait {
        EQUATABLE => ("when two of its values are equal", "rule for `==`"),
        HASHABLE => ("what counts when it is a key", "rule for keys"),
        _ => return None,
    };
    if is_builtin_type(owner) {
        let has = if of_trait == HASHABLE && FloatType::from_name(owner).is_some() { "can't have" } else { "already has" };
        let found = Diagnostic::error(format!("`{owner}` {has} the trait `{}`", short(of_trait)), i.head())
            .with_code("built-in-impl")
            .with_help(format!("only a struct or an enum can say itself {says}"));
        return Some(found);
    }
    (module_of(owner) != i.module).then(|| {
        Diagnostic::error(format!("`impl {of_trait} for {owner}` has to be in the module of `{owner}`"), i.head())
            .with_code("impl-elsewhere")
            .with_note(format!("otherwise two modules could each give one type another {what}"))
            .with_help(format!("write it next to the type `{}`", short(owner)))
    })
}

/// The type of the value that an argument for `&Self` points at. A `&str` is a pointer to a `str` here, and behind a `&&User`
/// is another pointer.
fn value_behind(ty: &Type) -> &Type {
    match ty {
        Type::StrView => &Type::Str,
        Type::Ref { inner, .. } => inner,
        ty => ty,
    }
}

/// How many pointers are in front of a value.
fn pointers_of(ty: &Type) -> usize {
    match ty {
        Type::Ref { inner, .. } => 1 + pointers_of(inner),
        _ => 0,
    }
}

/// Every pair of a generic type and its type parameters that generic functions belong to.
pub(super) fn owners_of<'p>(functions: &[(&String, &Template<'p>)]) -> Vec<(String, &'p [Ident])> {
    let owners = functions.iter().filter(|(name, _)| name.contains(IN_MODULE));
    owners.filter_map(|(_, t)| Some((t.decl.owner.clone()?, t.owner_params))).collect()
}
