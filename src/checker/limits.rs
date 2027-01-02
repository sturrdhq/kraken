//! Limits of type parameters: the `Shape` in `fn total[T: Shape](shapes: &[T])`.
//!
//! They count in two places. A call, and a type such as `Sorted[int]`, can only use types that have the trait. And
//! while a generic function is checked by itself, the stand-in for `T` has the functions of the trait and nothing
//! else, so a mistake in the function is found without any call.
//!
//! That check also finds out which trait each call in the function means. The versions for the actual types use the
//! same one, so another function `area` of a type never takes its place.

use super::generics::{Need, Origin, Template, TemplateOrigin, is_about, is_certain};
use super::json::{self, Problem};
use super::own_names::LimitedBody;
use super::traits::LIMIT_HELP;
use super::*;
use crate::names::{is_std, name_in_trait, owner_of_impl, without_impl};
use crate::types::{EQUATABLE, HASHABLE, HasTrait, ImplDef, Limit};
use std::sync::Arc;

/// The codes of mistakes that say nothing about the limits, although the message has a `T` in it: every type can be
/// shown, and its size doesn't come from a trait.
const NOT_ABOUT_LIMITS: &[&str] = &["cannot-format", "type-size"];

/// The mistakes where something is still used after the data it points into.
const TOO_SHORT: &[&str] = &[
    "block-borrows-local",
    "borrow-conflict",
    "borrow-out-of-lock",
    "fail-borrows-local",
    "return-local-borrow",
    "short-lived-store",
    "try-borrows-local",
];

/// The mistakes about what a value points into. A function without limits is checked for these with each type that it is
/// really used with, because a type that holds no borrow has none of them.
const ABOUT_BORROWS: &[&str] = &[
    "block-borrows-local",
    "borrow-conflict",
    "closing-order",
    "fail-borrows-local",
    "from-cannot-hold",
    "from-not-mutable",
    "from-own-borrow",
    "loop-item-change",
    "missing-param-from",
    "missing-result-from",
    "points-into-moved",
    "receiver-borrow",
    "return-local-borrow",
    "self-borrow",
    "short-lived-store",
    "try-borrows-local",
];

/// The mistakes that a type which can be copied doesn't have.
const ABOUT_COPIES: &[&str] =
    &["move-out-of-container", "move-through-pointer", "use-after-conditional-move", "use-after-move"];

/// How deep the types of a version can be nested if it is still checked with the limits of the functions that lead to it.
const MAX_NESTING_WITHIN: usize = 8;
/// The same for a function that calls itself with a longer type each time. Another function can start at it, so its first
/// versions are always checked. Whether a mistake in a later one is found can depend on the order of the functions. That
/// is no danger: at the latest, it is found when somebody calls the function with an actual type.
const MAX_NESTING_ENDLESS: usize = 3;
/// How many versions are checked with the same limits, and 16 more for each function. A program only gets there if many
/// functions call each other with longer and longer types. A mistake after that is found when somebody calls it.
const MAX_VERSIONS_WITHIN: usize = 2000;

/// The code for storing a borrow for too long in a type that is only known by its limits.
pub(super) const STORE_BY_LIMIT: &str = "store-by-limit";

/// The mistakes that are certain if every type parameter that they are about has a limit. Without one, `T` could be a
/// type that can be copied, a pointer, or one with another function of that name.
const CERTAIN_WITH_LIMITS: &[&str] = &[
    "always-none",
    "codable-without-impl",
    "no-json",
    "no-value",
    "not-callable",
    "optional-has-no-error",
    "optional-value",
    "receiver-not-mutable",
    "self-by-value",
    "takes-no-self",
    "takes-self",
    "unknown-type-argument",
];

