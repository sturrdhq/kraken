//! Which changes to a union of C write over a pointer.
//!
//! The fields of a union are all in one place. With a number in the place of a pointer, a program could make a pointer to
//! anywhere, and Kraken code alone can't do that. So where a union has a pointer that the program knows, only C can write
//! something else. Where that is, only clang can say, so the checker writes down each change, and it is looked at here.

use super::ask::OWN_FUNCTION;
use crate::names::without_modules;
use crate::span::Diagnostic;
use crate::types::{Type, TypeRegistry, UnionChange, UnionStep};

/// A part of a union: the way to it, its place, its size and its type.
struct Part<'a> {
    path: Vec<UnionStep>,
    at: usize,
    size: usize,
    ty: &'a Type,
}

impl Part<'_> {
    fn is_in(&self, other: &Part) -> bool {
        self.path.starts_with(&other.path)
    }

    fn overlaps(&self, other: &Part) -> bool {
        self.at < other.at + other.size && other.at < self.at + self.size
    }

    fn name(&self) -> String {
        let mut name = String::new();
        for step in &self.path {
            match step {
                UnionStep::Field(field) if name.is_empty() => name.push_str(field),
                UnionStep::Field(field) => name.extend([".", field]),
                UnionStep::Item(Some(i)) => name.push_str(&format!("[{i}]")),
                UnionStep::Item(None) => name.push_str("[..]"),
            }
        }
        name
    }
}

pub fn changes_over_pointers(registry: &TypeRegistry) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> =
        registry.union_changes.iter().filter_map(|change| over_pointer(registry, change)).collect();
    found.sort_by_key(|mistake| mistake.span.start);
    // What is in a loop or in a generic function is checked more than once.
    found.dedup();
    found
}

fn over_pointer(registry: &TypeRegistry, change: &UnionChange) -> Option<Diagnostic> {
    let whole = Type::Struct(change.union.clone());
    let size = registry.c_layouts.get(&change.union)?.size;
    let start = || Part { path: Vec::new(), at: 0, size, ty: &whole };
    let mut changed = start();
    for step in &change.path {
        // Without a number, it can be any item, so the change is to the whole array.
        let Some(part) = part_at(registry, &changed, step) else { break };
        changed = part;
    }
    let mut pointers = Vec::new();
    add_pointers(registry, start(), &mut pointers);
    // The pointers that the change puts in the place of another one.
    let own: Vec<&Part> = pointers.iter().filter(|own| own.is_in(&changed)).collect();
    let is_same = |other: &Part| own.iter().any(|own| own.at == other.at && own.ty == other.ty);
    let over = pointers.iter().find(|other| !other.is_in(&changed) && other.overlaps(&changed) && !is_same(other))?;
    let (name, other) = (changed.name(), over.name());
    let note = match own.iter().find(|own| own.at == over.at) {
        Some(own) => {
            format!("`{}` and `{other}` are in the same place, and they are two types of pointers", own.name())
        }
        None => format!("the pointer `{other}` is in the same place, so this could make a pointer out of a number"),
    };
    let message = format!("only C can change `{name}` in the union `{}`", without_modules(&change.union));
    let found = Diagnostic::error(message, change.span).with_code("union-pointer").with_note(note);
    Some(found.with_help(OWN_FUNCTION.replace("gives it", "changes it")))
}

fn part_at<'a>(registry: &'a TypeRegistry, of: &Part<'a>, step: &UnionStep) -> Option<Part<'a>> {
    let mut path = of.path.clone();
    path.push(step.clone());
    match (of.ty, step) {
        (Type::Struct(name), UnionStep::Field(field)) => {
            let k = registry.structs.get(name)?.fields.iter().position(|(own, ..)| own == field)?;
            let place = registry.c_layouts.get(name)?.fields.get(k)?;
            Some(Part { path, at: of.at + place.at, size: place.size, ty: &registry.structs[name].fields[k].1 })
        }
        (Type::Array(item, len), UnionStep::Item(Some(i))) if *i < *len as u128 => {
            let size = of.size / *len;
            Some(Part { path, at: of.at + *i as usize * size, size, ty: item })
        }
        _ => None,
    }
}

/// Adds each pointer in this part that the program can name.
fn add_pointers<'a>(registry: &'a TypeRegistry, part: Part<'a>, found: &mut Vec<Part<'a>>) {
    let steps: Vec<UnionStep> = match part.ty {
        Type::Struct(name) => {
            let fields = registry.structs.get(name).into_iter().flat_map(|s| &s.fields);
            fields.map(|(field, ..)| UnionStep::Field(field.clone())).collect()
        }
        Type::Array(item, len) if has_pointer(registry, item) => {
            (0..*len as u128).map(|i| UnionStep::Item(Some(i))).collect()
        }
        ty if ty.is_c_pointer() => return found.push(part),
        _ => return,
    };
    for step in steps {
        if let Some(inner) = part_at(registry, &part, &step) {
            add_pointers(registry, inner, found);
        }
    }
}

fn has_pointer(registry: &TypeRegistry, ty: &Type) -> bool {
    match ty {
        Type::Array(item, _) => has_pointer(registry, item),
        Type::Struct(name) => {
            registry.structs.get(name).is_some_and(|s| s.fields.iter().any(|(_, ty, _)| has_pointer(registry, ty)))
        }
        ty => ty.is_c_pointer(),
    }
}
