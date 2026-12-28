//! What to say about a type that can't be the key of a map: why not, and what to write instead.

use super::wording::short;
use crate::names::module_of;
use crate::span::{Diagnostic, Span};
use crate::token::TokenKind;
use crate::types::{Type, TypeRegistry};

/// What a set keeps for each of its values, which are the keys of a map.
const IN_SET: &str = "std/collections::Nothing";

/// The mistake of a map with keys of the type `ty`. `value` is what the map keeps for each of them, where that is known.
pub(super) fn wrong_map_key(registry: &TypeRegistry, ty: &Type, value: Option<&Type>, span: Span) -> Diagnostic {
    let is_set = matches!(value, Some(Type::Struct(name)) if name == IN_SET);
    // The place of a set is in the library.
    let (why, instead) = key_reason(registry, ty, if is_set { Span::default() } else { span });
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
    Diagnostic::error(format!("`{ty}` cannot be used {what}"), span)
        .with_code("map-key-type")
        .with_note(why)
        .with_some_help(help)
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
    what: String,
    /// The type of the key.
    key: String,
    /// How to get it.
    code: Option<String>,
}

/// Why a value of the type `ty` can't be a key, and what can be the key instead. That can only be a field without `pub` in the
/// file of the type itself. `at` is where the key is written.
pub(super) fn key_reason(registry: &TypeRegistry, ty: &Type, at: Span) -> (String, Option<Instead>) {
    let instead = |what: &str, key: &str, code: Option<&str>| {
        Some(Instead { what: what.to_string(), key: key.to_string(), code: code.map(str::to_string) })
    };
    match ty {
        Type::Struct(name) | Type::Enum(name) => {
            let why = "structs and enums can't be keys yet, only whole numbers, `bool`, `char` and text can";
            let (each, value) = (format!("each `{}`", short(name)), variable_for(short(name)));
            let field = registry.structs.get(name).and_then(|def| {
                let is_only = def.fields.len() == 1;
                let fits = |(field, ty, _): &&(String, Type, Span)| {
                    let declared = registry.declared_name(name);
                    let place = registry.private.get(&format!("{declared}.{field}"));
                    let is_private = place.is_some_and(|place| !module_of(declared).is_empty() && !registry.are_in_one_file(*place, at));
                    (is_only || field == "id") && ty.is_valid_map_key() && !ty.is_error() && !is_private
                };
                def.fields.iter().find(fits)
            });
            let instead = if let Some((field, key, _)) = field {
                Instead {
                    what: format!("the `{field}` of {each}"),
                    key: key.to_string(),
                    code: Some(format!("{value}.{field}")),
                }
            } else if says_everything(registry, ty, 0) {
                Instead { what: format!("the text of {each}"), key: "str".into(), code: Some(format!("f\"{{{value}}}\"")) }
            } else {
                Instead { what: format!("a number for {each}"), key: "int".into(), code: None }
            };
            (why.into(), Some(instead))
        }
        Type::Float(_) => (
            "decimal numbers can be a tiny bit apart, as `0.1 + 0.2` and `0.3` are, so a map couldn't find its keys again".into(),
            instead("a whole number, such as hundredths,", "int", Some("(x * 100.0).round() as int")),
        ),
        Type::List(_) | Type::Array(..) => {
            let why = "a list can't be a key, only whole numbers, `bool`, `char` and text can";
            let text = says_everything(registry, ty, 0).then(|| instead("the text of the list", "str", Some("f\"{list}\"")));
            (why.into(), text.unwrap_or_else(|| instead("a number for each list", "int", None)))
        }
        Type::Map(..) => (
            "a map has no order, so two maps with the same entries can look different".into(),
            instead("a name or a number for each map", "str", None),
        ),
        Type::Fn(_) => (
            "there is no way to tell whether two functions do the same".into(),
            instead("a name for each function", "str", None),
        ),
        Type::Optional(inner) if inner.is_valid_map_key() => (
            "`none` can't be a key".into(),
            instead("a key that is always there", &inner.to_string(), None),
        ),
        Type::Ref { inner, .. } if inner.is_valid_map_key() => (
            "the keys of a map can't be pointers, except for `&str`".into(),
            instead("the value itself", &inner.to_string(), None),
        ),
        Type::Ref { inner, .. } => key_reason(registry, inner, at),
        _ => ("only whole numbers, `bool`, `char` and text can be keys".into(), None),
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
