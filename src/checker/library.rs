//! Mistakes in the standard library that come from a type of the user, as when `sort` compares items that have
//! no order. Nobody can repair them there, so they are shown at the calls that lead to them.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::*;
use super::decls::ProgramChecker;
use crate::names::is_std;
use crate::span::{Label, LabelStyle};

/// How many calls one error shows. The rest is only counted.
const MAX_SHOWN: usize = 10;

/// How many calls in the user's own generic functions one error shows.
const MAX_THROUGH: usize = 3;

/// The code of a comparison with types that have no order.
const NO_ORDER: &str = "cannot-compare";

/// A mistake in a version of something generic.
#[derive(Clone)]
pub(super) struct InVersion {
    pub(super) found: Diagnostic,
    /// The function it is in. A type has none.
    pub(super) function: Option<Number>,
}

/// Stands for the name of a version. There can be very many, and long ones. Two versions with the same number
/// would only add a call to an error.
pub(super) type Number = u64;

pub(super) fn number(version: &str) -> Number {
    let mut hasher = DefaultHasher::new();
    version.hash(&mut hasher);
    hasher.finish()
}

/// Which calls use a version of a generic function.
#[derive(Default, Clone)]
pub(super) struct Calls {
    /// The version, and a call in ordinary code of the user.
    by_user: Vec<(Number, Span)>,
    /// The version, and another one that calls it.
    inside: Vec<(Number, Number)>,
    /// A version in the library, and a call of it in a generic function of the user.
    by_generic: Vec<(Number, Span)>,
}

impl Calls {
    /// Adds the calls in the ordinary function `caller`.
    pub(super) fn add(&mut self, caller: &str, calls: &[(Span, String)]) {
        if !is_std(caller) {
            self.by_user.extend(calls.iter().map(|(span, version)| (number(version), *span)));
        }
    }

    /// The same for a version of a generic function.
    pub(super) fn add_inside<'v>(&mut self, caller: &str, versions: impl Iterator<Item = &'v str>) {
        let caller = number(caller);
        let mut called: Vec<Number> = versions.map(number).filter(|version| *version != caller).collect();
        called.sort_unstable();
        called.dedup();
        self.inside.extend(called.into_iter().map(|version| (version, caller)));
    }

    /// Remembers the calls in a version of the user's own generic function that go into the library.
    pub(super) fn add_in_generic(&mut self, caller: &str, calls: &[(Span, String)]) {
        if !is_std(caller) {
            let into_library = calls.iter().filter(|(_, version)| is_std(version));
            self.by_generic.extend(into_library.map(|(span, version)| (number(version), *span)));
        }
    }

    /// For each version, the ones that call it.
    pub(super) fn callers(&self) -> HashMap<Number, Vec<Number>> {
        let mut found: HashMap<Number, Vec<Number>> = HashMap::new();
        for (version, caller) in &self.inside {
            found.entry(*version).or_default().push(*caller);
        }
        found
    }

    /// Every call of the user that leads to `version`, in the order of the text. All lists have to be sorted.
    fn leading_to(&self, version: Number) -> Way {
        let mut way = Way::default();
        let (mut seen, mut waiting) = (HashSet::from([version]), vec![version]);
        while let Some(at) = waiting.pop() {
            way.calls.extend(of(&self.by_user, at));
            way.through.extend(of(&self.by_generic, at));
            waiting.extend(of(&self.inside, at).filter(|caller| seen.insert(*caller)));
        }
        way.calls.sort_by_key(|span| span.start);
        way.through.sort_by_key(|span| span.start);
        way.through.dedup();
        way
    }

    fn sort(&mut self) {
        self.by_user.sort_unstable_by_key(|(version, _)| *version);
        self.inside.sort_unstable();
        self.by_generic.sort_unstable_by_key(|(version, span)| (*version, span.start));
        self.by_generic.dedup();
    }
}

/// How a mistake in the library is reached.
#[derive(Default, Clone)]
struct Way {
    /// The calls in ordinary code of the user.
    calls: Vec<Span>,
    /// The calls of the library in the user's own generic functions.
    through: Vec<Span>,
}

