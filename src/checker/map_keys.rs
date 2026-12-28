//! What to say about a type that can't be the key of a map: why not, and what to write instead.

use super::wording::short;
use crate::ast::{TypeExpr, TypeKind};
use crate::names::module_of;
use crate::span::{Diagnostic, Span};
use crate::token::TokenKind;
use crate::types::{NoKey, PartOfKey, Type, TypeRegistry, WhyNoKey};

/// What a set keeps for each of its values, which are the keys of a map.
const IN_SET: &str = "std/collections::Nothing";

/// Reports the maps in `ty` whose key is made of others and can't be one. All types have to be known. `written` is how the
/// type stands in the program, so that the error can point at the key.
pub(super) fn check_map_keys(registry: &TypeRegistry, ty: &Type, written: &TypeExpr, diagnostics: &mut Vec<Diagnostic>) {
    let mut found = Vec::new();
    wrong_keys_in(registry, ty, Some(written), written.span, &mut found);
    diagnostics.extend(found.into_iter().map(|wrong| {
        wrong_map_key(registry, &wrong.key, value_to_show(&wrong.value, wrong.value_at), wrong.at)
    }));
}

/// A map in a type whose key can't be one.
struct WrongKey {
    key: Type,
    value: Type,
    at: Span,
    /// Where the type of the values is written, if it is.
    value_at: Option<Span>,
}