impl<'p> ProgramChecker<'p> {
    /// Notes the limits of all type parameters. All traits are known by now.
    pub(super) fn collect_limits(&mut self, program: &'p Program) {
        for item in &program.items {
            if let Item::Trait(t) = item
                && self.is_known_trait(t)
            {
                self.collect_limits_of_trait(t);
            }
        }
        for item in &program.items {
            let (params, limits) = match item {
                Item::Struct(s) => (&s.type_params[..], &s.type_limits[..]),
                Item::Enum(e) => (&e.type_params[..], &e.type_limits[..]),
                Item::Impl(i) => (&i.type_params[..], &i.type_limits[..]),
                Item::Fn(_) => (&[][..], &[][..]),
                Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) => continue,
            };
            let of_type = self.limits_of(params, limits, 0);
            for f in item.functions() {
                let mut own = self.limits_of(&f.type_params, &f.type_limits, params.len());
                if let Item::Impl(i) = item {
                    self.add_limits_of_trait(i, f, &mut own);
                }
                let all: Vec<Limit> = of_type.iter().cloned().chain(own).collect();
                if !all.is_empty() {
                    self.registry.limits.insert(f.key(), all);
                }
            }
            if let Item::Impl(i) = item {
                self.limit_functions_of_trait(i, &of_type);
            }
            if let Item::Struct(StructDecl { name, .. }) | Item::Enum(EnumDecl { name, .. }) = item
                && !of_type.is_empty()
            {
                self.registry.limits.insert(name.name.clone(), of_type);
            }
        }
    }

    /// Notes the limits of the functions in a trait. The first type parameter is `Self`, which has the trait.
    fn collect_limits_of_trait(&mut self, t: &'p TraitDecl) {
        let of_trait = Some(t.name.name.clone());
        let of_self = Limit { param: 0, name: SELF.to_string(), of_trait, at: t.name.span };
        for f in &t.functions {
            let own = self.limits_of(&f.type_params, &f.type_limits, 1);
            let all = std::iter::once(of_self.clone()).chain(own).collect();
            self.registry.limits.insert(format!("{}.{}", t.name.name, f.name.name), all);
        }
    }

    /// The limits of a function in a trait, for a type that has `of_owner` type parameters itself.
    fn limits_for_type(&self, of_trait: &str, name: &str, of_owner: usize) -> Vec<Limit> {
        let all = self.registry.limits_in(&format!("{of_trait}.{name}")).iter();
        let own = all.filter(|limit| limit.param > 0);
        own.map(|limit| Limit { param: limit.param - 1 + of_owner, ..limit.clone() }).collect()
    }

    /// Adds the limits that the trait of an `impl` has for its function `f` and that `f` doesn't repeat. A call goes by
    /// what the trait says, so they count there and in the body.
    fn add_limits_of_trait(&self, i: &ImplDecl, f: &FnDecl, own: &mut Vec<Limit>) {
        let Some(of_trait) = i.trait_name() else { return };
        let of_type = i.type_params.len();
        for limit in self.limits_for_type(of_trait, without_impl(&f.name.name), of_type) {
            let Some(param) = f.type_params.get(limit.param - of_type) else { continue };
            if !own.iter().any(|o| o.param == limit.param && o.of_trait == limit.of_trait) {
                own.push(Limit { name: param.name.clone(), ..limit });
            }
        }
    }

    /// Notes the limits of the functions with a body that the type of an `impl` can get from the trait.
    fn limit_functions_of_trait(&mut self, i: &ImplDecl, of_type: &[Limit]) {
        let (Some(of_trait), Some(owner)) = (i.trait_name(), owner_of_impl(i)) else { return };
        if !self.registry.traits.contains_key(of_trait) {
            return;
        }
        for f in self.trait_decl(of_trait).functions.iter().filter(|f| f.has_body()) {
            let own = self.limits_for_type(of_trait, &f.name.name, i.type_params.len());
            let all: Vec<Limit> = of_type.iter().cloned().chain(own).collect();
            if !all.is_empty() {
                self.registry.limits.insert(format!("{owner}.{}", name_in_trait(of_trait, &f.name.name)), all);
            }
        }
    }

    fn limits_of(&mut self, params: &[Ident], limits: &'p [(usize, TypeExpr)], before: usize) -> Vec<Limit> {
        let one = |(param, written): &'p (usize, TypeExpr)| {
            let of_trait = self.trait_named(written, "after `:`", LIMIT_HELP);
            let name = params.get(*param)?.name.clone();
            Some(Limit {
                param: before + param,
                name,
                of_trait: of_trait.map(|t| t.name.name.clone()),
                at: written.span,
            })
        };
        limits.iter().filter_map(one).collect()
    }

    /// Gives each stand-in the functions of all traits that a `T` with its name has as a limit somewhere. `by_trait`
    /// only looks at the limits of the function that is checked.
    pub(super) fn give_functions_to_stand_ins(&mut self) {
        let all = self.registry.limits.values().flatten();
        let mut all: Vec<(String, String)> =
            all.filter_map(|limit| Some((limit.name.clone(), limit.of_trait.clone()?))).collect();
        all.sort();
        all.dedup();
        let before = self.diagnostics.len();
        let outer = std::mem::replace(&mut self.impossible, Impossible::LeaveOut);
        for (param, of_trait) in all {
            if !self.registry.stand_ins.contains(&param) {
                continue;
            }
            let t = self.trait_decl(&of_trait);
            let keyed = HashSet::from([param.clone()]);
            self.registry.limit(keyed.clone(), if of_trait == HASHABLE { keyed } else { HashSet::new() });
            let mut def = ImplDef {
                of_trait: of_trait.clone(),
                span: t.name.span,
                functions: HashMap::new(),
                wrong: HashSet::new(),
                limits: Vec::new(),
            };
            for f in &t.functions {
                let name = &f.name.name;
                let stored = name_in_trait(&of_trait, name);
                let key = format!("{param}.{stored}");
                def.functions.insert(name.clone(), stored);
                if !f.type_params.is_empty() {
                    let own = self.limits_for_type(&of_trait, name, 0);
                    self.registry.limits.insert(key.clone(), own);
                    let template = Template { decl: f, owner_params: &[], origin: TemplateOrigin::OfType };
                    self.templates.functions.insert(key, template);
                    continue;
                }
                let of_param = f.with_self_type(&TypeKind::Named(param.clone()));
                let mut sig = self.signature_of(&of_param, key.clone());
                if !self.resolve_from_in(f, &mut sig) || has_mistake(&sig) {
                    def.wrong.insert(name.clone());
                }
                self.settle_self(f, &Type::Struct(param.clone()), &mut sig);
                self.registry.functions.insert(key, sig);
            }
            Arc::make_mut(self.registry.impls.entry(param).or_default()).push(def);
        }
        self.impossible = outer;
        self.registry.limit(HashSet::new(), HashSet::new());
        // Mistakes in a trait are reported there.
        self.diagnostics.truncate(before);
    }

    /// The type parameters with limits in the function `template`. One with a wrong limit isn't there, because nobody
    /// knows what it was meant to have.
    pub(super) fn limited_in(&self, template: &str) -> HashSet<String> {
        let limits = self.registry.limits_in(template);
        let wrong: HashSet<&str> = limits.iter().filter(|l| l.of_trait.is_none()).map(|l| l.name.as_str()).collect();
        limits.iter().filter(|l| !wrong.contains(l.name.as_str())).map(|l| l.name.clone()).collect()
    }

    /// Says that the code of the function `template` is checked next. See `TypeRegistry::limit`.
    pub(super) fn limit_as_in(&mut self, template: &str) {
        let limited = self.limited_in(template);
        let is_hashable = |limit: &&Limit| limit.of_trait.as_deref() == Some(HASHABLE) && limited.contains(&limit.name);
        let keyed = self.registry.limits_in(template).iter().filter(is_hashable).map(|limit| limit.name.clone()).collect();
        self.registry.limit(limited, keyed);
    }

    /// Takes the mistakes after `before` that are certain because of the limits of the function `template`. Without
    /// limits, only the actual types tell whether something is one.
    /// `params` are all of its type parameters.
    pub(super) fn take_certain_by_limits(
        &mut self,
        template: &str,
        params: &HashSet<String>,
        before: usize,
    ) -> Vec<Diagnostic> {
        let limits = self.registry.limits_in(template);
        if limits.is_empty() || self.diagnostics.len() == before {
            return Vec::new();
        }
        let open = params - &*self.registry.limited;
        let is_one_of = |d: &Diagnostic, codes: &[&str]| d.code.is_some_and(|code| codes.contains(&code));
        let mut found = Vec::new();
        for d in &self.diagnostics[before..] {
            let by_limits = is_certain(d, &open) || is_one_of(d, CERTAIN_WITH_LIMITS) && !is_about(d, &open);
            if !by_limits || is_one_of(d, NOT_ABOUT_LIMITS) || is_certain(d, &self.registry.stand_ins) {
                continue;
            }
            let mut d = d.clone();
            let about = limits.iter().filter(|limit| d.message.contains(&format!("`{}`", limit.name)));
            let about: Vec<&Limit> = about.filter(|limit| limit.name == limits[0].name || limits.len() == 1).collect();
            if let (Some("no-such-member"), Some(first)) = (d.code, about.first()) {
                let known: Vec<&str> = about.iter().filter_map(|limit| limit.of_trait.as_deref()).map(short).collect();
                d = d.with_label(first.at, format!("only what {} has can be used here", listed(&known)));
            }
            if d.code == Some("map-key-type")
                && let Some(limit) = limits.iter().find(|limit| d.mentions(&format!("`{}`", limit.name)))
            {
                d.help = Some(one_more(&limit.name, HASHABLE, limits));
            }
            found.push(d);
        }
        found
    }

    /// Takes the mistakes after `before` where something that a call stores in a type with a limit, or that a function
    /// of a trait gives, points into data that is gone too early. The plain stand-in holds no borrow, so only the other
    /// one shows them.
    pub(super) fn take_stored_by_limits(&mut self, before: usize) -> Vec<Diagnostic> {
        let lent = std::mem::take(&mut self.lent_by_limits);
        let is_by_limit = |d: &&Diagnostic| {
            let is_lent = lent.contains(&d.span) || d.labels.iter().any(|label| lent.contains(&label.span));
            let code = d.code.unwrap_or_default();
            code == STORE_BY_LIMIT || TOO_SHORT.contains(&code) && is_lent
        };
        self.diagnostics[before..].iter().filter(is_by_limit).cloned().collect()
    }

    /// A function with limits can call one without: `plus(x)`, where `x` is a `T: Shape`. The limits count in there too,
    /// so `plus` can't use `+` then. That is reported at the call. `all` has the functions with limits, each with the
    /// versions that it calls.
    pub(super) fn check_what_is_called(&mut self, all: Vec<(String, Vec<(Span, String)>)>) {
        // The versions that this writes out are only for this check, so nothing about them is reported.
        let kept = (std::mem::take(&mut self.in_types), std::mem::take(&mut self.in_versions), self.over_limit.take());
        let stand_ins = &self.registry.stand_ins;
        let certain = self.diagnostics.iter().filter(|d| is_certain(d, stand_ins));
        let reported: Vec<Span> = certain.chain(&self.by_limits).map(|d| d.span).collect();
        // By the limits, because each function has the same stand-in for a `T`.
        let mut known: HashMap<String, Known> = HashMap::new();
        for (template, called) in all {
            self.limit_as_in(&template);
            let text = |limit: &Limit| format!("{}: {:?}", limit.name, limit.of_trait);
            let mut limits: Vec<String> = self.registry.limits_in(&template).iter().map(text).collect();
            limits.sort();
            let limits = limits.join(", ");
            let known = known.entry(limits.clone()).or_default();
            for (at, key) in called {
                if self.over_limit.is_some() {
                    break;
                }
                if self.two_names
                    && let Some(t) = self.templates.functions.get(&template)
                {
                    let start = || (limits.clone(), Vec::new());
                    self.led_to.starts.entry(t.decl.name.span).or_insert_with(start).1.push(key.clone());
                }
                self.within = Some(template.clone());
                let found = self.misfit(&key, known, &reported);
                self.within = None;
                if let Some(found) = found {
                    let error = self.beyond_limits(&template, &key, &found, at);
                    self.by_limits.push(error);
                }
            }
        }
        if self.two_names {
            let of_limits = |known: Known| known.bodies.into_iter().map(|(key, body)| (key, body.led_to)).collect();
            self.led_to.bodies = known.into_iter().map(|(limits, known)| (limits, of_limits(known))).collect();
        }
        self.registry.limit(HashSet::new(), HashSet::new());
        (self.in_types, self.in_versions, self.over_limit) = kept;
    }

    /// The first mistake in the version `start`, or in what it calls, that is one because of the limits around it.
    fn misfit(&mut self, start: &str, known: &mut Known, reported: &[Span]) -> Option<Diagnostic> {
        let mut seen = HashSet::new();
        // The versions on the way, and how many of the ones that each calls were looked at.
        let mut path: Vec<(String, usize)> = Vec::new();
        let mut next = Some(start.to_string());
        loop {
            if let Some(key) = next.take()
                && !known.right.contains(&key)
                && !seen.contains(&key)
            {
                if !known.bodies.contains_key(&key) {
                    let template = self.registry.written_from.get(&key).cloned().unwrap_or_default();
                    known.templates.insert(template.clone());
                    let is_too_much = known.bodies.len() > MAX_VERSIONS_WITHIN + 16 * known.templates.len();
                    let body = match known.endless.contains(&template) {
                        _ if is_too_much => Body::default(),
                        true => self.check_within(&key, MAX_NESTING_ENDLESS, reported),
                        false => self.check_within(&key, MAX_NESTING_WITHIN, reported),
                    };
                    let is_same = |(key, _): &&(String, usize)| self.registry.written_from.get(key) == Some(&template);
                    // Once isn't enough: it could go to one deep type and stay there.
                    if body.is_deep && path.iter().filter(is_same).count() > 1 {
                        known.endless.insert(template);
                    }
                    known.bodies.insert(key.clone(), body);
                }
                let has_one = known.bodies[&key].found.is_some().then_some(&key);
                if let Some(wrong) = known.wrong.get(&key).or(has_one).cloned() {
                    let on_the_way = path.into_iter().map(|(key, _)| key).chain([key]);
                    known.wrong.extend(on_the_way.map(|key| (key, wrong.clone())));
                    return known.bodies[&wrong].found.clone();
                }
                seen.insert(key.clone());
                path.push((key, 0));
            }
            let Some((key, looked_at)) = path.last_mut() else { break };
            next = known.bodies[key.as_str()].led_to.called.get(*looked_at).cloned();
            *looked_at += 1;
            if next.is_none() {
                path.pop();
            }
        }
        known.right.extend(seen);
        None
    }

    /// Checks the body of the version `key` with the limits of the function that it is called in.
    fn check_within(&mut self, key: &str, max_nesting: usize, reported: &[Span]) -> Body {
        let Some(template) = self.registry.written_from.get(key) else { return Body::default() };
        let own = self.registry.limits_in(template);
        let Some(v) = self.waiting.remove(key) else { return Body::default() };
        if !v.decl.has_body() {
            // A function of a trait that a limit gives. Each `impl` is checked by itself.
            self.waiting.insert(key.to_string(), v);
            return Body::default();
        }
        let is_open = |param: &str| !own.iter().any(|limit| limit.name == param);
        let limited = |name: &str| self.registry.limited.contains(name);
        let gets_one = v.env.iter().any(|(param, ty)| is_open(param) && self.registry.mentions_one_of(ty, &limited));
        // Nobody has to hear twice that a function has a mistake.
        let code = v.decl.span;
        let is_wrong = reported.iter().any(|at| code.start <= at.start && at.end <= code.end);
        // A function that calls itself with a longer type each time has no end.
        let is_deep = v.env.values().any(|ty| self.registry.nesting(ty) > max_nesting);
        let mut body = Body { is_deep, ..Body::default() };
        if gets_one && !is_wrong && !is_deep {
            let before = self.diagnostics.len();
            self.check_function(&v.decl, &v.env);
            let of_types = |name: &&String| {
                v.env.values().any(|ty| self.registry.mentions_one_of(ty, &|one| one == name.as_str()))
            };
            let open = &*self.registry.stand_ins - &*self.registry.limited;
            let open: HashSet<String> = open.iter().filter(of_types).cloned().collect();
            let found = self.diagnostics.split_off(before).into_iter().filter(|d| {
                let code = d.code.unwrap_or_default();
                let is_one = is_certain(d, &open) || CERTAIN_WITH_LIMITS.contains(&code) && !is_about(d, &open);
                is_one && !NOT_ABOUT_LIMITS.contains(&code) && !ABOUT_BORROWS.contains(&code)
            });
            body.found = found.min_by_key(|d| d.span.start);
            body.led_to.called = std::mem::take(&mut self.called).into_iter().map(|(_, key)| key).collect();
            body.led_to.meant = std::mem::take(&mut self.meant);
        }
        self.waiting.insert(key.to_string(), v);
        body
    }

    /// The error at a call in the function `within`, where the function `key` does something in `found` that the limits
    /// don't allow.
    fn beyond_limits(&self, within: &str, key: &str, found: &Diagnostic, at: Span) -> Diagnostic {
        let called = &self.waiting[key];
        let limits = self.registry.limits_in(within);
        let is_there = |limit: &&Limit, ty: &Type| self.registry.mentions_one_of(ty, &|name| name == limit.name);
        let in_call: Vec<&Limit> =
            limits.iter().filter(|limit| called.env.values().any(|ty| is_there(limit, ty))).collect();
        let named = |limit: &&&Limit| is_about(found, &HashSet::from([limit.name.clone()]));
        let mut about: Vec<&Limit> = in_call.iter().filter(named).copied().collect();
        if about.is_empty() {
            about = in_call;
        }
        let param = about.first().map_or("T", |limit| limit.name.as_str());
        let is_about_type = |ty: &&Type| self.registry.mentions_one_of(ty, &|name| name == param);
        let mut traits: Vec<&str> = Vec::new();
        for name in about.iter().filter(|limit| limit.name == param).filter_map(|limit| limit.of_trait.as_deref()) {
            if !traits.contains(&short(name)) {
                traits.push(short(name));
            }
        }
        let (dont, say) = if traits.len() == 1 { ("doesn't", "says") } else { ("don't", "say") };
        // The function can also get something with a `T` in it, such as a list.
        let mut given: Vec<String> = called.env.values().filter(|ty| is_about_type(ty)).map(Type::to_string).collect();
        given.sort_by_key(|ty| (ty.len(), ty.clone()));
        let given = given.first().map_or(short(param), String::as_str);
        let (traits, param) = (listed(&traits), short(param));
        let template = self.registry.written_from.get(key).map_or(key, String::as_str);
        let name = shown_name(template);
        let mut words = found.message.split('`').skip(1).step_by(2);
        let used = match found.code.unwrap_or_default() {
            "cannot-apply" | "cannot-compare" => {
                words.find(|word| !word.is_empty() && word.chars().all(|c| "+-*/%<>=!&|^~".contains(c)))
            }
            "no-such-member" => words.last(),
            _ => None,
        };
        let message = match (used, found.code.unwrap_or_default()) {
            (Some(used), _) => format!("`{name}` uses `{used}`, which {traits} {dont} have"),
            (None, "map-key-type") => format!("`{name}` uses a `{given}` as a map key, which {traits} {dont} allow"),
            (None, code) if ABOUT_COPIES.contains(&code) => {
                format!("`{name}` copies a `{given}`, which {traits} {dont} allow")
            }
            (None, "no-json") => format!("`{name}` uses a `{given}` as JSON, which {traits} {dont} allow"),
            _ => format!("`{name}` needs more of `{param}` than {traits} {say}"),
        };
        let error = Diagnostic::error(message, at).with_code("beyond-limits");
        if !is_std(template) {
            return error.with_label(found.span, found.message.clone());
        }
        let is_order = matches!(used, Some("<" | "<=" | ">" | ">="));
        let help = is_order.then(|| self.without_an_order(&[template]));
        error.with_note(format!("the reason in there is: {}", found.message)).with_some_help(help)
    }

    /// Reports a type such as `Sorted[int]`, if `int` doesn't have a trait that `Sorted` needs.
    pub(super) fn check_limits_of_type(&mut self, template: &str, args: &[Type], at: Span) {
        if !self.registry.limits.contains_key(template) {
            return;
        }
        if !self.impls_known {
            let (template, args) = (template.to_string(), args.to_vec());
            self.early_types.push(EarlyType { template, args, at, origin: self.origin });
            return;
        }
        let here = self.registry.limits_in(&self.current);
        if let Some(found) = unmet_limit(&self.registry, template, args, 0, here, at)
            && !self.diagnostics.contains(&found)
        {
            self.report(found);
        }
    }

    /// Does the same for the types that were written out before all `impl`s were known. None of them is in generic
    /// code that is checked by itself, so there are no limits around them.
    pub(super) fn check_early_types(&mut self) {
        self.impls_known = true;
        for default in std::mem::take(&mut self.early_defaults) {
            let found = default.unmet_limit(&self.registry);
            found.into_iter().for_each(|found| self.report(found));
        }
        for EarlyType { template, args, at, origin } in std::mem::take(&mut self.early_types) {
            let Some(mut found) = unmet_limit(&self.registry, &template, &args, 0, &[], at) else { continue };
            if let Some(origin) = origin {
                found = found.with_label(origin.span, origin.label).with_origin(origin.span);
            }
            if !self.diagnostics.contains(&found) {
                self.report(found);
            }
        }
    }
}