/// What the sorted list has for `version`.
fn of<T: Copy>(sorted: &[(Number, T)], version: Number) -> impl Iterator<Item = T> {
    let first = sorted.partition_point(|(number, _)| *number < version);
    sorted[first..].iter().take_while(move |(number, _)| *number == version).map(|(_, what)| *what)
}

impl ProgramChecker<'_> {
    /// JSON in a generic function needs somebody who can see the private fields: the function itself, or one that
    /// calls it with that type. Returns the errors for the calls in ordinary code where nobody does.
    pub(super) fn check_private_in_json(&mut self, program: &Program, calls: &mut Calls) -> Vec<Diagnostic> {
        let all = std::mem::take(&mut self.private_in_json);
        if all.is_empty() {
            return Vec::new();
        }
        calls.sort();
        let versions: HashMap<Number, &String> = self.registry.written_from.keys().map(|key| (number(key), key)).collect();
        let functions = program.items.iter().flat_map(Item::functions);
        let functions: Vec<(Span, String)> = functions.map(|f| (f.span, f.key())).collect();
        let mut found: Vec<Diagnostic> = Vec::new();
        for (version, private) in all {
            let sees = |user: &str| !self.registry.is_private(user, &private.owner, &private.field, false);
            let first = number(&version);
            let (mut seen, mut waiting) = (HashSet::from([first]), vec![first]);
            while let Some(at) = waiting.pop() {
                for call in of(&calls.by_user, at) {
                    let caller = functions.iter().find(|(span, _)| span.start <= call.start && call.end <= span.end);
                    // A test is in the module that has no name in front.
                    if !sees(caller.map_or("", |(_, key)| key)) && !found.iter().any(|d| d.span == call) {
                        found.push(private.error(&self.registry, call));
                    }
                }
                let callers = of(&calls.inside, at).filter(|caller| seen.insert(*caller));
                waiting.extend(callers.filter(|caller| !versions.get(caller).is_some_and(|key| sees(key))));
            }
        }
        found
    }

    /// Adds the mistakes in versions. In the user's code, that is only one for each place. In the library, it is one
    /// for each message, with a mark at every call that leads to it.
    pub(super) fn add_version_mistakes(
        &self,
        all: &mut Vec<Diagnostic>,
        in_versions: Vec<InVersion>,
        mut calls: Calls,
    ) {
        if in_versions.is_empty() {
            return;
        }
        let of_library = self.templates.functions.iter().filter(|(name, _)| is_std(name));
        let library: Vec<Span> = of_library.map(|(_, template)| template.decl.span).collect();
        let in_library = |span: Span| library.iter().any(|of| of.start <= span.start && span.end <= of.end);
        let is_theirs = |d: &Diagnostic| in_library(d.span) && d.origin.is_some_and(|origin| !in_library(origin));
        let (theirs, own): (Vec<InVersion>, Vec<InVersion>) = in_versions.into_iter().partition(|v| is_theirs(&v.found));

        calls.sort();
        let mut leading: HashMap<Number, Way> = HashMap::new();
        let mut shown: Vec<(Diagnostic, Way)> = Vec::new();
        let mut numbers: HashMap<String, usize> = HashMap::new();
        // One call can give values to other tasks in many places. The first one says enough.
        let mut sending: HashSet<Span> = all.iter().filter(|d| is_about_tasks(d)).map(|d| d.span).collect();
        // The same if a function of the library uses `<` and `<=` for the same two items.
        let mut compared: HashSet<(String, Span)> = HashSet::new();
        for InVersion { found, function } in theirs {
            let of_function = |function| leading.entry(function).or_insert_with(|| calls.leading_to(function)).clone();
            let Way { calls: mut at, through } = function.map(of_function).unwrap_or_default();
            if at.is_empty() {
                at.extend(found.origin);
            }
            if is_about_tasks(&found) {
                at.retain(|call| sending.insert(*call));
            }
            if let Some(types) = without_order(&found) {
                at.retain(|call| compared.insert((types.to_string(), *call)));
            }
            match numbers.get(&found.message) {
                Some(&i) => {
                    let old: &mut Way = &mut shown[i].1;
                    at.retain(|call| !old.calls.contains(call));
                    old.calls.extend(at);
                    old.through.extend(through.into_iter().filter(|call| !old.through.contains(call)).collect::<Vec<_>>());
                }
                None if at.is_empty() => {}
                None => {
                    numbers.insert(found.message.clone(), shown.len());
                    shown.push((found, Way { calls: at, through }));
                }
            }
        }
        for (found, mut way) in shown {
            way.calls.sort_by_key(|span| span.start);
            let help = (found.code == Some(NO_ORDER)).then(|| self.takes_an_order(&calls, &way));
            let through = way.through.iter().take(MAX_THROUGH);
            let found = through.fold(at_the_calls(found, &way.calls), |d, call| d.with_label(*call, "through this call"));
            all.push(if found.help.is_none() { found.with_some_help(help) } else { found });
        }
        for InVersion { found, .. } in own {
            if !all.iter().any(|old| old.span == found.span) {
                all.push(found);
            }
        }
    }

    /// What to do about items without an order. For a call of `sort`: that `sort_by` takes the order from a function.
    fn takes_an_order(&self, calls: &Calls, way: &Way) -> String {
        let called = |(version, call): &(Number, Span)| {
            (way.calls.contains(call) || way.through.contains(call)).then_some(*version)
        };
        let called: HashSet<Number> = calls.by_user.iter().chain(&calls.by_generic).filter_map(called).collect();
        let versions = self.registry.written_from.iter().filter(|(version, _)| called.contains(&number(version)));
        let templates: Vec<&str> = versions.map(|(_, template)| template.as_str()).collect();
        self.without_an_order(&templates)
    }

    /// The same for calls of these functions.
    pub(super) fn without_an_order(&self, templates: &[&str]) -> String {
        let with_order = templates.iter().map(|template| format!("{template}_by"));
        if let Some(first) = with_order.filter(|name| self.templates.functions.contains_key(name)).min() {
            return format!("`{}` takes a function that says which of two comes first", short(&first));
        }
        let have_order = "only numbers, `char` and text have an order";
        match templates.iter().any(|template| template.starts_with("std/collections::BTreeMap.")) {
            true => format!("{have_order}, so a `BTreeMap` needs one of them as its key"),
            false => have_order.to_string(),
        }
    }
}

