//! `x.name()` in a function without a limit is the type's own `name`, also if an `impl` gives the type another one. If a
//! function with `T: Named` calls that one, the same `x.name()` would mean something else there without anyone noticing.
//! So such a call is an error.

use super::generics::{BodyKind, Origin};
use super::library::{Calls, InVersion, Number, number};
use super::limits::shown_name;
use super::*;
use crate::names::is_std;
use crate::types::{DEBUG, ImplDef, STRING};
use std::collections::VecDeque;

/// The place where a version uses a function of the type itself, although an `impl` gives the type another one with the
/// same name.
pub(super) struct OwnName {
    at: Span,
    name: String,
    owner: String,
    of_trait: String,
    /// The type parameter that stands for the type.
    param: Option<String>,
}

/// What the functions with limits lead to. This is only noted if a type has two functions with the same name.
#[derive(Default)]
pub(super) struct LedTo {
    /// For each function with limits, by where its name is declared: which limits these are, and the versions that it
    /// calls.
    pub(super) starts: HashMap<Span, (String, Vec<String>)>,
    /// For each version, with these limits around it.
    pub(super) bodies: HashMap<String, HashMap<String, LimitedBody>>,
}

#[derive(Default)]
pub(super) struct LimitedBody {
    /// The versions that it calls.
    pub(super) called: Vec<String>,
    /// The names in it that mean a function of a trait because of a limit: which type parameter has it, and which trait
    /// that is.
    pub(super) meant: HashMap<Span, (String, String)>,
}

/// A version that the program needs.
pub(super) struct KnownVersion {
    /// Where the name of its function is declared.
    pub(super) declared: Span,
    pub(super) env: HashMap<String, Type>,
    /// What needs it.
    pub(super) origin: Origin,
}

/// The same as in `LedTo`, but from each place back to the functions with limits that lead there. A program can have many
/// such places and long ways to them, so each way is only gone once for each place.
struct Ways<'a> {
    /// For each body in `LedTo`, the ones that call it.
    callers: Vec<Vec<usize>>,
    /// The bodies that are functions with limits themselves, by where their names are declared.
    starts: HashMap<usize, Span>,
    /// The bodies where the name at a place means the function of a trait: with which type parameter, and which trait.
    meant: HashMap<Span, Vec<(usize, &'a str, &'a str)>>,
}

impl<'a> Ways<'a> {
    fn new(led_to: &'a LedTo) -> Self {
        let all = led_to.bodies.iter().flat_map(|(limits, all)| all.iter().map(move |(key, body)| (limits, key, body)));
        let ids: HashMap<(&str, &str), usize> =
            all.clone().enumerate().map(|(id, (limits, key, _))| ((limits.as_str(), key.as_str()), id)).collect();
        let mut ways = Self { callers: vec![Vec::new(); ids.len()], starts: HashMap::new(), meant: HashMap::new() };
        for (id, (limits, _, body)) in all.enumerate() {
            for (at, (param, of_trait)) in &body.meant {
                ways.meant.entry(*at).or_default().push((id, param, of_trait));
            }
            ways.add_calls(id, body.called.iter().filter_map(|key| ids.get(&(limits.as_str(), key.as_str()))));
        }
        for (declared, (limits, called)) in &led_to.starts {
            let id = ways.callers.len();
            ways.callers.push(Vec::new());
            ways.starts.insert(id, *declared);
            ways.add_calls(id, called.iter().filter_map(|key| ids.get(&(limits.as_str(), key.as_str()))));
        }
        ways
    }

    fn add_calls<'i>(&mut self, caller: usize, called: impl Iterator<Item = &'i usize>) {
        called.for_each(|id| self.callers[*id].push(caller));
    }

    /// The functions with limits that lead to the place `at`, where one of the limits says that its type parameter has
    /// the function of this trait. They are grouped by this type parameter.
    fn starts_of(&self, at: Span, of_trait: &str) -> Vec<(&'a str, HashSet<Span>)> {
        let mut bodies: HashMap<&str, Vec<usize>> = HashMap::new();
        for (id, param, _) in self.meant.get(&at).into_iter().flatten().filter(|(_, _, of)| *of == of_trait) {
            bodies.entry(param).or_default().push(*id);
        }
        let leading_to = |mut waiting: Vec<usize>| {
            let (mut seen, mut found) = (vec![false; self.callers.len()], HashSet::new());
            while let Some(id) = waiting.pop() {
                if !std::mem::replace(&mut seen[id], true) {
                    found.extend(self.starts.get(&id));
                    waiting.extend(&self.callers[id]);
                }
            }
            found
        };
        bodies.into_iter().map(|(param, waiting)| (param, leading_to(waiting))).collect()
    }
}