/// What is known about the versions that functions with the same limits lead to. It doesn't depend on the function that
/// asks first.
#[derive(Default)]
struct Known {
    bodies: HashMap<String, Body>,
    /// The versions without a mistake, in themselves and in everything that they lead to.
    right: HashSet<String>,
    /// The versions that lead to one with a mistake, and which one that is.
    wrong: HashMap<String, String>,
    /// The functions that seem to call themselves with a longer type each time. Nearly every one has no end, so that a
    /// call of it is an error. Only the first versions are checked once a function is in here.
    endless: HashSet<String>,
    /// The functions that the versions in `bodies` come from.
    templates: HashSet<String>,
}

/// What the check of a body with the limits around it says.
#[derive(Default)]
struct Body {
    /// The first mistake.
    found: Option<Diagnostic>,
    led_to: LimitedBody,
    /// Its types are nested too deep to check it.
    is_deep: bool,
}

/// A type such as `Sorted[int]` in a signature or a field.
#[derive(Clone)]
pub(super) struct EarlyType {
    template: String,
    args: Vec<Type>,
    at: Span,
    /// The place that needs the generic code around it, if there is any.
    origin: Option<Origin>,
}

/// True if one of the types in it couldn't be resolved.
pub(super) fn has_mistake(sig: &FnSig) -> bool {
    let types = sig.params.iter().map(|(_, ty, _)| ty).chain([&sig.return_type]).chain(&sig.error_type);
    types.into_iter().any(Type::is_error)
}

