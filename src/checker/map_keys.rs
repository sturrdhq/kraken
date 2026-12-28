//! What to say about a type that can't be the key of a map: why not, and what to write instead.

use super::wording::short;
use crate::ast::{TypeExpr, TypeKind};
use crate::span::{Diagnostic, Span};
use crate::token::TokenKind;
use crate::types::{NoKey, Type, TypeRegistry, WhyNoKey};

/// What a set keeps for each of its values, which are the keys of a map.
const IN_SET: &str = "std/collections::Nothing";

/// Reports the maps in `ty` whose key is made of others and can't be one. All types have to be known. `written` is how the
/// type stands in the program, so that the error can point at the key.
pub(super) fn check_map_keys(registry: &TypeRegistry, ty: &Type, written: &TypeExpr, diagnostics: &mut Vec<Diagnostic>) {
    let mut found = Vec::new();
    wrong_keys_in(registry, ty, Some(written), written.span, &mut found);
    diagnostics.extend(found.into_iter().map(|(key, value, at)| wrong_map_key(registry, &key, Some(&value), at)));
}

fn wrong_keys_in(registry: &TypeRegistry, ty: &Type, written: Option<&TypeExpr>, at: Span, found: &mut Vec<(Type, Type, Span)>) {
    let at = written.map_or(at, |written| written.span);
    let kind = written.map(|written| &written.kind);
    let mut go = |ty: &Type, written: Option<&TypeExpr>| wrong_keys_in(registry, ty, written, at, found);
    match ty {
        Type::Map(key, value) => {
            let parts = if let Some(TypeKind::Map(key, value)) = kind { Some((&**key, &**value)) } else { None };
            go(key, parts.map(|parts| parts.0));
            go(value, parts.map(|parts| parts.1));
            if key.is_made_of_keys() && registry.no_key(key).is_some() {
                found.push(((**key).clone(), (**value).clone(), parts.map_or(at, |parts| parts.0.span)));
            }
        }
        Type::List(inner) => go(inner, if let Some(TypeKind::List(inner)) = kind { Some(inner) } else { None }),
        Type::Optional(inner) => go(inner, if let Some(TypeKind::Optional(inner)) = kind { Some(inner) } else { None }),
        Type::Array(inner, _) => go(inner, if let Some(TypeKind::Array { elem, .. }) = kind { Some(elem) } else { None }),
        Type::Ref { inner, .. } => go(inner, if let Some(TypeKind::Ref { inner, .. }) = kind { Some(inner) } else { None }),
        Type::Fallible { ok, err } => {
            go(ok, None);
            go(err, None);
        }
        Type::Fn(f) => f.types().for_each(|ty| go(ty, None)),
        _ => {}
    }
}

/// The mistake of a map with keys of the type `ty`. `value` is what the map keeps for each of them, where that is known.
pub(super) fn wrong_map_key(registry: &TypeRegistry, ty: &Type, value: Option<&Type>, span: Span) -> Diagnostic {
    let is_set = matches!(value, Some(Type::Struct(name)) if name == IN_SET);
    // A type that is written without its module is from this one, so its fields can be used here.
    let is_from_here = is_set || matches!(ty, Type::Struct(name) if short(name).len() == span.end - span.start);
    let found = registry.no_key(ty).unwrap_or(NoKey { ty: ty.clone(), why: WhyNoKey::Kind, fields: Vec::new() });
    let instead = key_instead(registry, ty, found.why, is_from_here);
    let (what, place) = if is_set { ("in a set", "value") } else { ("as a map key", "key") };
    let help = instead.map(|Instead { what, key, code }| {
        let form = match value {
            _ if is_set => format!(": `Set[{key}]`"),
            Some(value) if !value.is_error() => format!(": `[{key}: {value}]`"),
            _ => String::new(),
        };
        let code = code.map_or(String::new(), |code| format!(", with `{code}` as the {place}"));
        format!("use {what} instead{form}{code}")
    });
    let mut error = Diagnostic::error(format!("`{ty}` cannot be used {what}"), span).with_code("map-key-type");
    if let Some(last) = found.fields.last() {
        let way: Vec<&str> = found.fields.iter().map(|field| field.name.as_str()).collect();
        let is = if last.is_in_variant { "has" } else { "is" };
        error = error.with_label(last.at, format!("`{}` {is} a `{}`", way.join("."), last.ty));
    }
    error.with_note(why_no_key(&found)).with_some_help(help)
}

/// What can be the key instead.
struct Instead {
    /// In words: "the `id` of each `User`".
    what: String,
    /// The type of the key.
    key: String,
    /// How to get it.
    code: Option<String>,
}