impl ProgramChecker<'_> {
    /// True if a type has a function of its own with the same name as another one from an `impl`.
    pub(super) fn has_two_with_one_name(&self) -> bool {
        let registry = &self.registry;
        let is_own = |owner: &str, name: &str| {
            let key = format!("{owner}.{name}");
            registry.functions.contains_key(&key)
                || self.templates.functions.contains_key(&key)
                || is_built_in_member(owner, name)
        };
        let has_two = |owner: &str, i: &ImplDef| i.functions.iter().any(|(name, of)| of != name && is_own(owner, name));
        // Every type has the `string` of `Debug` too, also without an `impl`.
        let mut known = registry.functions.keys().chain(self.templates.functions.keys());
        !registry.limits.is_empty() && known.any(|key| key.ends_with(".string"))
            || registry.impls.iter().any(|(owner, all)| all.iter().any(|i| has_two(owner, i)))
    }

    /// Reports the calls that bring a type with two functions of one name into a function that uses its own one, although
    /// a limit on the way there says that it has the one of a trait.
    pub(super) fn check_own_names(&self, all: &mut Vec<Diagnostic>, in_versions: &mut Vec<InVersion>, calls: &Calls) {
        if self.own_names.is_empty() {
            return;
        }
        let (callers, ways) = (calls.callers(), Ways::new(&self.led_to));
        let (mut starts, before) = (HashMap::new(), all.len());
        for (version, used) in &self.own_names {
            let starts =
                starts.entry((used.at, &used.of_trait)).or_insert_with(|| ways.starts_of(used.at, &used.of_trait));
            let is_led = |limited: &KnownVersion| {
                let is_owner =
                    |param: &str| limited.env.get(param).and_then(TypeRegistry::owner_name) == Some(&used.owner);
                starts.iter().any(|(param, starts)| starts.contains(&limited.declared) && is_owner(param))
            };
            if starts.is_empty() {
                continue;
            }
            let Some(origin) = self.brought_in(number(version), &callers, is_led) else { continue };
            let OwnName { at, name, owner, of_trait, param } = used;
            let (owner, of_trait) = (short(owner), short(of_trait));
            let template = self.registry.written_from.get(version).map_or(version.as_str(), String::as_str);
            let helper = shown_name(template);
            let message = format!("`{helper}` uses the own `{name}` of `{owner}`, not the one of `{of_trait}`");
            let limit = param.as_ref().map(|param| format!("give `{helper}` the limit `{}: {of_trait}`, or ", short(param)));
            let help = format!("{}write `{of_trait}.{name}(..)` in it", limit.unwrap_or_default());
            let found = Diagnostic::error(message, origin.span)
                .with_code("own-name")
                .with_label(*at, format!("without a limit, this is the function that `{owner}` has itself"))
                .with_some_help((!is_std(template)).then_some(help));
            // What doesn't fit in there because of this would only be a second message.
            in_versions.retain(|v| v.function != Some(number(version)));
            if !all.iter().any(|known| known.span == found.span && known.message == found.message) {
                all.push(found);
            }
        }
        all[before..].sort_by_key(|found| found.span.start);
    }

    /// The first place that needs a version for which `is_led` is true and that leads to `version`, as far from it as
    /// possible.
    fn brought_in(
        &self,
        version: Number,
        callers: &HashMap<Number, Vec<Number>>,
        is_led: impl Fn(&KnownVersion) -> bool,
    ) -> Option<Origin> {
        let (mut seen, mut waiting) = (HashSet::from([version]), VecDeque::from([version]));
        let mut found = None;
        while let Some(at) = waiting.pop_front() {
            for &caller in callers.get(&at).into_iter().flatten() {
                if !seen.insert(caller) {
                    continue;
                }
                waiting.push_back(caller);
                if let Some(limited) = self.versions_by_number.get(&caller).filter(|v| is_led(v)) {
                    found = Some(limited.origin);
                }
            }
        }
        found
    }
}

impl FnChecker<'_> {
    /// Notes that `name` means a function of the type `owner` itself, if an `impl` gives the type another one.
    pub(super) fn note_own_name(&mut self, owner: &str, name: &Ident) {
        let registry = self.registry;
        let has_limits = !registry.impls.is_empty() || !registry.limits.is_empty();
        if !has_limits || self.kind != BodyKind::Version || registry.by_limit.contains_key(&name.span) {
            return;
        }
        let other = |i: &&ImplDef| i.functions.get(&name.name).is_some_and(|stored| *stored != name.name);
        let all = registry.impls.get(registry.declared_name(owner)).into_iter();
        let of_trait = match all.flat_map(|all| all.with_function(&name.name)).find(other) {
            Some(i) => i.of_trait.clone(),
            // Without an `impl`, a type has the `string` of `Debug` from the language.
            None if name.name == STRING && registry.impl_of(owner, DEBUG).is_none() => DEBUG.to_string(),
            None => return,
        };
        let is_it = |ty: &Type| TypeRegistry::owner_name(ty) == Some(owner);
        self.findings.own_names.push(OwnName {
            at: name.span,
            name: name.name.clone(),
            owner: owner.to_string(),
            of_trait,
            param: self.env.iter().filter(|(_, ty)| is_it(ty)).map(|(param, _)| param.clone()).min(),
        });
    }
}