impl Template<'_> {
    /// How many of its type parameters are the ones of the type around it.
    fn of_owner(&self) -> usize {
        self.owner_params.len()
    }
}

/// The error for the first limit of `template` that the types `args` don't have. The first `skip` types were checked
/// elsewhere. `here` are the limits of the function around the call.
fn unmet_limit(
    registry: &TypeRegistry,
    template: &str,
    args: &[Type],
    skip: usize,
    here: &[Limit],
    at: Span,
) -> Option<Diagnostic> {
    for limit in registry.limits.get(template)?.iter().filter(|limit| limit.param >= skip) {
        // An error that is nothing needs no functions.
        if let (Some(ty), Some(of_trait)) = (args.get(limit.param).filter(|ty| **ty != Type::Void), &limit.of_trait)
            && let Some(found) = lacks_trait(registry, ty, of_trait, here, at)
        {
            let name = crate::names::without_impl(short(template)).to_string();
            return Some(found.with_label(limit.at, format!("`{name}` needs it for `{}`", short(&limit.name))));
        }
    }
    None
}

/// The type `str` in `fn made[T: Shape = str]()`.
pub(super) struct EarlyDefault {
    pub(super) template: String,
    pub(super) param: usize,
    pub(super) ty: Type,
    pub(super) at: Span,
}