fn is_about_tasks(d: &Diagnostic) -> bool {
    matches!(d.code, Some("borrow-in-task" | "c-pointer-in-task"))
}

/// For a comparison of types that have no order: its message up to the operator, so with both types.
fn without_order(d: &Diagnostic) -> Option<&str> {
    let (types, operator) = d.message.rsplit_once(" with ")?;
    (d.code == Some(NO_ORDER) && matches!(operator, "`<`" | "`<=`" | "`>`" | "`>=`")).then_some(types)
}

/// Shows a mistake in the library at the calls that lead to it.
fn at_the_calls(mut d: Diagnostic, calls: &[Span]) -> Diagnostic {
    let of_origin = d.labels.iter().position(|label| Some(label.span) == d.origin);
    let word = of_origin.map(|i| d.labels.remove(i)).filter(|label| label.span == calls[0]);
    for label in &mut d.labels {
        label.style = LabelStyle::Secondary;
    }
    if !d.labels.iter().any(|label| label.span == d.span) {
        d.labels.insert(0, Label { span: d.span, message: "needed here".into(), style: LabelStyle::Secondary });
    }
    if let Some(more) = calls.len().checked_sub(MAX_SHOWN).filter(|more| *more > 0) {
        let calls = if more == 1 { "1 more call leads" } else { &format!("{more} more calls lead") };
        // The last note says which version it is in.
        d.notes.insert(d.notes.len().saturating_sub(1), format!("{calls} to this as well"));
    }
    d.span = calls[0];
    d.origin = Some(calls[0]);
    let d = d.with_primary_label(word.map_or("called here".into(), |label| label.message));
    calls[1..].iter().take(MAX_SHOWN - 1).fold(d, |d, call| d.with_same_mistake(*call, "here too"))
}