fn wrong_keys_in(registry: &TypeRegistry, ty: &Type, written: Option<&TypeExpr>, at: Span, found: &mut Vec<WrongKey>) {
    let at = written.map_or(at, |written| written.span);
    let kind = written.map(|written| &written.kind);
    let mut go = |ty: &Type, written: Option<&TypeExpr>| wrong_keys_in(registry, ty, written, at, found);
    match ty {
        Type::Map(key, value) => {
            let parts = if let Some(TypeKind::Map(key, value)) = kind { Some((&**key, &**value)) } else { None };
            go(key, parts.map(|parts| parts.0));
            go(value, parts.map(|parts| parts.1));
            if key.is_made_of_keys() && registry.no_key(key).is_some() {
                found.push(WrongKey {
                    key: (**key).clone(),
                    value: (**value).clone(),
                    at: parts.map_or(at, |parts| parts.0.span),
                    value_at: parts.map(|parts| parts.1.span),
                });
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
    // The place of a set is in the library.
    let at = if is_set { Span::default() } else { span };
    let found = registry.no_key(ty).unwrap_or(NoKey { ty: ty.clone(), why: WhyNoKey::Kind, fields: Vec::new() });
    let write = impl_to_write(registry, ty, at).filter(|_| found.why != WhyNoKey::Limit);
    let instead = key_instead(registry, ty, found.why, at, None).filter(|_| write.is_none());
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
    let error = Diagnostic::error(format!("`{ty}` cannot be used {what}"), span).with_code("map-key-type");
    with_way(error, &found, 0).with_note(why_no_key(&found)).with_some_help(write.or(help))
}

/// Adds where the part is that can't be a key, without the first `known` steps to it.
pub(super) fn with_way(error: Diagnostic, found: &NoKey, known: usize) -> Diagnostic {
    let Some([.., last]) = found.fields.get(known..) else { return error };
    let way: Vec<&str> = found.fields[known..].iter().map(|field| field.name.as_str()).collect();
    let does = match last.part {
        PartOfKey::Field => "is a",
        PartOfKey::Variant => "has a",
        PartOfKey::Key => "gives",
    };
    error.with_label(last.at, format!("`{}` {does} `{}`", way.join("."), last.ty))
}

/// The help with an `impl Hashable` for the struct `ty`. It has to stand next to the type, so this is only for a type in the
/// file of the key at `at`, and for one in the main file if nobody knows where the key is.
fn impl_to_write(registry: &TypeRegistry, ty: &Type, at: Span) -> Option<String> {
    let Type::Struct(name) = ty else { return None };
    let place = registry.type_places.get(name).filter(|_| !registry.own_keys.contains_key(name))?;
    let is_here = if at == Span::default() { module_of(name).is_empty() } else { registry.are_in_one_file(*place, at) };
    key_to_write(registry, ty).filter(|_| is_here)
}

/// The help with an `impl Hashable` for the struct `ty`, if one of its fields can be the key.
pub(super) fn key_to_write(registry: &TypeRegistry, ty: &Type) -> Option<String> {
    let (field, function) = key_of_field(registry, ty)?;
    // Only an `id` surely tells two values apart. Another field is just one of those that can count.
    let example = if field == "id" { String::new() } else { format!(", for example only `{field}`") };
    let name = short(TypeRegistry::named(ty)?);
    Some(format!("say what counts{example}: `impl Hashable for {name} {{ {function} }}`"))
}

/// The `key` of a struct for its field `id`, or for the first field that can be a key, and the name of this field. None for a
/// union of C, where nobody knows which field has a value.
pub(super) fn key_of_field<'r>(registry: &'r TypeRegistry, ty: &Type) -> Option<(&'r str, String)> {
    let Type::Struct(name) = ty else { return None };
    if registry.is_c_union(name) {
        return None;
    }
    let fields = &registry.structs.get(name)?.fields;
    let is_key = |(_, ty, _): &&(String, Type, Span)| !ty.is_error() && registry.no_key(ty).is_none();
    let id = fields.iter().find(|(field, ..)| field == "id").filter(is_key);
    let (field, ty, _) = id.or_else(|| fields.iter().find(is_key))?;
    let (gives, value) = match ty {
        Type::Str => ("&str".to_string(), format!("&self.{field}")),
        ty if ty.is_made_of_keys() => (format!("&{}", short(&ty.to_string())), format!("&self.{field}")),
        ty => (ty.to_string(), format!("self.{field}")),
    };
    Some((field, format!("fn key(&self) -> {gives} {{ return {value} }}")))
}

/// The type of the values of a map for the help above, or None if it can't be repeated: another module can have another name for
/// it here. `written` is where it is written.
pub(super) fn value_to_show(ty: &Type, written: Option<Span>) -> Option<&Type> {
    let text = ty.to_string();
    let is_same = |written: Span| !written.is_hidden() && written.end - written.start == text.replace("::", ".").len();
    let is_set = matches!(ty, Type::Struct(name) if name == IN_SET);
    (is_set || !text.contains("::") || written.is_some_and(is_same)).then_some(ty)
}

/// What can be the key instead.
pub(super) struct Instead {
    /// In words: "the `id` of each `User`".
    pub(super) what: String,
    /// The type of the key.
    pub(super) key: String,
    /// How to get it.
    pub(super) code: Option<String>,
}

/// Why no value of the type in `found` can be a key or a part of one.
pub(super) fn why_no_key(found: &NoKey) -> String {
    let ty = &found.ty;
    match (found.why, ty) {
        (WhyNoKey::ContainsItself, _) => format!("a `{ty}` can have another `{ty}` inside, and such a type can't be a key"),
        (WhyNoKey::OwnEquals, _) => format!("`{ty}` has its own `equals`, and a map can't know which fields that looks at"),
        (WhyNoKey::KeyGivesItself, _) => format!("the `key` of `{ty}` gives another `{ty}` again"),
        (WhyNoKey::UnknownParts, _) => format!("only C knows everything that is in a `{ty}`"),
        (WhyNoKey::Limit, _) => format!("a `{ty}` can be of any type, also of one that can't be a key"),
        (_, Type::Float(_)) => {
            "decimal numbers can be a tiny bit apart, as `0.1 + 0.2` and `0.3` are, so a map couldn't find its keys again".into()
        }
        (_, ty) if matches!(ty.behind_pointers(), Type::List(_)) => {
            "a list can't be a key or a part of one, but an array such as `[int; 3]` can".into()
        }
        (_, Type::Map(..)) => "a map has no order, so two maps with the same entries can look different".into(),
        (_, Type::Fn(_)) => "there is no way to tell whether two functions do the same".into(),
        (_, Type::Ref { .. }) => "a key can't be a pointer or have one inside, except for `&str`".into(),
        _ => "only whole numbers, `bool`, `char`, text, and what is made of these can be keys".into(),
    }
}

/// What can be the key instead of a value of the type `ty`. That can only be a field without `pub` in the file of the type itself.
/// `at` is where the key is written, and `value` is the code that gives the value there. Without it, the code gets a name that fits.
pub(super) fn key_instead(registry: &TypeRegistry, ty: &Type, why: WhyNoKey, at: Span, value: Option<&str>) -> Option<Instead> {
    let instead = |what: &str, key: &str, code: Option<String>| Some(Instead { what: what.to_string(), key: key.to_string(), code });
    let is_key = |ty: &Type| !ty.is_error() && registry.no_key(ty).is_none();
    match ty {
        _ if why == WhyNoKey::Limit => None,
        Type::Struct(name) | Type::Enum(name) => {
            let each = format!("each `{}`", short(name));
            let value = value.map_or_else(|| variable_for(short(name)), str::to_string);
            let field = registry.structs.get(name).and_then(|def| {
                let is_only = def.fields.len() == 1;
                let fits = |(field, ty, _): &&(String, Type, Span)| {
                    let declared = registry.declared_name(name);
                    let place = registry.private.get(&format!("{declared}.{field}"));
                    let is_private = place.is_some_and(|place| !module_of(declared).is_empty() && !registry.are_in_one_file(*place, at));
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
        Type::Float(_) => {
            let code = format!("({} * 100.0).round() as int", value.unwrap_or("x"));
            instead("a whole number, such as hundredths,", "int", Some(code))
        }
        Type::List(_) | Type::Array(..) => {
            let code = || format!("f\"{{{}}}\"", value.unwrap_or("list"));
            let text = says_everything(registry, ty, 0).then(|| instead("the text of the list", "str", Some(code())));
            text.unwrap_or_else(|| instead("a number for each list", "int", None))
        }
        Type::Map(..) => instead("a name or a number for each map", "str", None),
        Type::Fn(_) => instead("a name for each function", "str", None),
        Type::Ref { inner, .. } if is_key(inner) => instead("the value itself", &inner.to_string(), None),
        Type::Ref { inner, .. } | Type::Optional(inner) => key_instead(registry, inner, why, at, value),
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
    let name = name.split('[').next().unwrap_or(name);
    let mut out = String::new();
    let mut before = '_';
    for (i, c) in name.char_indices() {
        // `HTTPUser` has two words, too.
        let starts_word = !before.is_ascii_uppercase() || name[i + c.len_utf8()..].starts_with(|next: char| next.is_ascii_lowercase());
        if c.is_ascii_uppercase() && before != '_' && starts_word {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
        before = c;
    }
    let is_word = TokenKind::keyword(&out).is_some();
    if is_word || out.is_empty() { "it".to_string() } else { out }
}