impl EarlyDefault {
    /// The error if this type doesn't have a trait that the function needs for it.
    pub(super) fn unmet_limit(&self, registry: &TypeRegistry) -> Option<Diagnostic> {
        let own = registry.limits_in(&self.template).iter().filter(|limit| limit.param == self.param);
        let mut found = own.filter_map(|limit| {
            let found = lacks_trait(registry, &self.ty, limit.of_trait.as_deref()?, &[], self.at)?;
            let name = crate::names::without_impl(short(&self.template));
            Some(found.with_label(limit.at, format!("`{name}` needs it for `{}`", short(&limit.name))))
        });
        found.next()
    }
}

/// How an error names a function: `plus`, or `Two.area` for a method, also if it stands in an `impl`.
pub(super) fn shown_name(template: &str) -> String {
    match template.split_once('.') {
        Some((owner, name)) => format!("{}.{}", short(owner), short(crate::names::without_impl(name))),
        None => short(template).to_string(),
    }
}

/// The advice to give the type parameter `param` one more limit.
pub(super) fn one_more(param: &str, of_trait: &str, here: &[Limit]) -> String {
    let known = here.iter().filter(|limit| limit.name == param).filter_map(|limit| limit.of_trait.as_deref());
    let all: Vec<&str> = known.chain([of_trait]).map(short).collect();
    format!("add it to the limits: `{}: {}`", short(param), all.join(" + "))
}