/// Why no value of the type in `found` can be a key or a part of one.
fn why_no_key(found: &NoKey) -> String {
    let ty = &found.ty;
    match (found.why, ty) {
        (WhyNoKey::ContainsItself, _) => format!("a `{ty}` can have another `{ty}` inside, and such a type can't be a key"),
        (WhyNoKey::OwnEquals, _) => format!("`{ty}` has its own `equals`, and a map can't know which fields that looks at"),
        (WhyNoKey::UnknownParts, _) => format!("only C knows everything that is in a `{ty}`"),
        (WhyNoKey::Limit, _) => format!("a `{ty}` can be of any type, also of one that can't be a key"),
        (_, Type::Float(_)) => {
            "decimal numbers can be a tiny bit apart, as `0.1 + 0.2` and `0.3` are, so a map couldn't find its keys again".into()
        }
        (_, Type::List(_)) => "a list can't be a key or a part of one, but an array such as `[int; 3]` can".into(),
        (_, Type::Map(..)) => "a map has no order, so two maps with the same entries can look different".into(),
        (_, Type::Fn(_)) => "there is no way to tell whether two functions do the same".into(),
        (_, Type::Ref { .. }) => "a key can't be a pointer or have one inside, except for `&str`".into(),
        _ => "only whole numbers, `bool`, `char`, text, and what is made of these can be keys".into(),
    }
}

/// What can be the key instead of a value of the type `ty`. `is_from_here` is true if that can be a field without `pub`.
fn key_instead(registry: &TypeRegistry, ty: &Type, why: WhyNoKey, is_from_here: bool) -> Option<Instead> {
    let instead = |what: &str, key: &str, code: Option<&str>| {
        Some(Instead { what: what.to_string(), key: key.to_string(), code: code.map(str::to_string) })
    };
    let is_key = |ty: &Type| !ty.is_error() && registry.no_key(ty).is_none();
    match ty {
        Type::Struct(_) if why == WhyNoKey::Limit => None,
        Type::Struct(name) | Type::Enum(name) => {
            let (each, value) = (format!("each `{}`", short(name)), variable_for(short(name)));
            let field = registry.structs.get(name).and_then(|def| {
                let is_only = def.fields.len() == 1;
                let fits = |(field, ty, _): &&(String, Type, Span)| {
                    let is_private = !is_from_here && registry.private.contains_key(&format!("{}.{field}", registry.declared_name(name)));
                    (is_only || field == "id") && is_key(ty) && !is_private
                };
                def.fields.iter().find(fits)
            });
            Some(if let Some((field, key, _)) = field {
                Instead {
                    what: format!("the `{field}` of {each}"),
                    key: key.to_string(),
                    code: Some(format!("{value}.{field}")),
                }
            } else if why != WhyNoKey::OwnEquals && says_everything(registry, ty, 0) {
                Instead { what: format!("the text of {each}"), key: "str".into(), code: Some(format!("f\"{{{value}}}\"")) }
            } else {
                Instead { what: format!("a number for {each}"), key: "int".into(), code: None }
            })
        }
        Type::Float(_) => instead("a whole number, such as hundredths,", "int", Some("(x * 100.0).round() as int")),
        Type::List(_) | Type::Array(..) => {
            let text = says_everything(registry, ty, 0).then(|| instead("the text of the list", "str", Some("f\"{list}\"")));
            text.unwrap_or_else(|| instead("a number for each list", "int", None))
        }
        Type::Map(..) => instead("a name or a number for each map", "str", None),
        Type::Fn(_) => instead("a name for each function", "str", None),
        Type::Ref { inner, .. } if is_key(inner) => instead("the value itself", &inner.to_string(), None),
        Type::Ref { inner, .. } | Type::Optional(inner) => key_instead(registry, inner, why, is_from_here),
        _ => None,
    }
}

/// Whether two different values of this type never have the same text. A type with a text of its own can leave something out,
/// and a map has no order.
fn says_everything(registry: &TypeRegistry, ty: &Type, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let all = |mut types: Box<dyn Iterator<Item = &Type> + '_>| types.all(|ty| says_everything(registry, ty, depth + 1));
    match ty {
        Type::Int(_) | Type::Float(_) | Type::Bool | Type::Char | Type::Str | Type::StrView => true,
        Type::List(item) | Type::Array(item, _) => all(Box::new(std::iter::once(&**item))),
        // Of these, a text only says that there is something: `both(..)`.
        Type::Struct(name) if registry.has_unknown_parts(name) => false,
        Type::Struct(name) => registry.structs.get(name).is_some_and(|def| {
            registry.own_string(name).is_none() && all(Box::new(def.fields.iter().map(|(_, ty, _)| ty)))
        }),
        Type::Enum(name) => registry.enums.get(name).is_some_and(|def| {
            let fields = def.variants.iter().flat_map(|variant| variant.fields.iter().map(|(_, ty, _)| ty));
            registry.own_string(name).is_none() && all(Box::new(fields))
        }),
        _ => false,
    }
}

/// A name for a variable with a value of this type: `http_user` for `HttpUser`.
fn variable_for(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && out.ends_with(|before: char| before.is_ascii_lowercase()) {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    let is_word = TokenKind::keyword(&out).is_some();
    if is_word || out.is_empty() { "it".to_string() } else { out }
}