/// The error for a type that doesn't have a trait. None if it has it, or if only the actual types can tell.
pub(super) fn lacks_trait(
    registry: &TypeRegistry,
    ty: &Type,
    of_trait: &str,
    here: &[Limit],
    at: Span,
) -> Option<Diagnostic> {
    let HasTrait::No { inner, needs } = registry.has_trait(ty, of_trait, here) else { return None };
    let mut found =
        Diagnostic::error(format!("`{ty}` doesn't have the trait `{of_trait}`"), at).with_code("lacks-trait");
    if inner != *ty {
        found = found.with_note(format!("it has it only if `{inner}` has the trait `{needs}`"));
    }
    let name = short(&needs);
    let is_param = matches!(&inner, Type::Struct(param) if registry.stand_ins.contains(param));
    if !is_param && !matches!(inner, Type::Ref { .. } | Type::StrView) {
        let why = json::ways_of(&needs).iter().find_map(|way| json::problem(registry, &inner, *way, here));
        if let Some(Problem { message, label, help, .. }) = why {
            found = found.with_note(message).with_some_help(help);
            return Some(match label {
                Some((place, label)) => found.with_label(place, label),
                None => found,
            });
        }
    }
    if needs == HASHABLE && !is_param {
        // `inner` can be a part that no `impl` can change, so this is about the type itself.
        let value = if *ty == Type::StrView { &Type::Str } else { ty.behind_pointers() };
        if registry.no_key(value).is_none() {
            return Some(found.with_help(format!("`{value}` has it: use the value itself here, not a pointer to it")));
        }
        let of_key = wrong_map_key(registry, value, None, at);
        let mut found = Diagnostic::error(format!("`{ty}` can't be a key, so it doesn't have the trait `{of_trait}`"), at);
        found = found.with_code("lacks-trait").with_some_help(of_key.help);
        found.labels = of_key.labels;
        found.notes = of_key.notes;
        return Some(found);
    }
    if needs == EQUATABLE && !is_param && registry.compared(&inner).has_function {
        found = found.with_note("there is a function in it, and functions cannot be compared");
    }
    let help = match &inner {
        Type::Struct(param) if registry.stand_ins.contains(param) => one_more(param, &needs, here),
        Type::Ref { .. } | Type::StrView => {
            let value = inner.behind_pointers();
            let value = if matches!(value, Type::StrView) { &Type::Str } else { value };
            match registry.has_trait(value, &needs, here) {
                HasTrait::No { .. } => return Some(found),
                _ => format!("`{value}` has it: use the value itself here, not a pointer to it"),
            }
        }
        _ => match TypeRegistry::owner_name(&inner) {
            Some(owner) => {
                let declared = registry.declared_name(owner);
                let params = registry.generic_types.get(declared).map(|all| all.iter().map(|p| short(p)).collect());
                let brackets = params.map_or(String::new(), |all: Vec<&str>| format!("[{}]", all.join(", ")));
                let owner = format!("{}{brackets}", short(declared));
                match needs.as_str() {
                    EQUATABLE => format!(
                        "say when two of them are equal: `impl {name} for {owner} {{ fn equals(&self, other: &{owner}) -> bool {{ ... }} }}`"
                    ),
                    _ => format!("write `impl {name} for {owner} {{ ... }}`"),
                }
            }
            // Nobody can write an `impl` for a list.
            None => return Some(found),
        },
    };
    Some(found.with_help(help))
}

impl FnChecker<'_> {
    /// Notes that a call at `span` gives something that points into `borrows`, if the limits alone say so.
    pub(super) fn note_lent(&mut self, sig: &FnSig, what: Gives, borrows: &[BorrowEntry], span: Span) {
        let by_limit = || sig.name.split_once('.').is_some_and(|(of, _)| self.registry.limited.contains(of));
        if self.registry.limited.is_empty() || borrows.is_empty() || sig.gives_held.contains(&what) || !by_limit() {
            return;
        }
        let into = borrows.iter().map(|borrow| self.vars[borrow.target].decl_span);
        self.findings.lent_by_limits.extend(into.chain([span]).filter(|span| *span != Span::default()));
    }

    /// False if the types `args` don't have the traits that `template` needs, which is reported then. The first
    /// `skip` of them were checked elsewhere.
    pub(super) fn fits_limits(&mut self, template: &str, args: &[Type], skip: usize, at: Span) -> bool {
        let found = unmet_limit(self.registry, template, args, skip, self.limits, at);
        let fits = found.is_none();
        found.into_iter().for_each(|found| self.report(found));
        if fits {
            self.note_impls(template, args, skip, at);
        }
        fits
    }

    /// True if there is a limited type parameter in `ty`.
    fn mentions_limited(&self, ty: &Type) -> bool {
        let limited = &self.registry.limited;
        !limited.is_empty() && self.registry.mentions_one_of(ty, &|name| limited.contains(name))
    }

    /// Notes the functions of the `impl`s that give the types `args` the traits that `template` needs. An `impl` without a
    /// limit could need more than what a limited type in its type has.
    fn note_impls(&mut self, template: &str, args: &[Type], skip: usize, at: Span) {
        let limits = self.registry.limits_in(template).iter().filter(|limit| limit.param >= skip);
        let needed = limits.filter_map(|limit| Some((args.get(limit.param)?.clone(), limit.of_trait.as_deref()?)));
        let mut waiting: Vec<(Type, &str)> = needed.collect();
        while let Some((ty, of_trait)) = waiting.pop() {
            let registry = self.registry;
            let Some(owner) = TypeRegistry::owner_name(&ty).filter(|_| self.mentions_limited(&ty)) else { continue };
            let Some(i) = registry.impl_of(owner, of_trait) else { continue };
            for stored in i.functions.values() {
                let template = format!("{}.{stored}", registry.declared_name(owner));
                let key = format!("{owner}.{stored}");
                // One with type parameters of its own is checked where it is called.
                let is_ready = self.templates.functions.get(&template).is_some_and(|t| t.decl.type_params.is_empty());
                if registry.functions.contains_key(&key) {
                    self.findings.without_a_call.entry(key).or_insert(at);
                } else if is_ready && !registry.refused.contains(&key) {
                    let (owner, origin) = (Some(owner.to_string()), Origin::mention(at));
                    self.needs.push(Need::Function { template, owner, args: Vec::new(), origin });
                }
            }
            // The `impl` itself can need a trait for the types in the brackets.
            let args = registry.instances.get(owner).map(|(_, args)| args.as_slice()).unwrap_or_default();
            waiting.extend(i.limits.iter().filter_map(|(param, of)| Some((args.get(*param)?.clone(), of.as_str()))));
        }
    }

    /// True if a function of the type `ty` that runs by itself has to be checked within the limits: there is a limited type
    /// in it, or a type has two functions with one name.
    pub(super) fn counts_in_limits(&self, ty: &Type) -> bool {
        self.two_names || self.mentions_limited(ty)
    }

    /// Notes the `close` of everything in a value of type `ty` that counts within the limits. It runs by itself.
    pub(super) fn note_closing(&mut self, ty: &Type, at: Span) {
        if self.registry.auto_close.is_empty() || !self.counts_in_limits(ty) || self.closing.contains(ty) {
            return;
        }
        self.closing.insert(ty.clone());
        for name in self.registry.closers(ty) {
            if self.counts_in_limits(&Type::Struct(name.clone())) {
                self.findings.without_a_call.entry(format!("{name}.close")).or_insert(at);
            }
        }
    }

    /// The same for a generic function or method. The types of `owner` are checked where that type is written.
    pub(super) fn fits_limits_of_call(&mut self, template: &str, owner: Option<&str>, own: &[Type], at: Span) -> bool {
        if !self.registry.limits.contains_key(template) {
            return true;
        }
        let of_owner = owner.and_then(|owner| self.registry.instances.get(owner));
        let all: Vec<Type> = of_owner.into_iter().flat_map(|(_, args)| args).chain(own).cloned().collect();
        self.fits_limits(template, &all, self.templates.functions[template].of_owner(), at)
    }

    /// True if a call that can store a pointer of type `from` in a `holder` does so because of a limit: only the
    /// signature tells what the `T` in there keeps, as in Rust. Something that has a `T` in it itself, such as a
    /// value that another call made, could hold no borrow at all.
    pub(super) fn is_store_by_limit(&self, holder: &Type, from: &Type) -> bool {
        let registry = self.registry;
        !registry.limited.is_empty()
            && registry.mentions_one_of(holder, &|name| registry.limited.contains(name))
            && !self.is_open(holder)
            && !registry.mentions_stand_in(from)
    }

    /// True if `ty` has a type parameter in it that no limit says anything about.
    pub(super) fn is_open(&self, ty: &Type) -> bool {
        let registry = self.registry;
        registry.mentions_one_of(ty, &|name| registry.stand_ins.contains(name) && !registry.limited.contains(name))
    }
}
