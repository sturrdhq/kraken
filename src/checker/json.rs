//! JSON for any type: `json.parse`, `json.stringify` and `json.pretty` of `std/json`.
//!
//! The library has the generic functions, and this makes the bodies of their versions. For `User`, the version
//! of `read_value` reads the fields one after the other, and the version of `write_value` writes them. Both are
//! Kraken code that could also be written by hand, so the checks for moves, borrows and closing are the usual
//! ones, and nothing about the type is left to find out while the program runs.
//!
//! The code is written as text and parsed. `T0`, `T1` and so on stand for the types in it.

mod value;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use super::generics::{Substitute, walk_type};
use super::resolve_type_with_registry;
use crate::ast::{Block, Expr, ExprKind, Item, Node, Param, TypeExpr, in_expr};
use crate::lexer;
use crate::names::module_of;
use crate::parser;
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};
use crate::types::{
    CODABLE, DECODABLE, ENCODABLE, EachMember, FloatType, HasTrait, IntType, Limit, OwnForm, OwnHalf, OwnJson, Type, TypeRegistry,
    VariantDef,
};

pub(super) const JSON: &str = "std/json::Json";
/// The functions and types of the library that the code uses by their own names.
const OF_LIBRARY: [&str; 52] = [
    "Json",
    "Items",
    "Members",
    "skip_items",
    "skip_members",
    "reader",
    "read_value",
    "any_value",
    "write_value",
    "pretty_value",
    "read_variant",
    "write_variant",
    "pretty_variant",
    "write_compact",
    "write_pretty",
    "line_of",
    "near_line_of",
    "add_far",
    "write_num",
    "write_num32",
    "write_text",
    "write_character",
    "whole_name",
    "too_deep",
    "is_blank",
    "take_value",
    "copy_value",
    "object_of",
    "member_of",
    "array_of",
    "null_of",
    "no_json",
    "some_json",
    "json_list",
    "json_part",
    "json_values",
    "member_list",
    "member_part",
    "member_values",
    "bool_of",
    "letter_of",
    "text_of",
    "int_of",
    "u64_of",
    "i128_of",
    "u128_of",
    "num_of",
    "num32_of",
    "room_of",
    "list_room",
    "fit_text",
    "fit_open",
];
/// What the name of an `encode` or `decode` starts with in the code. See `Code::own`.
const OWN: &str = "own_";
/// The start of the names that stand for default values.
const DEFAULT: &str = "default_";
/// Before the name of a variant in an arm, as in `arm_Circle(f0) { .. }`. Without it, nobody could tell it from a variable.
const ARM: &str = "arm_";
/// The bits of one `seen`.
const MARKS: usize = 64;
/// An array with more items than this can only be read if the items are numbers, characters or `bool`.
const MOST_ITEMS: usize = 32;
/// A `when` over more names than this looks at their lengths first.
const MOST_NAMES: usize = 8;
/// How many values can be inside each other when a type that contains itself is written. The smallest stack is
/// 8 MB. In a release build, it has room for 60,000 levels of a struct with 17 fields that are lists and maps.
const MOST_LEVELS: usize = 5000;
/// The name in JSON that says which variant an object is.
const TYPE: &str = "type";
/// The name in JSON of the values in a variant that have no name in the program.
const VALUE: &str = "value";
/// A message names at most so many variants.
const MOST_VARIANTS: usize = 8;
/// An enum with more values than this in all its variants has a function for each variant. In a debug build, a function has a
/// place on the stack for each of its variables: about 300 bytes for a value here. A value inside of another one needs all
/// of that again, and there can be 128 levels in a text. In one function, the program is smaller.
const MOST_IN_ONE: usize = 32;
/// A text never starts with more bytes than this for its type, and as many for each list in it.
const MOST_ROOM: usize = 1 << 20;
/// Only so many items of a list count for the memory at the start.
const MOST_44ED: usize = 8192;

/// A function of the library whose body is made here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Made {
    Parse,
    Read,
    ReadName,
    /// How much memory a text starts with.
    Room,
    /// Whether it gives some of it back.
    Fit,
    Write,
    WritePretty,
    /// A value as a `Json`: taken apart, or only read.
    Take,
    Copy,
    /// A value as a name in an object.
    Name,
    /// These are for one variant of an enum.
    ReadVariant,
    WriteVariant,
    PrettyVariant,
}

impl Made {
    pub(super) fn of(template: &str) -> Option<Self> {
        Some(match template.strip_prefix("std/json::")? {
            "parse" => Self::Parse,
            "read_value" => Self::Read,
            "read_name" => Self::ReadName,
            "room_for" => Self::Room,
            "fit_for" => Self::Fit,
            "write_value" => Self::Write,
            "pretty_value" => Self::WritePretty,
            "take_value" => Self::Take,
            "copy_value" => Self::Copy,
            "name_of" => Self::Name,
            "read_variant" => Self::ReadVariant,
            "write_variant" => Self::WriteVariant,
            "pretty_variant" => Self::PrettyVariant,
            _ => return None,
        })
    }

    pub(super) fn way(self) -> Way {
        match self {
            Self::Parse | Self::Read | Self::ReadName | Self::ReadVariant => Way::Read,
            Self::Room | Self::Fit | Self::Write | Self::WritePretty | Self::WriteVariant | Self::PrettyVariant => Way::Write,
            Self::Take | Self::Copy | Self::Name => Way::Write,
        }
    }
}

/// What `function` can call without a word about it in the library, because its body is made here.
pub(super) fn calls_in_made(function: &str) -> impl Iterator<Item = String> {
    Made::of(function).into_iter().flat_map(|_| OF_LIBRARY).filter_map(of_library)
}

/// Whether a value is read or written. Some types can only be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Way {
    Read,
    Write,
}

impl Way {
    /// For a function that the user calls.
    pub(super) fn of(template: &str) -> Option<Self> {
        Some(match template {
            "std/json::parse" => Self::Read,
            "std/json::stringify" | "std/json::pretty" | "std/json::value_of" | "std/json::copy_of" => Self::Write,
            _ => return None,
        })
    }
}

impl OwnJson {
    pub(super) fn half(&self, way: Way) -> Option<&OwnHalf> {
        if way == Way::Write { self.encode.as_ref() } else { self.decode.as_ref() }
    }

    pub(super) fn half_mut(&mut self, way: Way) -> &mut Option<OwnHalf> {
        if way == Way::Write { &mut self.encode } else { &mut self.decode }
    }
}

/// A field of a struct, and what `fields()` says about it. Or a field of a variant.
struct Member<'r> {
    field: &'r str,
    ty: &'r Type,
    /// The types of the other values, if this is a list of all the values without a name in a variant.
    others: Vec<&'r Type>,
    at: Span,
    /// Its name in JSON.
    name: &'r str,
    is_omitted: bool,
    leave_out: LeaveOut,
    /// What it is if a text doesn't have it. If `fields()` leaves out some values, a missing one is one of those instead.
    default: Option<&'r Expr>,
    /// The module of `fields()`.
    module: &'r str,
}

/// When a field isn't written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeaveOut {
    Never,
    IfNone,
    IfEmpty,
}

impl Member<'_> {
    /// True if a text without this field is wrong.
    fn is_needed(&self) -> bool {
        self.leave_out != LeaveOut::IfEmpty && self.default.is_none() && (self.is_list() || !matches!(self.ty, Type::Optional(_)))
    }

    /// True for several values without a name.
    fn is_list(&self) -> bool {
        !self.others.is_empty()
    }

    /// The types of the values in it.
    fn types(&self) -> impl Iterator<Item = &Type> {
        std::iter::once(self.ty).chain(self.others.iter().copied())
    }
}

/// A variant of an enum.
struct Variant<'r> {
    declared: &'r str,
    /// Its name in JSON.
    name: &'r str,
    /// The values without a name are together one member, which stands where the first of them does.
    members: Vec<Member<'r>>,
    /// For each value in the program, its member and its place there.
    places: Vec<(usize, usize)>,
    has_unnamed: bool,
}

/// The variants of the enum `name`, in their order.
fn variants<'r>(registry: &'r TypeRegistry, name: &str) -> Vec<Variant<'r>> {
    let said = registry.json_fields.get(registry.declared_name(name));
    let all = registry.enums.get(name).into_iter().flat_map(|def| &def.variants);
    let variant = |def: &'r VariantDef| {
        let mut members: Vec<Member> = Vec::new();
        let mut places = Vec::new();
        let mut without_name = None;
        for (field, ty, at) in &def.fields {
            if let (None, Some(i)) = (field, without_name) {
                let list: &mut Member = &mut members[i];
                list.others.push(ty);
                places.push((i, list.others.len()));
                continue;
            }
            if field.is_none() {
                without_name = Some(members.len());
            }
            let name = field.as_deref().unwrap_or(VALUE);
            places.push((members.len(), 0));
            let leave_out = LeaveOut::Never;
            members.push(Member { field: name, ty, others: Vec::new(), at: *at, name, is_omitted: false, leave_out, default: None, module: "" });
        }
        let one = said.and_then(|said| said.fields.get(&def.name));
        let name = one.and_then(|one| one.name.as_deref()).unwrap_or(&def.name);
        Variant { declared: &def.name, name, members, places, has_unnamed: without_name.is_some() }
    };
    all.map(variant).collect()
}

/// True if each variant with values gets its own function.
fn is_split(all: &[Variant]) -> bool {
    all.iter().map(|variant| variant.places.len()).sum::<usize>() > MOST_IN_ONE
}

/// True for an enum whose variants are only names. Then each one is a text in JSON.
fn is_only_names(registry: &TypeRegistry, name: &str) -> bool {
    registry.enums.get(name).is_some_and(|def| def.variants.iter().all(|variant| variant.fields.is_empty()))
}

/// The fields of the struct `name`, in their order.
fn members<'r>(registry: &'r TypeRegistry, name: &str) -> Vec<Member<'r>> {
    let said = registry.json_fields.get(registry.declared_name(name));
    let module = said.map_or("", |said| said.module.as_str());
    let fields = registry.structs.get(name).into_iter().flat_map(|def| &def.fields);
    let member = |(field, ty, at): &'r (String, Type, Span)| {
        let one = said.and_then(|said| said.fields.get(field));
        let leave_out = match one {
            Some(one) if one.omit_empty && can_be_empty(registry, ty, module) => LeaveOut::IfEmpty,
            Some(one) if one.omit_none && can_be_none(ty) => LeaveOut::IfNone,
            _ => LeaveOut::Never,
        };
        let name = one.and_then(|one| one.name.as_deref()).unwrap_or(field);
        let default = registry.defaults.get(at).and_then(Option::as_ref).filter(|_| leave_out == LeaveOut::Never);
        Member { field, ty, others: Vec::new(), at: *at, name, is_omitted: one.is_some_and(|one| one.omit), leave_out, default, module }
    };
    fields.map(member).collect()
}

/// True for the types where `OmitEmpty` leaves out some values. `module` is the one that says `OmitEmpty`.
fn can_be_empty(registry: &TypeRegistry, ty: &Type, module: &str) -> bool {
    match ty {
        Type::Str | Type::StrView | Type::List(_) | Type::Map(..) | Type::Optional(_) => true,
        Type::Ref { inner, .. } => can_be_empty(registry, inner, module),
        Type::Struct(name) => has_empty(registry, registry.declared_name(name), module),
        _ => is_json(ty),
    }
}

/// True for a struct with a `new` and an `is_empty` that `module` can call.
pub(super) fn has_empty(registry: &TypeRegistry, name: &str, module: &str) -> bool {
    registry.can_be_empty.get(name).is_some_and(|is_public| *is_public || module_of(name) == module)
}

/// True for an optional, and for a pointer to one.
fn can_be_none(ty: &Type) -> bool {
    match ty {
        Type::Optional(_) => true,
        Type::Ref { inner, .. } => can_be_none(inner),
        _ => false,
    }
}

/// What a type with its own `encode` or `decode` is in JSON.
enum Shape {
    Value(Type),
    Items(Type),
    Members { key: Type, value: Type, each: EachMember },
}

impl Shape {
    fn types(&self) -> Vec<&Type> {
        match self {
            Self::Value(ty) | Self::Items(ty) => vec![ty],
            Self::Members { key, value, .. } => vec![key, value],
        }
    }
}

/// What an `impl` says about a type and one of the two ways.
enum Own<'r> {
    By(&'r OwnHalf, Shape),
    /// It is only written, or only read.
    OnlyOther,
    /// It has a mistake, which is reported there.
    Wrong,
}

/// None for a type that is read and written field by field.
fn own<'r>(registry: &'r TypeRegistry, name: &str, way: Way) -> Option<Own<'r>> {
    let own = registry.own_json.get(registry.declared_name(name))?;
    let Some(half) = own.half(way) else { return Some(Own::OnlyOther) };
    let Some(form) = &half.form else { return Some(Own::Wrong) };
    let known = |ty: &TypeExpr| resolve_type_with_registry(registry, &for_version(registry, name, &half.params, ty), false, &mut Vec::new());
    let shape = match form {
        OwnForm::Value(ty) => Shape::Value(known(ty)),
        OwnForm::Items(item) => Shape::Items(known(item)),
        OwnForm::Members { key, value, each } => {
            Shape::Members { key: known(key), value: known(value), each: *each }
        }
    };
    Some(Own::By(half, shape))
}

/// A type in an `impl` as it is for `name`. `params` is what the `impl` calls the types in the brackets.
pub(crate) fn type_in_impl(registry: &TypeRegistry, name: &str, params: &[String], ty: &TypeExpr) -> Type {
    resolve_type_with_registry(registry, &for_version(registry, name, params, ty), false, &mut Vec::new())
}

/// The same as it would be written there. `name` can be one version of a generic type.
fn for_version(registry: &TypeRegistry, name: &str, params: &[String], ty: &TypeExpr) -> TypeExpr {
    let args = registry.instances.get(name).map(|(_, args)| args.as_slice()).unwrap_or_default();
    let env: HashMap<String, Type> = params.iter().cloned().zip(args.iter().cloned()).collect();
    let mut ty = ty.clone();
    walk_type(&mut ty, &mut Substitute(&env));
    ty
}

/// The types that `encode` gives and `decode` takes somewhere in `ty`, as far as they aren't written out yet.
pub(super) fn unknown_types(registry: &TypeRegistry, ty: &Type, way: Way) -> Vec<TypeExpr> {
    let mut unknown = Vec::new();
    if registry.own_json.is_empty() {
        return unknown;
    }
    each_type(registry, ty, way, &mut |name| {
        if let Some(Own::By(half, shape)) = own(registry, name, way) {
            let written = half.form.iter().flat_map(OwnForm::types);
            let all = written.zip(shape.types()).filter(|(_, ty)| ty.is_error());
            unknown.extend(all.map(|(written, _)| for_version(registry, name, &half.params, written)));
        }
    });
    unknown
}

/// `name` as it stands between the quotes in JSON, in the way that `write_text` writes it.
fn escaped(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c < ' ' => write!(out, "\\u{:04x}", u32::from(c)).expect("a string"),
            c => out.push(c),
        }
    }
    out
}

/// What `ty` points to, and its place instead of the pointer's.
fn behind<'t>(mut ty: &'t Type, place: &mut String) -> &'t Type {
    while let Type::Ref { inner, .. } = ty {
        *place = format!("(*{place})");
        ty = inner;
    }
    ty
}

/// Whether the JSON for `ty` can have a list, a map or a `Json` in it, so that it can be much longer than usual. `seen` has the
/// names of the types that were looked at already.
fn has_list(registry: &TypeRegistry, ty: &Type, seen: &mut HashSet<String>) -> bool {
    match ty {
        Type::Bool | Type::Int(_) | Type::Float(_) | Type::Char | Type::Str | Type::StrView => false,
        Type::Enum(_) if is_json(ty) => true,
        Type::Array(of, _) | Type::Ref { inner: of, .. } | Type::Optional(of) => has_list(registry, of, seen),
        Type::Struct(name) | Type::Enum(name) => {
            if !seen.insert(name.clone()) {
                return false;
            }
            match own(registry, name, Way::Write) {
                Some(Own::By(_, Shape::Value(of))) => has_list(registry, &of, seen),
                Some(_) => true,
                None if matches!(ty, Type::Struct(_)) => {
                    members(registry, name).iter().any(|member| !member.is_omitted && has_list(registry, member.ty, seen))
                }
                None => variants(registry, name)
                    .iter()
                    .any(|variant| variant.members.iter().any(|member| member.types().any(|ty| has_list(registry, ty, seen)))),
            }
        }
        _ => true,
    }
}

/// How long the JSON for a value of the type `ty` usually is, on one line: a whole number has 5 digits, or 3 if it is one byte,
/// a text 8 letters, a list or map 8 characters inside, and an enum the average of its variants. What can be left out isn't
/// there.
/// `known` has the types that are done, and 0 for one that is still being worked out, because it contains itself.
pub(super) fn usual_length(registry: &TypeRegistry, ty: &Type, known: &mut HashMap<String, usize>) -> usize {
    let brackets = "[]".len();
    let named = |member: &Member, value: usize| escaped(member.name).len() + "\"\":".len() + value;
    let with_commas = |all: Vec<usize>| all.iter().fold(all.len().saturating_sub(1), |sum, one| sum.saturating_add(*one));
    let average = |all: Vec<usize>| all.iter().fold(0, |sum: usize, one| sum.saturating_add(*one)) / all.len().max(1);
    match ty {
        Type::Bool => "false".len(),
        Type::Int(int) if int.bits() == 8 => "123".len(),
        Type::Int(_) => "12345".len(),
        Type::Float(_) => "12.3456".len(),
        Type::Char => "\"a\"".len(),
        Type::Enum(_) if is_json(ty) => "null".len(),
        Type::Array(_, 0) => brackets,
        Type::Str | Type::StrView | Type::List(_) | Type::Map(..) => "\"abcdefgh\"".len(),
        Type::Array(item, many) => usual_length(registry, item, known).saturating_add(1).saturating_mul(*many).saturating_add(1),
        Type::Ref { inner, .. } => usual_length(registry, inner, known),
        Type::Optional(inner) => usual_length(registry, inner, known).min("null".len()),
        Type::Struct(name) | Type::Enum(name) => {
            if let Some(done) = known.get(name) {
                return *done;
            }
            known.insert(name.clone(), 0);
            let length = match own(registry, name, Way::Write) {
                Some(Own::By(_, Shape::Value(of))) => usual_length(registry, &of, known),
                Some(Own::By(_, Shape::Items(_) | Shape::Members { .. })) => "[12345678]".len(),
                Some(Own::OnlyOther | Own::Wrong) => 0,
                None if matches!(ty, Type::Struct(_)) => {
                    let mut all = members(registry, name);
                    all.retain(|member| !member.is_omitted && member.leave_out == LeaveOut::Never);
                    let all = all.iter().map(|member| named(member, usual_length(registry, member.ty, known))).collect();
                    with_commas(all).saturating_add(brackets)
                }
                None if is_only_names(registry, name) => {
                    average(variants(registry, name).iter().map(|variant| escaped(variant.name).len() + "\"\"".len()).collect())
                }
                None => {
                    let of_variant = |variant: &Variant| {
                        let kind = escaped(TYPE).len() + "\"\":\"\"".len() + escaped(variant.name).len();
                        let values = variant.members.iter().map(|member| {
                            let all: Vec<usize> = member.types().map(|ty| usual_length(registry, ty, known)).collect();
                            named(member, if member.is_list() { with_commas(all).saturating_add(brackets) } else { all[0] })
                        });
                        with_commas(std::iter::once(kind).chain(values).collect()).saturating_add(brackets)
                    };
                    average(variants(registry, name).iter().map(of_variant).collect())
                }
            };
            known.insert(name.clone(), length);
            length
        }
        _ => 0,
    }
}

/// Why a type has no JSON.
pub(super) struct Problem {
    pub(super) message: String,
    /// The field with the wrong type, and what is wrong with it.
    pub(super) label: Option<(Span, String)>,
    pub(super) help: Option<String>,
    /// The type parameter that would need the limit `Codable`.
    param: Option<Type>,
}

impl Problem {
    /// The error at `at`.
    pub(super) fn error(self, at: Span) -> Diagnostic {
        let found = Diagnostic::error(self.message, at).with_code("no-json").with_some_help(self.help);
        match self.label {
            Some((place, label)) => found.with_label(place, label),
            None => found,
        }
    }
}

/// What the traits `Codable`, `Encodable` and `Decodable` are about. Nothing for every other trait.
pub(super) fn ways_of(of_trait: &str) -> &'static [Way] {
    match of_trait {
        ENCODABLE => &[Way::Write],
        DECODABLE => &[Way::Read],
        CODABLE => &[Way::Read, Way::Write],
        _ => &[],
    }
}

/// Whether a type has the trait `Codable`, or one of its halves. It needs no `impl` for that, JSON only has to be able to
/// read and write it.
pub(crate) fn is_codable(registry: &TypeRegistry, ty: &Type, of_trait: &str, here: &[Limit]) -> HasTrait {
    match ways_of(of_trait).iter().find_map(|way| problem(registry, ty, *way, here)) {
        Some(found) => HasTrait::No { inner: found.param.unwrap_or_else(|| ty.clone()), needs: of_trait.to_string() },
        None if registry.mentions_stand_in(ty) => HasTrait::Open,
        None => HasTrait::Yes,
    }
}

/// True if the traits `known` say together what `of_trait` says: `Codable` is `Encodable` and `Decodable`.
pub(crate) fn has_halves(known: &[&str], of_trait: &str) -> bool {
    let ways = ways_of(of_trait);
    !ways.is_empty() && ways.iter().all(|way| known.iter().any(|name| ways_of(name).contains(way)))
}

/// Finds the first type in `ty` that JSON has nothing for. `here` are the limits of the code around it.
pub(super) fn problem(registry: &TypeRegistry, ty: &Type, way: Way, here: &[Limit]) -> Option<Problem> {
    let mut search = Search { registry, way, here, seen: HashSet::new(), field: None, param: None };
    let (why, help) = search.problem(ty)?;
    let does = if way == Way::Read { "read from JSON" } else { "written as JSON" };
    let (message, label) = match search.field {
        Some((owner, field, span)) => {
            (format!("`{owner}` can't be {does} because of its {field}"), Some((span, why)))
        }
        None => (format!("{why}, so it can't be {does}"), None),
    };
    let help = match &search.param {
        Some(Type::Struct(param)) => {
            // `Codable` is the one to know. With the other half there already, only this one is missing.
            let (half, other) = if way == Way::Read { (DECODABLE, ENCODABLE) } else { (ENCODABLE, DECODABLE) };
            let has_other = here.iter().any(|limit| limit.name == *param && limit.of_trait.as_deref() == Some(other));
            Some(super::limits::one_more(param, if has_other { half } else { CODABLE }, here))
        }
        _ => help.map(str::to_string),
    };
    Some(Problem { message, label, help, param: search.param })
}

/// True for a `Json`, also behind a pointer.
pub(super) fn is_json(ty: &Type) -> bool {
    matches!(ty.behind_pointers(), Type::Enum(name) if name == JSON)
}

struct Search<'r> {
    registry: &'r TypeRegistry,
    way: Way,
    here: &'r [Limit],
    seen: HashSet<String>,
    /// What is being looked at: the struct or the enum, "field `x`" or "variant `X`", and its place.
    field: Option<(String, String, Span)>,
    param: Option<Type>,
}

impl Search<'_> {
    fn problem(&mut self, ty: &Type) -> Option<(String, Option<&'static str>)> {
        let is_read = self.way == Way::Read;
        match ty {
            Type::Int(_) | Type::Float(_) | Type::Char | Type::Bool | Type::Str | Type::Error => None,
            Type::StrView | Type::Ref { .. } if is_read => {
                let help = if *ty == Type::StrView { "use `str`" } else { "use the type without the `&`" };
                Some((format!("a `{ty}` only points at a value"), Some(help)))
            }
            Type::StrView => None,
            Type::Ref { inner, .. } | Type::List(inner) => self.problem(inner),
            Type::Array(inner, len) => {
                if is_read && *len > MOST_ITEMS && zero(inner).is_none() {
                    let why = format!("an array of more than {MOST_ITEMS} `{inner}` can't be filled while it is read");
                    return Some((why, Some("use a list")));
                }
                self.problem(inner)
            }
            Type::Map(key, value) => self.problem_of_name(key, ty).or_else(|| self.problem(value)),
            Type::Optional(inner) => match &**inner {
                Type::Optional(_) => Some((format!("a `{ty}` has two kinds of `none`, and JSON only has `null`"), None)),
                _ => self.problem(inner),
            },
            Type::Enum(name) if name == JSON => None,
            Type::Struct(name) | Type::Enum(name) => {
                if self.registry.stand_ins.contains(name) {
                    let half = if is_read { DECODABLE } else { ENCODABLE };
                    if let HasTrait::No { inner, .. } = self.registry.has_trait(ty, half, self.here) {
                        self.param = Some(inner);
                        return Some((format!("no limit says that a `{ty}` has JSON"), None));
                    }
                    return None;
                }
                if !self.seen.insert(name.clone()) {
                    return None;
                }
                match own(self.registry, name, self.way) {
                    None => {}
                    Some(Own::Wrong) => return None,
                    Some(Own::OnlyOther) => {
                        let (does, help) = match self.way {
                            Way::Read => ("only written: it has an `encode` and no `decode`", "write an `impl Codable` with both"),
                            Way::Write => ("only read: it has a `decode` and no `encode`", "write an `impl Codable` with both"),
                        };
                        return Some((format!("a `{name}` is {does}"), Some(help)));
                    }
                    Some(Own::By(_, shape)) => return self.problem_in(&shape, ty),
                }
                if matches!(ty, Type::Enum(_)) {
                    return self.problem_of_variants(name);
                }
                if let Some(found) = self.of_library(name) {
                    return Some(found);
                }
                if self.registry.is_c_union(name) {
                    let help = "write an `impl Codable` with `encode` and `decode`";
                    return Some((format!("only C knows which field of the union `{name}` is in use"), Some(help)));
                }
                for member in members(self.registry, name) {
                    if member.is_omitted && !is_read {
                        continue;
                    }
                    let outer = self.field.replace((name.clone(), format!("field `{}`", member.field), member.at));
                    if let Some(found) = self.problem(member.ty) {
                        return Some(found);
                    }
                    self.field = outer;
                }
                None
            }
            _ => Some((format!("JSON has nothing for a `{ty}`"), None)),
        }
    }

    /// The same for the variants of the enum `name`.
    fn problem_of_variants(&mut self, name: &str) -> Option<(String, Option<&'static str>)> {
        for variant in variants(self.registry, name) {
            for (i, member) in variant.members.iter().enumerate() {
                let outer = self.field.replace((name.to_string(), format!("variant `{}`", variant.declared), member.at));
                let help = "give the field another name";
                if member.name == TYPE {
                    return Some((format!("in JSON, `{TYPE}` already says which variant it is"), Some(help)));
                }
                // Another name that is there twice is a mistake without JSON too, and has its own error.
                if member.name == VALUE && variant.members[..i].iter().any(|other| other.name == VALUE) && variant.has_unnamed {
                    return Some((format!("in JSON, the values without a name are called `{VALUE}` already"), Some(help)));
                }
                for ty in member.types() {
                    if let Some(found) = self.problem(ty) {
                        return Some(found);
                    }
                }
                self.field = outer;
            }
        }
        None
    }

    /// The same for what the type `ty` is in JSON because of an `impl`.
    fn problem_in(&mut self, shape: &Shape, ty: &Type) -> Option<(String, Option<&'static str>)> {
        match shape {
            // `decode` gets this text before it is gone.
            Shape::Value(Type::StrView) => None,
            Shape::Value(inner) | Shape::Items(inner) => self.problem(inner),
            Shape::Members { key, value, .. } => self.problem_of_name(key, ty).or_else(|| self.problem(value)),
        }
    }

    /// Why `key` can't be a name in the object that `ty` is.
    fn problem_of_name(&self, key: &Type, ty: &Type) -> Option<(String, Option<&'static str>)> {
        let name = if self.way == Way::Write { key.behind_pointers() } else { key };
        match name {
            Type::StrView if self.way == Way::Read => {
                Some((format!("the key of `{ty}` only points at a text"), Some("use `str`")))
            }
            Type::Str | Type::StrView | Type::Error => None,
            Type::Int(_) if !is_large(name) => None,
            Type::Struct(param) if self.registry.stand_ins.contains(param) => None,
            Type::Struct(of) | Type::Enum(of) if is_text(self.registry, of, self.way) => None,
            _ => Some((format!("names in JSON are text, and `{ty}` has a `{name}` as the key"), None)),
        }
    }

    /// Why a type of the library that hides its fields has no JSON, and what to do instead.
    fn of_library(&self, name: &str) -> Option<(String, Option<&'static str>)> {
        let declared = self.registry.declared_name(name);
        let is_private = |field: &str| self.registry.private.contains_key(&format!("{declared}.{field}"));
        if !declared.starts_with("std/") || !self.registry.structs.get(name)?.fields.iter().any(|(f, ..)| is_private(f)) {
            return None;
        }
        let help = match self.way {
            Way::Read => "read the values that it is made from",
            Way::Write => "write only the values from it that you need",
        };
        Some((format!("a `{name}` has no JSON"), Some(help)))
    }
}

/// True for a type whose `encode` gives a text, or whose `decode` takes one, and for an enum that is only names. Also for
/// one with a mistake that is reported already.
fn is_text(registry: &TypeRegistry, name: &str, way: Way) -> bool {
    match own(registry, name, way) {
        Some(Own::By(_, Shape::Value(ty))) => matches!(ty.behind_pointers(), Type::Str | Type::StrView),
        Some(Own::Wrong) => true,
        Some(_) => false,
        None => is_only_names(registry, name) || is_wrong_enum(registry, name),
    }
}

/// Whether a `key` can be a name in an object, although it is no text itself.
pub(super) fn is_name(registry: &TypeRegistry, key: &Type) -> bool {
    match key.behind_pointers() {
        key @ Type::Int(_) => !is_large(key),
        Type::Struct(name) | Type::Enum(name) => is_text(registry, name, Way::Write),
        _ => false,
    }
}

/// True for a number that doesn't fit in an `i64` or a `u64`.
fn is_large(ty: &Type) -> bool {
    matches!(ty, Type::Int(IntType::I128 | IntType::U128))
}

/// JSON for a type with a private field, where the module can't see that field.
pub(super) struct PrivateInJson {
    pub(super) way: Way,
    pub(super) owner: String,
    pub(super) field: String,
    /// The call of `json.parse`, `json.stringify` or `json.pretty`.
    pub(super) call: Span,
}

impl PrivateInJson {
    /// The error at `at`, which is the call itself or the one that leads to it.
    pub(super) fn error(&self, registry: &TypeRegistry, at: Span) -> Diagnostic {
        let Self { way, owner, field, call } = self;
        let key = format!("{}.{field}", registry.declared_name(owner));
        let does = if *way == Way::Read { "read from JSON" } else { "written as JSON" };
        let mut found = Diagnostic::error(format!("`{owner}` can't be {does} here"), at)
            .with_code("private-field-in-json")
            .with_label(registry.private[&key], format!("`{field}` is private"));
        if let Some(said) = registry.json_fields.get(registry.declared_name(owner)) {
            found = found
                .with_label(said.at, format!("`fields` doesn't name `{field}`"))
                .with_help(format!("add `\"{field}\": []` to the list if everybody can see it, or `Field.Omit`"));
        }
        if at == *call { found } else { found.with_label(*call, format!("{does} here")) }
    }
}

/// The structs in `ty` with a private field that nothing opens for JSON, and that field. `fields()` opens the ones that it
/// names, and an own `encode` or `decode` those of its module in whatever it gives or takes.
pub(super) fn private_fields(registry: &TypeRegistry, ty: &Type, way: Way) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut can_open = false;
    each_type(registry, ty, way, &mut |name| {
        let declared = registry.declared_name(name);
        if registry.own_json.contains_key(declared) {
            can_open = true;
            return;
        }
        let said = registry.json_fields.get(declared);
        let fields = registry.structs.get(name).into_iter().flat_map(|def| &def.fields);
        let fields = fields.filter(|(field, _, _)| said.is_none_or(|said| !said.fields.contains_key(field)));
        let mut private = fields.filter(|(field, _, _)| registry.private.contains_key(&format!("{declared}.{field}")));
        if let Some((field, _, _)) = private.next() {
            found.push((name.to_string(), field.clone()));
        }
    });
    if can_open && !found.is_empty() {
        let ways = ways_to_types(registry, ty, way);
        found.retain(|(name, _)| !is_opened(&ways, name, module_of(registry.declared_name(name))));
    }
    found
}

/// How a type comes into the JSON of another one.
struct WayTo<'r> {
    /// The other one. None for the type of the whole value.
    from: Option<String>,
    /// The module of the `encode` or `decode` of the other one, if it has its own.
    module: Option<&'r str>,
    /// True if it stands for a `T` there, so the module doesn't name it itself.
    is_param: bool,
}

/// Every way to each struct and enum in the JSON of `ty`.
fn ways_to_types<'r>(registry: &'r TypeRegistry, ty: &Type, way: Way) -> HashMap<String, Vec<WayTo<'r>>> {
    let mut ways: HashMap<String, Vec<WayTo>> = HashMap::new();
    let mut add = |ty: &Type, to: WayTo<'r>| {
        if let Some(name) = name_in(ty) {
            ways.entry(name.to_string()).or_default().push(to);
        }
    };
    add(ty, WayTo { from: None, module: None, is_param: false });
    each_type(registry, ty, way, &mut |name| {
        let half = registry.own_json.get(registry.declared_name(name)).and_then(|own| own.half(way));
        let module = half.map(|half| half.module.as_str());
        for ty in inside(registry, name, way) {
            add(&ty, WayTo { from: Some(name.to_string()), module, is_param: false });
        }
        let args = registry.instances.get(name).map(|(_, args)| args.as_slice()).unwrap_or_default();
        for (param, ty) in half.iter().flat_map(|half| &half.params).zip(args) {
            if half.iter().flat_map(|half| &half.form).flat_map(OwnForm::types).any(|ty| ty.mentions(param)) {
                add(ty, WayTo { from: Some(name.to_string()), module, is_param: true });
            }
        }
    });
    ways
}

/// True if every way to the type `name` goes through an `encode` or `decode` of its module that names the next type
/// itself. Nothing else has to be named by `module`: two modules can't import each other, so no other module that it uses
/// can name its types.
fn is_opened(ways: &HashMap<String, Vec<WayTo>>, name: &str, module: &str) -> bool {
    let mut seen = HashSet::from([name]);
    let mut waiting = vec![name];
    while let Some(name) = waiting.pop() {
        for way in ways.get(name).into_iter().flatten() {
            let is_ours = way.module == Some(module);
            // For another module, the type that stands for its `T` is among the ones that it gives.
            if is_ours != way.is_param {
                continue;
            }
            let Some(from) = &way.from else { return false };
            if seen.insert(from) {
                waiting.push(from);
            }
        }
    }
    true
}

/// The struct or enum in a type that is read or written. A list, a map, an optional and a pointer have at most one.
fn name_in(ty: &Type) -> Option<&str> {
    match ty {
        Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) | Type::Ref { inner, .. } | Type::Map(_, inner) => {
            name_in(inner)
        }
        Type::Struct(name) | Type::Enum(name) if name != JSON => Some(name),
        _ => None,
    }
}

/// The keys of the maps in `ty`. `name_in` only finds what is in the values.
fn keys_in(mut ty: &Type) -> Vec<&Type> {
    let mut keys = Vec::new();
    loop {
        match ty {
            Type::Map(key, value) => {
                keys.push(&**key);
                ty = value;
            }
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) | Type::Ref { inner, .. } => ty = inner,
            _ => return keys,
        }
    }
}

/// Calls `f` for each struct and enum in `ty` that is read or written, also inside of another one.
fn each_type(registry: &TypeRegistry, ty: &Type, way: Way, f: &mut impl FnMut(&str)) {
    let mut seen = HashSet::new();
    let mut waiting: Vec<String> = name_in(ty).map(str::to_string).into_iter().collect();
    while let Some(name) = waiting.pop() {
        if seen.contains(&name) {
            continue;
        }
        f(&name);
        // The last one is looked at first.
        waiting.extend(inside(registry, &name, way).iter().rev().filter_map(name_in).map(str::to_string));
        seen.insert(name);
    }
}

/// The types directly in the JSON of the type `name`.
fn inside(registry: &TypeRegistry, name: &str, way: Way) -> Vec<Type> {
    match own(registry, name, way) {
        Some(Own::By(_, shape)) => shape.types().into_iter().cloned().collect(),
        Some(Own::OnlyOther | Own::Wrong) => Vec::new(),
        None if registry.enums.contains_key(name) => {
            let all = variants(registry, name);
            all.iter().flat_map(|variant| &variant.members).flat_map(Member::types).cloned().collect()
        }
        None => {
            let all = members(registry, name);
            let all = all.iter().filter(|member| way == Way::Read || !member.is_omitted);
            all.map(|member| member.ty.clone()).collect()
        }
    }
}

/// The names of the types directly in what is written for the type `name`.
fn names_inside(registry: &TypeRegistry, name: &str) -> Vec<String> {
    inside(registry, name, Way::Write).iter().filter_map(name_in).map(str::to_string).collect()
}

/// True if a value of the type `name` can have others of the same type inside.
fn contains_itself(registry: &TypeRegistry, name: &str) -> bool {
    let mut seen = HashSet::new();
    let mut waiting = names_inside(registry, name);
    while let Some(inner) = waiting.pop() {
        if inner == name {
            return true;
        }
        if !seen.contains(&inner) {
            waiting.extend(names_inside(registry, &inner));
            seen.insert(inner);
        }
    }
    false
}

/// True if there can be any number of levels in a value of the type `ty`.
fn has_no_end(registry: &TypeRegistry, ty: &Type) -> bool {
    /// How far the search is with a type.
    enum Step {
        Look(String),
        /// Everything inside of it was looked at.
        Leave(String),
    }
    // The types that the search is inside of now, and the ones that it is done with.
    let (mut around, mut done) = (HashSet::new(), HashSet::new());
    let mut waiting: Vec<Step> = name_in(ty).map(|name| Step::Look(name.to_string())).into_iter().collect();
    while let Some(step) = waiting.pop() {
        match step {
            Step::Leave(name) => {
                around.remove(&name);
                done.insert(name);
            }
            Step::Look(name) if around.contains(&name) => return true,
            Step::Look(name) if done.contains(&name) => {}
            Step::Look(name) => {
                waiting.push(Step::Leave(name.clone()));
                waiting.extend(names_inside(registry, &name).into_iter().map(Step::Look));
                around.insert(name);
            }
        }
    }
    false
}

/// True if a type in `ty` has a mistake that is reported at the type, or at the `impl` that says how it is read or written.
fn has_mistake(registry: &TypeRegistry, ty: &Type, way: Way) -> bool {
    let mut found = has_wrong_key(registry, ty);
    each_type(registry, ty, way, &mut |name| {
        found |= matches!(own(registry, name, way), Some(Own::Wrong)) || is_wrong_enum(registry, name);
        found |= inside(registry, name, way).iter().any(|ty| has_wrong_key(registry, ty));
    });
    found
}

/// True if `ty` has a map in it whose keys are such an enum.
fn has_wrong_key(registry: &TypeRegistry, ty: &Type) -> bool {
    match ty {
        Type::Ref { inner, .. } | Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => has_wrong_key(registry, inner),
        Type::Map(key, value) => {
            matches!(key.behind_pointers(), Type::Enum(name) if is_wrong_enum(registry, name)) || has_wrong_key(registry, value)
        }
        _ => false,
    }
}

/// True for an enum without variants, or with a name that is there twice.
fn is_wrong_enum(registry: &TypeRegistry, name: &str) -> bool {
    let Some(def) = registry.enums.get(name) else { return false };
    let mut names = HashSet::new();
    let is_twice = |variant: &VariantDef| {
        let mut names = HashSet::new();
        variant.fields.iter().filter_map(|(field, ..)| field.as_ref()).any(|field| !names.insert(field))
    };
    def.variants.is_empty() || def.variants.iter().any(|variant| !names.insert(&variant.name) || is_twice(variant))
}

/// True if a value of the type `ty` can have a field with `Omit` in it. A message never shows what is in such a field.
fn has_omitted(registry: &TypeRegistry, ty: &Type) -> bool {
    let mut found = false;
    each_type(registry, ty, Way::Read, &mut |name| {
        let is_own = own(registry, name, Way::Read).is_some();
        found |= !is_own && members(registry, name).iter().any(|member| member.is_omitted);
    });
    found
}

/// True if a value of the type `ty` can be refused by a `decode`.
fn has_decode(registry: &TypeRegistry, ty: &Type) -> bool {
    let refuses = |name: &str| matches!(own(registry, name, Way::Read), Some(Own::By(half, _)) if half.can_fail);
    let has_key = |ty: &Type| keys_in(ty).into_iter().filter_map(name_in).any(refuses);
    let mut found = has_key(ty);
    each_type(registry, ty, Way::Read, &mut |name| {
        found |= refuses(name) || inside(registry, name, Way::Read).iter().any(has_key);
        if let Some(Own::By(_, Shape::Members { key: Type::Struct(key) | Type::Enum(key), .. })) = own(registry, name, Way::Read) {
            found |= refuses(&key);
        }
    });
    found
}

/// The code of a body, what the names of types in it stand for, the default values for its names `default_0`, `default_1`
/// and so on, and how many places it needs.
pub(super) type Body<'r> = (Block, HashMap<String, Type>, Vec<&'r Expr>, usize);

/// The number of the default value that this name in the made code stands for.
pub(super) fn default_number(name: &str) -> Option<usize> {
    name.strip_prefix(DEFAULT)?.parse().ok()
}

/// True for `own_0` with `own_` as `before`.
fn is_numbered(name: &str, before: &str) -> bool {
    name.strip_prefix(before).is_some_and(|number| number.parse::<usize>().is_ok())
}

/// Gives the variables of the made code and its `params` another name if a type in that code has the same one. Otherwise the
/// code would find the variable `parser` where it makes a struct `parser`.
fn make_room_for(types: &HashSet<&str>, params: &mut [Param], tokens: &mut [Token]) {
    let rename = |name: &mut String| {
        while types.contains(name.as_str()) {
            name.push('_');
        }
    };
    for i in 0..tokens.len() {
        // `parser` in `given.parser`, and in `T0(parser: 1)`.
        let is_of_type = match i.checked_sub(1).map(|before| &tokens[before].kind) {
            Some(TokenKind::Dot) => true,
            Some(TokenKind::LParen | TokenKind::Comma) => matches!(tokens.get(i + 1), Some(Token { kind: TokenKind::Colon, .. })),
            _ => false,
        };
        let TokenKind::Ident(name) = &mut tokens[i].kind else { continue };
        if is_of_type {
            continue;
        }
        // All other names are variables, except `T0`, `own_0`, `default_0` and the functions of the library.
        if let Some(variant) = name.strip_prefix(ARM) {
            *name = variant.to_string();
        } else if of_library(name).is_none() && !["T", OWN, DEFAULT].iter().any(|before| is_numbered(name, before)) {
            rename(name);
        }
    }
    params.iter_mut().for_each(|param| rename(&mut param.name.name));
}

/// The body that `made` has for the type `ty` or for one variant of it. Its places start at `start`. None if there is no
/// JSON for `ty`, which is reported where the user calls it.
pub(super) fn body<'r>(
    registry: &'r TypeRegistry,
    made: Made,
    ty: &Type,
    variant: Option<usize>,
    params: &mut [Param],
    start: usize,
) -> Option<Body<'r>> {
    // For one variant, the whole enum was looked at already. And a type that is only a name can have no JSON by itself.
    if variant.is_none() && (!matches!(made, Made::ReadName | Made::Name) && problem(registry, ty, made.way(), &[]).is_some() || has_mistake(registry, ty, made.way())) {
        return None;
    }
    let is_pretty = matches!(made, Made::WritePretty | Made::PrettyVariant);
    let mut code = Code { fail: "return none", is_pretty, is_deep: is_pretty && has_no_end(registry, ty), ..Code::new(registry) };
    match made {
        Made::Parse => {
            // A text for a `Json` can't have the wrong types, so it doesn't need the messages about them.
            code.fail = match (has_decode(registry, ty), has_omitted(registry, ty)) {
                _ if is_json(ty) => "fail parser.json_error()",
                (false, false) => "fail parser.make_error()",
                (false, true) => "fail parser.error_without_values()",
                (true, false) => "fail parser.error_of_decode()",
                (true, true) => "fail parser.error_of_decode_without_values()",
            };
            code.line("let mut state = reader(text)");
            code.line("let parser = &mut state");
            code.line("let level = 0");
            let value = code.read(ty, 0);
            code.line(&format!("if !parser.is_done() {{ {} }}", code.fail));
            code.line(&format!("return {value}"));
        }
        Made::Read => code.read_whole(ty),
        Made::ReadName => {
            code.line("let name = parser.name(is_first) else { return none }");
            let key = code.read_key(ty)?;
            code.line(&format!("return {key}"));
        }
        Made::Room => code.room_for(ty),
        Made::Fit => code.fit_for(ty),
        Made::Write | Made::WritePretty => {
            code.write_whole(ty);
            code.flush();
        }
        Made::Take => code.value_whole(ty, true),
        Made::Copy => code.value_whole(ty, false),
        Made::Name => {
            let name = code.name(ty, "(*key)", false);
            code.line(&format!("return {name}"));
        }
        Made::ReadVariant => code.read_variant(ty, &variants(registry, name_in(ty)?)[variant?]),
        Made::WriteVariant | Made::PrettyVariant => {
            let variant = &variants(registry, name_in(ty)?)[variant?];
            code.name_lines();
            code.line("when value {");
            code.write_variant(variant);
            code.line("_ {}\n}");
        }
    }
    let text = format!("fn made() {{\n{}}}\n", code.out);
    let (mut tokens, errors) = lexer::lex_with_recovery(&text);
    let mut names: HashSet<&str> = code.types.iter().filter_map(name_in).filter_map(|name| name.split('[').next()).collect();
    for value in &code.defaults {
        in_expr(value, &mut |node| {
            if let Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) = node {
                names.insert(name);
            }
        });
    }
    make_room_for(&names, params, &mut tokens);
    for token in &mut tokens {
        token.span = token.span.moved(start);
        // The name of a function in an `impl` is no name in a program.
        if let TokenKind::Ident(name) = &mut token.kind
            && let Some(full) = name.strip_prefix(OWN).and_then(|i: &str| code.own.get(i.parse::<usize>().ok()?))
        {
            name.clone_from(full);
        }
    }
    let (program, wrong) = parser::parse_with_recovery(&tokens);
    let found = errors.first().or(wrong.first());
    assert!(found.is_none(), "the code for `{ty}` is wrong: {found:?}\n{text}");
    let Some(Item::Fn(f)) = program.items.into_iter().next() else {
        unreachable!("it is one function");
    };
    let types = code.types.into_iter().enumerate().map(|(i, ty)| (format!("T{i}"), ty)).collect();
    Some((f.body, types, code.defaults, text.len()))
}

/// The full name of something in the library that the made code uses.
pub(super) fn of_library(name: &str) -> Option<String> {
    OF_LIBRARY.contains(&name).then(|| format!("std/json::{name}"))
}

/// The first value of an array of `ty` that is filled afterwards, for types where that is possible.
fn zero(ty: &Type) -> Option<String> {
    Some(match ty {
        Type::Int(int) => format!("0{}", int.as_str()),
        Type::Float(FloatType::F64) => "0.0".to_string(),
        Type::Float(FloatType::F32) => "0.0f32".to_string(),
        Type::Bool => "false".to_string(),
        Type::Char => "' '".to_string(),
        _ => return None,
    })
}

/// A value of `ty` that needs no memory, for a field that isn't read yet. A struct has none.
fn empty(ty: &Type) -> Option<String> {
    Some(match ty {
        Type::Str => "str(\"\")".to_string(),
        Type::List(_) => "[]".to_string(),
        Type::Map(..) => "[:]".to_string(),
        Type::Optional(_) => "none".to_string(),
        Type::Enum(_) if is_json(ty) => "Json.Null".to_string(),
        Type::Array(inner, len) => format!("[{}; {len}]", zero(inner)?),
        _ => return zero(ty),
    })
}

/// The variable for the value `j` of the member `i`, while it is read.
fn place(i: usize, j: usize) -> String {
    if j == 0 { format!("f{i}") } else { format!("f{i}_{j}") }
}

/// The names of these variants in JSON, for a message: "`Red`, `Green` or `Blue`".
fn any_of(all: &[Variant]) -> String {
    let mut names: Vec<String> = all.iter().take(MOST_VARIANTS).map(|variant| format!("`{}`", escaped(variant.name))).collect();
    if all.len() > MOST_VARIANTS + 1 {
        names.push(format!("one of {} others", all.len() - MOST_VARIANTS));
    } else if let Some(last) = all.get(MOST_VARIANTS) {
        names.push(format!("`{}`", escaped(last.name)));
    }
    let last = names.pop().expect("an enum has a variant");
    if names.is_empty() { last } else { format!("{} or {last}", names.join(", ")) }
}

/// The first and the last number of an integer type that fits in an `i64`, for the made code.
fn range_of(int: IntType) -> Option<(String, String)> {
    let bits = match int {
        IntType::I8 | IntType::U8 => 8,
        IntType::I16 | IntType::U16 => 16,
        IntType::I32 | IntType::U32 => 32,
        IntType::I64 | IntType::Isize => return Some(("int.min".to_string(), "int.max".to_string())),
        IntType::U64 | IntType::Usize | IntType::I128 | IntType::U128 => return None,
    };
    let is_signed = matches!(int, IntType::I8 | IntType::I16 | IntType::I32);
    Some(match is_signed {
        true => (format!("-{}", 1i64 << (bits - 1)), format!("{}", (1i64 << (bits - 1)) - 1)),
        false => ("0".to_string(), format!("{}", (1i64 << bits) - 1)),
    })
}

/// The type and its range, for the message about a number that doesn't fit.
fn described(int: IntType) -> String {
    let name = int.as_str();
    let article = if name.starts_with('i') { "an" } else { "a" };
    let (low, high) = match int {
        IntType::I64 | IntType::Isize => (i64::MIN.to_string(), i64::MAX.to_string()),
        IntType::U64 | IntType::Usize => ("0".to_string(), u64::MAX.to_string()),
        IntType::I128 => (i128::MIN.to_string(), i128::MAX.to_string()),
        IntType::U128 => ("0".to_string(), u128::MAX.to_string()),
        _ => range_of(int).expect("a small type"),
    };
    let name = if int == IntType::I64 { "int" } else { name };
    format!("{article} {name}, which goes from {low} to {high}")
}

/// `text` as a literal in Kraken code.
fn literal(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => write!(out, "\\u{{{:x}}}", u32::from(c)).expect("a string"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The code of one body while it is written.
struct Code<'r> {
    registry: &'r TypeRegistry,
    out: String,
    /// What the names `T0`, `T1` and so on stand for.
    types: Vec<Type>,
    /// How many variables there are, so that each gets a name of its own.
    names: usize,
    /// The names of the functions `own_0`, `own_1` and so on, which are an `encode` or a `decode`.
    own: Vec<String>,
    /// The default values `default_0`, `default_1` and so on.
    defaults: Vec<&'r Expr>,
    /// JSON that is written before the next value, and numbers in it as `{value.id}`. Several pieces become one call.
    text: String,
    /// True if there is such a number in `text`.
    has_values: bool,
    /// What the code does after a mistake.
    fail: &'static str,
    /// Every value in an array or object gets its own line.
    is_pretty: bool,
    /// The type contains itself, so there can be thousands of levels.
    is_deep: bool,
}

impl<'r> Code<'r> {
    fn new(registry: &'r TypeRegistry) -> Self {
        Self { registry, out: String::new(), types: Vec::new(), names: 0, own: Vec::new(), defaults: Vec::new(), text: String::new(), has_values: false, fail: "", is_pretty: false, is_deep: false }
    }

    fn line(&mut self, line: &str) {
        self.out.push_str(line);
        self.out.push('\n');
    }

    /// The name of `ty` in the code.
    fn ty(&mut self, ty: &Type) -> String {
        let at = self.types.iter().position(|t| t == ty).unwrap_or_else(|| {
            self.types.push(ty.clone());
            self.types.len() - 1
        });
        format!("T{at}")
    }

    /// The name of the function `of` in the code.
    fn own(&mut self, of: &OwnHalf) -> String {
        self.own.push(of.function.clone());
        format!("{OWN}{}", self.own.len() - 1)
    }

    fn new_name(&mut self) -> String {
        self.names += 1;
        format!("v{}", self.names)
    }

    // ---- Reading ----

    /// Reads a value of the type `ty`, `depth` levels further inside than the body itself. Returns what stands
    /// for it afterwards.
    fn read(&mut self, ty: &Type, depth: usize) -> String {
        let fail = self.fail;
        if let Type::Optional(inner) = ty {
            let (name, of) = (self.new_name(), self.ty(ty));
            self.line(&format!("let mut {name}: {of} = none"));
            self.line("if parser.next_byte() == 110u8 {");
            self.line(&format!("if !parser.word4(117u8, 108u8, 108u8) {{ {fail} }}"));
            self.line("} else {");
            let value = self.read(inner, depth);
            self.line(&format!("{name} = {value}\n}}"));
            return name;
        }
        if let Type::Struct(name) | Type::Enum(name) = ty
            && let Some(Own::By(half, Shape::Value(of))) = own(self.registry, name, Way::Read)
        {
            return self.read_own_value(ty, half, &of, depth);
        }
        let (call, cast) = match ty {
            Type::Bool => ("parser.truth()".to_string(), None),
            Type::Str => ("parser.written()".to_string(), None),
            Type::Char => ("parser.character()".to_string(), None),
            Type::Float(FloatType::F64) => ("parser.float()".to_string(), None),
            Type::Float(FloatType::F32) => ("parser.float32()".to_string(), None),
            Type::Enum(_) if is_json(ty) => (format!("any_value(parser, level + {depth})"), None),
            Type::Int(int) => {
                let what = literal(&described(*int));
                match (int, range_of(*int)) {
                    (_, Some((low, high))) => (format!("parser.whole({low}, {high}, {what})"), Some(int)),
                    (IntType::I128, _) => (format!("parser.large_whole({what})"), None),
                    (IntType::U128, _) => (format!("parser.large_natural({what})"), None),
                    _ => (format!("parser.natural({}u64, {what})", u64::MAX), Some(int)),
                }
            }
            // The other types with a list of `T` use the same function.
            _ => (format!("read_value[{}](parser, level + {depth})", self.ty(ty)), None),
        };
        let name = self.new_name();
        self.line(&format!("let {name} = {call} else {{ {fail} }}"));
        match cast {
            Some(int) if !matches!(int, IntType::I64 | IntType::U64) => format!("{name} as {}", int.as_str()),
            _ => name,
        }
    }

    /// The whole body that reads a value of the type `ty`.
    fn read_whole(&mut self, ty: &Type) {
        if let Type::Struct(name) | Type::Enum(name) = ty
            && let Some(Own::By(half, shape)) = own(self.registry, name, Way::Read)
        {
            return self.read_own(ty, half, &shape);
        }
        let value = match ty {
            Type::Struct(name) => return self.read_struct(name),
            Type::Enum(name) if !is_json(ty) => return self.read_enum(name),
            Type::List(inner) => {
                let of = self.ty(ty);
                self.line("if !parser.open(91u8, level, \"a list\") { return none }");
                self.line(&format!("let mut all: {of} = []"));
                self.line("while parser.more(all.is_empty()) else { return none } {");
                let value = self.read(inner, 1);
                self.line(&format!("all.push({value})\n}}"));
                "all".to_string()
            }
            Type::Array(inner, len) => self.read_array(ty, inner, *len),
            Type::Map(key, value) => self.read_map(ty, key, value),
            _ => self.read(ty, 0),
        };
        self.line(&format!("return {value}"));
    }

    /// Reads a type whose `decode` takes a value of the type `of`. This stands where the value is used, so a number that
    /// has a type of its own costs no more than the number.
    fn read_own_value(&mut self, ty: &Type, half: &OwnHalf, of: &Type, depth: usize) -> String {
        let fail = self.fail;
        let (start, name) = (self.new_name(), self.new_name());
        if half.can_fail {
            self.line(&format!("parser.next_byte()\nlet {start} = parser.at"));
        }
        let value = if *of == Type::StrView {
            let text = self.new_name();
            self.line(&format!("let {text} = parser.part() else {{ {fail} }}"));
            text
        } else {
            self.read(of, depth)
        };
        let call = format!("{}.{}({value})", self.ty(ty), self.own(half));
        self.line(&match half.can_fail {
            true => format!("let {name} = {call} else err {{\nparser.refuse({start}, err)\n{fail}\n}}"),
            false => format!("let {name} = {call}"),
        });
        name
    }

    /// The whole body that reads a type with its own `decode`.
    fn read_own(&mut self, ty: &Type, half: &OwnHalf, shape: &Shape) {
        if half.can_fail {
            self.line("parser.next_byte()\nlet start = parser.at");
        }
        let (skip, value) = match shape {
            Shape::Value(of) => {
                let value = self.read_own_value(ty, half, of, 0);
                return self.line(&format!("return {value}"));
            }
            Shape::Items(_) => {
                self.line("if !parser.open(91u8, level, \"a list\") { return none }\nlet mut state = 0u8");
                ("skip_items", "Items(parser: &mut *parser, level: level + 1, state: &mut state)")
            }
            Shape::Members { .. } => {
                self.line("if !parser.open(123u8, level, \"an object\") { return none }\nlet mut state = 0u8");
                ("skip_members", "Members(parser: &mut *parser, level: level + 1, state: &mut state, name_at: 0)")
            }
        };
        let call = format!("{}.{}({value})", self.ty(ty), self.own(half));
        self.line(&match half.can_fail {
            true => format!("let made = {call} else err {{\nparser.refuse(start, err)\nreturn none\n}}"),
            false => format!("let made = {call}"),
        });
        // The loop in `decode` ends after a mistake, and `decode` can end before the loop does.
        self.line("if parser.err_code != 0u8 { return none }");
        self.line(&format!("if state != 2u8 && !{skip}(parser, state, level + 1) {{ return none }}\nreturn made"));
    }

    /// Makes a key from the text `name`. None if `problem` finds that this type can't be one.
    fn read_key(&mut self, key: &Type) -> Option<String> {
        match key {
            Type::Int(int) => {
                let (low, high) = match range_of(*int) {
                    Some((low, high)) => (low.replace("int.min", "-9223372036854775808"), high),
                    None => ("0".to_string(), u64::MAX.to_string()),
                };
                let high = high.replace("int.max", "9223372036854775807");
                let what = literal(&described(*int));
                self.line(&format!(
                    "let key = whole_name(name, {low}i128, {high}i128) else {{\n\
                     parser.wrong(parser.name_at, 28u8, {what})\nreturn none\n}}"
                ));
                Some(format!("key as {}", int.as_str()))
            }
            // The name comes as a pointer to a `&str`, like every item in code for many types.
            Type::Str => {
                self.line("let key = (*name).copy()");
                Some("key".to_string())
            }
            Type::Enum(name) if is_wrong_enum(self.registry, name) => None,
            Type::Enum(name) if own(self.registry, name, Way::Read).is_none() && is_only_names(self.registry, name) => {
                self.line("let mut next = 0");
                self.find_variant(&variants(self.registry, name));
                Some(self.nth_variant(name))
            }
            Type::Struct(name) | Type::Enum(name) => {
                let Some(Own::By(half, Shape::Value(text))) = own(self.registry, name, Way::Read) else { return None };
                let value = if text == Type::StrView { "name" } else { "(*name).copy()" };
                let call = format!("{}.{}({value})", self.ty(key), self.own(half));
                self.line(&match half.can_fail {
                    true => format!("let key = {call} else err {{\nparser.refuse(parser.name_at, err)\nreturn none\n}}"),
                    false => format!("let key = {call}"),
                });
                Some("key".to_string())
            }
            _ => None,
        }
    }

    fn read_array(&mut self, ty: &Type, inner: &Type, len: usize) -> String {
        let of = self.ty(ty);
        let what = literal(&format!("a list of exactly {len} values"));
        let wrong = format!("parser.wrong(start, 27u8, {what})\nreturn none");
        self.line("parser.next_byte()");
        self.line("let start = parser.at");
        self.line(&format!("if !parser.open(91u8, level, {what}) {{ return none }}"));
        if len <= MOST_ITEMS {
            let mut items = Vec::new();
            for i in 0..len {
                self.line(&format!("if !(parser.more({}) else {{ return none }}) {{\n{wrong}\n}}", i == 0));
                items.push(self.read(inner, 1));
            }
            self.line(&format!("if parser.more({}) else {{ return none }} {{\n{wrong}\n}}", len == 0));
            self.line(&format!("let all: {of} = [{}]", items.join(", ")));
        } else {
            let zero = zero(inner).expect("`problem` finds this type");
            self.line(&format!("let mut all: {of} = [{zero}; {len}]"));
            self.line("let mut count: usize = 0");
            self.line("while parser.more(count == 0) else { return none } {");
            self.line(&format!("if count == {len} {{\n{wrong}\n}}"));
            let value = self.read(inner, 1);
            self.line(&format!("all[count] = {value}\ncount += 1\n}}"));
            self.line(&format!("if count != {len} {{\n{wrong}\n}}"));
        }
        "all".to_string()
    }

    fn read_map(&mut self, ty: &Type, key: &Type, value: &Type) -> String {
        let of = self.ty(ty);
        self.line("if !parser.open(123u8, level, \"an object\") { return none }");
        self.line(&format!("let mut all: {of} = [:]"));
        self.line("while true {");
        self.line("let name = parser.name(all.is_empty()) else { break }");
        let key = self.read_key(key).expect("`problem` finds this type");
        self.line("let at = parser.name_at");
        let read = self.read(value, 1);
        self.line("let count = all.len()");
        self.line(&format!("all[{key}] = {read}"));
        self.line("if all.len() == count {\nparser.wrong(at, 23u8, \"\")\nreturn none\n}");
        self.line("}");
        self.line("if parser.err_code != 0u8 { return none }");
        "all".to_string()
    }

    /// The whole body that reads a struct.
    fn read_struct(&mut self, name: &str) {
        let mut fields = members(self.registry, name);
        // A text that this program wrote doesn't have the fields with `Omit`, so they aren't expected between others.
        fields.sort_by_key(|member| member.is_omitted);
        self.line("parser.next_byte()\nlet start = parser.at");
        self.line("if !parser.open(123u8, level, \"an object\") { return none }");
        let values = self.read_members(&fields, false);
        let mut parts: Vec<_> = fields.iter().zip(&values).map(|(member, value)| format!("{}: {}", member.field, value[0])).collect();
        // C has more fields in it. They aren't in JSON.
        if self.registry.has_unknown_parts(name) {
            parts.push("..".to_string());
        }
        let of = self.ty(&Type::Struct(name.to_string()));
        self.line(&format!("return {of}({})", parts.join(", ")));
    }

    /// The whole body that reads an enum: `"Red"`, `{"type": "Red"}` or `{"type": "Circle", "r": 1.5}`.
    ///
    /// The first two are the same for every enum, so a text can still be read after a variant got its first field.
    fn read_enum(&mut self, name: &str) {
        let all = variants(self.registry, name);
        let is_plain = is_only_names(self.registry, name);
        let what = if is_plain { any_of(&all) } else { format!("an object with a `{TYPE}`") };
        self.line("parser.next_byte()\nlet start = parser.at\nlet mut form = 0u8\nlet mut next = 0");
        self.line(&format!("let name = parser.variant(level, &mut form, {}) else {{ return none }}", literal(&what)));
        self.find_variant(&all);
        self.line("if form == 2u8 { parser.at = start + 1 }");
        let end = "if form != 0u8 && !parser.end_variant(form, level + 1) { return none }";
        if is_plain {
            self.line(end);
            let value = self.nth_variant(name);
            return self.line(&format!("return {value}"));
        }
        let whole = Type::Enum(name.to_string());
        let of = self.ty(&whole);
        self.line("when next {");
        for (i, variant) in all.iter().enumerate() {
            // The last one is also for every other number, which there is none of.
            let number = if i + 1 == all.len() { "_".to_string() } else { i.to_string() };
            self.line(&format!("{number} {{"));
            if variant.members.is_empty() {
                self.line(end);
                self.line(&format!("return {of}.{}", variant.declared));
            } else if is_split(&all) {
                let number = self.number(i);
                self.line(&format!("return read_variant[{of}, {number}](parser, level, start, form)"));
            } else {
                self.read_variant(&whole, variant);
            }
            self.line("}");
        }
        self.line("}");
    }

    /// Reads the values of a variant of the enum `ty`.
    fn read_variant(&mut self, ty: &Type, variant: &Variant<'r>) {
        let values = self.read_members(&variant.members, true);
        let parts: Vec<_> = variant.places.iter().map(|&(member, i)| values[member][i].as_str()).collect();
        let of = self.ty(ty);
        self.line(&format!("return {of}.{}({})", variant.declared, parts.join(", ")));
    }

    /// The type that stands for the number of a variant.
    fn number(&mut self, i: usize) -> String {
        self.ty(&Type::Array(Box::new(Type::Bool), i))
    }

    /// Sets `next` to the number of the variant that is called `name`. Every other name is a mistake.
    fn find_variant(&mut self, all: &[Variant]) {
        let names: Vec<(&str, usize)> = all.iter().enumerate().map(|(i, variant)| (variant.name, i)).collect();
        self.find_name(&names, all.len());
        self.line(&format!("if next == {} {{", all.len()));
        self.line(&format!("parser.wrong(parser.name_at, 25u8, {})\nreturn none\n}}", literal(&any_of(all))));
    }

    /// The variant with the number `next` of an enum that is only names.
    fn nth_variant(&mut self, name: &str) -> String {
        let of = self.ty(&Type::Enum(name.to_string()));
        let all = variants(self.registry, name);
        let mut arms = String::new();
        for (i, variant) in all.iter().enumerate() {
            let number = if i + 1 == all.len() { "_".to_string() } else { i.to_string() };
            writeln!(arms, "{number} {{ {of}.{} }}", variant.declared).expect("a string");
        }
        format!("when next {{\n{arms}}}")
    }

    /// Reads the members of an object after its `{`, which is at `start`. Returns what stands for the values of each one.
    /// With `is_variant`, the member `type` was read already, and `form` says how.
    ///
    /// Most texts have the fields in the same order as the struct, without spaces. So it first looks for exactly
    /// the next name, and only reads a name if that isn't there.
    ///
    /// Each way out of the function closes every field again, so there are only a few: after a mistake, the loop
    /// ends, and `parser` knows what it was.
    fn read_members(&mut self, fields: &[Member<'r>], is_variant: bool) -> Vec<Vec<String>> {
        for (i, member) in fields.iter().enumerate() {
            for (j, ty) in member.types().enumerate() {
                let (ty, value) = match empty(ty) {
                    Some(value) => (ty.clone(), value),
                    None => (Type::Optional(Box::new(ty.clone())), "none".to_string()),
                };
                let of = self.ty(&ty);
                self.line(&format!("let mut {}: {of} = {value}", place(i, j)));
            }
        }
        let mut names: Vec<(&str, usize)> = fields.iter().enumerate().map(|(i, member)| (member.name, i)).collect();
        if is_variant {
            names.push((TYPE, fields.len()));
        }
        let groups = names.len().div_ceil(MARKS);
        for i in 0..groups {
            let is_there = is_variant && i == fields.len() / MARKS;
            let mark = 1u64 << (fields.len() % MARKS);
            let first = if is_there { format!("form == 1u8 ? {mark}u64 : 0u64") } else { "0u64".to_string() };
            self.line(&format!("let mut seen{i} = {first}"));
        }
        self.line(if is_variant { "let mut is_first = form == 2u8" } else { "let mut is_first = true" });
        self.line("let mut next = 0");
        self.line(if is_variant { "while form != 0u8 {" } else { "while true {" });
        if !fields.is_empty() {
            self.line("let is_next = when next {");
            for (i, member) in fields.iter().enumerate() {
                let comma = if i == 0 && !is_variant { "" } else { "," };
                self.line(&format!("{i} {{ parser.goes_on({}) }}", literal(&format!("{comma}\"{}\":", escaped(member.name)))));
            }
            self.line("_ { false }\n}");
            self.line("if !is_next {");
        }
        self.line("let name = parser.name(is_first) else { break }");
        self.find_name(&names, names.len());
        if !fields.is_empty() {
            self.line("}");
        }
        self.line("is_first = false");
        for i in 0..groups {
            let is_here = match groups {
                1 => format!("next < {}", names.len()),
                _ => format!("next / {MARKS} == {i} && next < {}", names.len()),
            };
            self.line(&format!("if {is_here} {{\nlet mark = 1u64 << (next % {MARKS}) as u64"));
            self.line(&format!("if seen{i} & mark != 0u64 {{\nparser.twice()\nbreak\n}}\nseen{i} |= mark\n}}"));
        }
        self.line("when next {");
        for (i, member) in fields.iter().enumerate() {
            self.line(&format!("{i} {{"));
            self.fail = "break";
            if member.is_omitted {
                self.line("let hidden = parser.at");
                self.fail = "parser.hide(hidden)\nbreak";
            }
            if member.is_list() {
                self.read_values(member, i);
            } else {
                let value = self.read(member.ty, 1);
                self.line(&format!("{} = {value}", place(i, 0)));
            }
            self.line("}");
        }
        self.line("_ { if !parser.skip(level + 1) { break } }\n}");
        self.line("next += 1");
        self.line("}");
        for (i, group) in fields.chunks(MARKS).enumerate() {
            for (is_omitted, missing) in [(false, "missing"), (true, "missing_omitted")] {
                let is_one = |member: &Member| member.is_needed() && member.is_omitted == is_omitted;
                let needed = group.iter().enumerate().filter(|(_, member)| is_one(member));
                let needed: u64 = needed.map(|(at, _)| 1 << at).sum();
                if needed != 0 {
                    // No name has a new line in it, because it would be an escape.
                    let names: Vec<String> = group.iter().map(|member| escaped(member.name)).collect();
                    let names = literal(&names.join("\n"));
                    self.line(&format!("if parser.err_code == 0u8 && seen{i} & {needed}u64 != {needed}u64 {{"));
                    self.line(&format!("parser.{missing}(start, {needed}u64 & ~seen{i}, {names})\n}}"));
                }
            }
        }
        self.line("if parser.err_code != 0u8 { return none }");
        for (i, member) in fields.iter().enumerate() {
            if let Some(default) = member.default {
                self.defaults.push(default);
                let (group, mark, last) = (i / MARKS, 1u64 << (i % MARKS), self.defaults.len() - 1);
                self.line(&format!("if seen{group} & {mark}u64 == 0u64 {{ {} = {DEFAULT}{last} }}", place(i, 0)));
            }
        }
        let mut all = Vec::new();
        for (i, member) in fields.iter().enumerate() {
            let mut values = Vec::new();
            for (j, ty) in member.types().enumerate() {
                let from = place(i, j);
                if empty(ty).is_some() {
                    values.push(from);
                    continue;
                }
                let is_empty = member.leave_out == LeaveOut::IfEmpty;
                let missing = if is_empty { format!("{}.new()", self.ty(ty)) } else { "{ return none }".to_string() };
                let name = from.replace('f', "g");
                self.line(&format!("let {name} = {from} else {missing}"));
                values.push(name);
            }
            all.push(values);
        }
        all
    }

    /// Reads the list with the values without a name of a variant, which is the member `i`.
    fn read_values(&mut self, member: &Member, i: usize) {
        let fail = self.fail;
        let what = literal(&format!("a list of exactly {} values", member.others.len() + 1));
        let start = self.new_name();
        let wrong = format!("parser.wrong({start}, 27u8, {what})\n{fail}");
        self.line(&format!("parser.next_byte()\nlet {start} = parser.at"));
        self.line(&format!("if !parser.open(91u8, level + 1, {what}) {{ {fail} }}"));
        for (j, ty) in member.types().enumerate() {
            self.line(&format!("if !(parser.more({}) else {{ {fail} }}) {{\n{wrong}\n}}", j == 0));
            let value = self.read(ty, 2);
            self.line(&format!("{} = {value}", place(i, j)));
        }
        self.line(&format!("if parser.more(false) else {{ {fail} }} {{\n{wrong}\n}}"));
    }

    /// Sets `next` to the number of the field that is called `name`, or to `other`.
    fn find_name(&mut self, names: &[(&str, usize)], other: usize) {
        let arms = |names: &[&(&str, usize)]| {
            let arm = |(name, i): &&(&str, usize)| format!("{} {{ {i} }}\n", literal(name));
            format!("when name {{\n{}_ {{ {other} }}\n}}", names.iter().map(arm).collect::<String>())
        };
        if names.len() <= MOST_NAMES {
            let all: Vec<_> = names.iter().collect();
            self.line(&format!("next = {}", arms(&all)));
            return;
        }
        let mut lengths: Vec<usize> = names.iter().map(|(name, _)| name.len()).collect();
        lengths.sort_unstable();
        lengths.dedup();
        self.line("next = when name.len() {");
        for len in lengths {
            let same: Vec<_> = names.iter().filter(|(name, _)| name.len() == len).collect();
            self.line(&format!("{len} {{ {} }}", arms(&same)));
        }
        self.line(&format!("_ {{ {other} }}\n}}"));
    }

    // ---- Writing ----

    /// Adds JSON to the text that is waiting.
    fn add(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '{' | '}' => self.text.extend([c, c]),
                _ => self.text.push(c),
            }
        }
    }

    /// Adds a number, a `bool` or a finished piece of JSON to the text that is waiting.
    fn add_value(&mut self, place: &str) {
        write!(self.text, "{{{place}}}").expect("a string");
        self.has_values = true;
    }

    /// Writes the text that is waiting.
    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        if std::mem::take(&mut self.has_values) {
            self.line(&format!("out.push_str(f{})", literal(&text)));
        } else if !text.is_empty() {
            self.line(&format!("out.push_str({})", literal(&text.replace("{{", "{").replace("}}", "}"))));
        }
    }

    /// Names what goes before a value if each one has its own line: `first` before the first one, `line` with a comma
    /// before the others, and `last` before the bracket at the end.
    fn name_lines(&mut self) {
        if self.is_deep {
            self.line("let line = near_line_of(level + 1)\nlet first = line[1..]\nlet last = near_line_of(level)[1..]");
        } else if self.is_pretty {
            self.line("let mut far = str(\"\")\nlet line = line_of(&mut far, level + 1)");
            self.line("let first = line[1..]\nlet last = line[1..line.len() - 2]");
        }
    }

    /// Writes the rest of the spaces after `name`, which is one of those.
    fn far(&mut self, name: &str) {
        if self.is_deep {
            self.flush();
            let level = if name == "last" { "level" } else { "level + 1" };
            self.line(&format!("if level >= 32 {{ add_far(out, {level}) }}"));
        }
    }

    /// Writes one of these. On a single line, only the comma is left of them.
    fn between(&mut self, name: &str) {
        if self.is_pretty {
            self.add_value(name);
            self.far(name);
        } else if name == "line" {
            self.add(",");
        }
    }

    /// The comma before every value but the first, or the start of its line.
    fn next_one(&mut self) {
        self.line(if self.is_pretty { "out.push_str(is_first ? first : line)" } else { "if !is_first { out.push(',') }" });
        self.far("line");
        self.line("is_first = false");
    }

    /// The line of the bracket at the end, if there was a value before it.
    fn last_line(&mut self) {
        if self.is_pretty {
            self.line("if !is_first {\nout.push_str(last)");
            self.far("last");
            self.line("}");
        }
    }

    /// Writes the value at `place`, whose `encode` gives a value of the type `ty`.
    fn write_own_value(&mut self, half: &OwnHalf, ty: &Type, place: &str, depth: usize) {
        let (own, name) = (self.own(half), self.new_name());
        self.line(&format!("let {name} = {place}.{own}()"));
        self.write(ty, &name, depth);
    }

    /// The whole body that writes a type with its own `encode`.
    fn write_own(&mut self, name: &str, half: &OwnHalf, shape: &Shape) {
        if contains_itself(self.registry, name) {
            self.line(&format!("if level > {MOST_LEVELS} {{ too_deep() }}"));
        }
        let brackets = match shape {
            Shape::Value(ty) => return self.write_own_value(half, ty, "value", 0),
            Shape::Items(_) => ["[", "]"],
            Shape::Members { .. } => ["{", "}"],
        };
        self.name_lines();
        self.add(brackets[0]);
        self.flush();
        let own = self.own(half);
        self.line(&format!("let given = value.{own}()\nlet mut is_first = true"));
        let is_map = matches!(shape, Shape::Members { each: EachMember::Two, .. });
        self.line(if is_map { "for key, item in given.values {" } else { "for item in given.values {" });
        self.next_one();
        match shape {
            Shape::Members { key, value, .. } => {
                let (name, place) = if is_map { ("key", "item") } else { ("item.key", "item.value") };
                self.write_key(key, name);
                self.add(if self.is_pretty { ": " } else { ":" });
                self.write(value, place, 1);
            }
            Shape::Items(ty) | Shape::Value(ty) => self.write(ty, "item", 1),
        }
        self.flush();
        self.line("}");
        self.last_line();
        self.add(brackets[1]);
    }

    /// Writes the key at `place` as a name.
    fn write_key(&mut self, key: &Type, place: &str) {
        match key {
            Type::Ref { inner, .. } => self.write_key(inner, &format!("(*{place})")),
            Type::Struct(name) | Type::Enum(name) => {
                match own(self.registry, name, Way::Write) {
                    Some(Own::By(half, Shape::Value(text))) => self.write_own_value(half, &text, place, 0),
                    _ => self.write(key, place, 0),
                }
            }
            Type::Str | Type::StrView => self.write(key, place, 0),
            _ => {
                self.add("\"");
                self.write(key, place, 0);
                self.add("\"");
            }
        }
    }

    /// The body that says how much memory the text for a value of the type `ty` starts with: what the type usually needs, and
    /// what the texts and lists in it need. It looks into the value itself and into its fields, but no deeper, because that
    /// would take longer than it saves.
    fn room_for(&mut self, ty: &Type) {
        let registry = self.registry;
        let mut known = HashMap::new();
        let mut room = if is_json(ty) { 0 } else { usual_length(registry, ty, &mut known).min(MOST_ROOM) };
        let mut counted = String::new();
        let mut add = |ty: &Type, mut place: String, is_sure: bool| match behind(ty, &mut place) {
            of if is_json(of) => write!(counted, " + room_of(&{place})").expect("a string"),
            Type::Str | Type::StrView => write!(counted, " + {place}.len()").expect("a string"),
            Type::List(item) => {
                let each = usual_length(registry, item, &mut known).saturating_add(1).min(MOST_ROOM / MOST_44ED);
                write!(counted, " + {place}.len().min({MOST_44ED}) * {each}").expect("a string");
                // What is in the list is counted now, so only the brackets are left of its usual length.
                if is_sure {
                    room = room.saturating_sub("abcdefgh".len());
                }
            }
            _ => {}
        };
        match ty {
            Type::Struct(name) if own(registry, name, Way::Write).is_none() => {
                for field in members(registry, name).iter().filter(|field| !field.is_omitted) {
                    add(field.ty, format!("value.{}", field.field), field.leave_out == LeaveOut::Never);
                }
            }
            _ => add(ty, "(*value)".to_string(), true),
        }
        // A guess of up to 24 bytes is as often too large as too small, and a block of 16 is enough for most.
        let room = if counted.is_empty() && room <= 24 { 16 } else { room };
        self.line(&match has_list(registry, ty, &mut HashSet::new()) {
            true => format!("return list_room({room}{counted})"),
            false => format!("return {room}{counted}"),
        });
    }

    /// A text on its own has the same block as without a guess, so it stays there.
    fn fit_for(&mut self, ty: &Type) {
        if !matches!(behind(ty, &mut String::new()), Type::Str | Type::StrView) {
            self.line(if has_list(self.registry, ty, &mut HashSet::new()) { "fit_open(out)" } else { "fit_text(out)" });
        }
    }

    /// The whole body that writes a value of the type `ty`.
    fn write_whole(&mut self, ty: &Type) {
        if let Type::Struct(name) | Type::Enum(name) = ty
            && let Some(Own::By(half, shape)) = own(self.registry, name, Way::Write)
        {
            return self.write_own(name, half, &shape);
        }
        match ty {
            Type::Struct(name) => self.write_struct(name),
            Type::Enum(name) if !is_json(ty) => self.write_enum(name),
            Type::Array(_, 0) => self.add("[]"),
            Type::List(inner) | Type::Array(inner, _) => {
                self.line("let len = value.len()\nif len == 0 {\nout.push_str(\"[]\")\nreturn\n}");
                self.name_lines();
                // The first one has no comma, so the loop doesn't need to ask.
                self.add("[");
                self.between("first");
                self.write(inner, "value[0]", 1);
                self.flush();
                self.line("for i in 1..len {");
                self.between("line");
                self.write(inner, "value[i]", 1);
                self.flush();
                self.line("}");
                self.between("last");
                self.add("]");
            }
            Type::Map(key, inner) => {
                self.line("if value.is_empty() {\nout.push_str(\"{}\")\nreturn\n}");
                self.name_lines();
                self.line("out.push('{')");
                self.line("let mut is_first = true");
                self.line("for key, item in value {");
                self.next_one();
                match &**key {
                    Type::Str => self.line("write_text(out, key)"),
                    Type::StrView => self.line("write_text(out, *key)"),
                    // These write the quotes themselves.
                    key @ (Type::Struct(_) | Type::Enum(_)) => self.write_key(key, "(*key)"),
                    key => {
                        self.add("\"");
                        self.write(key, "(*key)", 0);
                        self.add("\"");
                    }
                }
                self.add(if self.is_pretty { ": " } else { ":" });
                self.write(inner, "(*item)", 1);
                self.flush();
                self.line("}");
                self.between("last");
                self.add("}");
            }
            _ => self.write(ty, "(*value)", 0),
        }
    }

    fn write_struct(&mut self, name: &str) {
        let registry = self.registry;
        if contains_itself(registry, name) {
            self.line(&format!("if level > {MOST_LEVELS} {{ too_deep() }}"));
        }
        let mut fields = members(registry, name);
        fields.retain(|member| !member.is_omitted);
        if !fields.is_empty() {
            self.name_lines();
        }
        self.add("{");
        let Some(certain) = fields.iter().position(|member| member.leave_out == LeaveOut::Never) else {
            // Any of them can be the first one, or none is there.
            if !fields.is_empty() {
                self.line("let mut is_first = true");
            }
            for member in &fields {
                self.write_if(member, |me, ty, place| {
                    me.next_one();
                    me.write_member(member.name, ty, place);
                });
            }
            if !fields.is_empty() {
                self.last_line();
            }
            return self.add("}");
        };
        for (i, member) in fields.iter().enumerate() {
            if member.leave_out == LeaveOut::Never {
                self.between(if i > certain { "line" } else { "first" });
                self.write_member(member.name, member.ty, &format!("value.{}", member.field));
                continue;
            }
            // One that is always there comes later, so there can be a comma after this one.
            self.write_if(member, |me, ty, place| {
                me.between(if i > certain { "line" } else { "first" });
                me.write_member(member.name, ty, place);
                if i < certain {
                    me.add(",");
                }
            });
        }
        self.between("last");
        self.add("}");
    }

    fn write_enum(&mut self, name: &str) {
        let all = variants(self.registry, name);
        if is_only_names(self.registry, name) {
            self.line("out.push_str(when value {");
            for Variant { declared, name, .. } in &all {
                self.line(&format!("{ARM}{declared} {{ {} }}", literal(&format!("\"{}\"", escaped(name)))));
            }
            return self.line("})");
        }
        if contains_itself(self.registry, name) {
            self.line(&format!("if level > {MOST_LEVELS} {{ too_deep() }}"));
        }
        let is_split = is_split(&all);
        if !is_split || all.iter().any(|variant| variant.members.is_empty()) {
            self.name_lines();
        }
        self.line("when value {");
        for (i, variant) in all.iter().enumerate() {
            if !is_split || variant.members.is_empty() {
                self.write_variant(variant);
                continue;
            }
            let (of, number) = (self.ty(&Type::Enum(name.to_string())), self.number(i));
            let function = if self.is_pretty { "pretty_variant" } else { "write_variant" };
            let values = vec!["_"; variant.places.len()].join(", ");
            self.line(&format!("{ARM}{}({values}) {{ {function}[{of}, {number}](out, value, level) }}", variant.declared));
        }
        self.line("}");
    }

    /// The arm for a variant in a `when` over the value.
    fn write_variant(&mut self, variant: &Variant) {
        let names: Vec<String> = variant.places.iter().map(|&(member, i)| place(member, i)).collect();
        let values = if names.is_empty() { String::new() } else { format!("({})", names.join(", ")) };
        self.line(&format!("{ARM}{}{values} {{", variant.declared));
        self.add("{");
        self.between("first");
        let colon = if self.is_pretty { ": " } else { ":" };
        self.add(&format!("\"{TYPE}\"{colon}\"{}\"", escaped(variant.name)));
        for (i, member) in variant.members.iter().enumerate() {
            self.between("line");
            if !member.is_list() {
                self.write_member(member.name, member.ty, &format!("(*{})", place(i, 0)));
                continue;
            }
            self.add(&format!("\"{}\"{colon}[", member.name));
            self.flush();
            self.line("{\nlet level = level + 1");
            self.name_lines();
            for (j, ty) in member.types().enumerate() {
                self.between(if j == 0 { "first" } else { "line" });
                self.write(ty, &format!("(*{})", place(i, j)), 1);
            }
            self.between("last");
            self.add("]");
            self.flush();
            self.line("}");
        }
        self.between("last");
        self.add("}");
        self.flush();
        self.line("}");
    }

    /// The name of a field, and its value at `place`.
    fn write_member(&mut self, name: &str, ty: &Type, place: &str) {
        self.add(&format!("\"{}\"{}", escaped(name), if self.is_pretty { ": " } else { ":" }));
        self.write(ty, place, 1);
    }

    /// Writes with `f` if the field isn't left out. `f` gets the type and the place of the value, which is what is inside
    /// of an optional.
    fn write_if(&mut self, member: &Member, f: impl FnOnce(&mut Self, &Type, &str)) {
        self.flush();
        let mut place = format!("value.{}", member.field);
        let mut ty = member.ty;
        let mut open = 0;
        // A pointer to an optional can be `none` too.
        loop {
            match ty {
                Type::Ref { inner, .. } => (place, ty) = (format!("(*{place})"), &**inner),
                Type::Optional(inner) => {
                    let name = self.new_name();
                    self.line(&format!("if let {name} = &{place} {{"));
                    (place, ty) = (format!("(*{name})"), &**inner);
                    open += 1;
                }
                _ => break,
            }
        }
        if member.leave_out == LeaveOut::IfEmpty && can_be_empty(self.registry, ty, member.module) {
            let is_empty = if is_json(ty) { format!("is_blank(&{place})") } else { format!("{place}.is_empty()") };
            self.line(&format!("if !{is_empty} {{"));
            open += 1;
        }
        f(self, ty, &place);
        self.flush();
        self.line(&"}\n".repeat(open));
    }

    /// Writes the value at `place`, which has the type `ty`.
    fn write(&mut self, ty: &Type, place: &str, depth: usize) {
        if let Type::Struct(name) | Type::Enum(name) = ty
            && let Some(Own::By(half, Shape::Value(of))) = own(self.registry, name, Way::Write)
            && !contains_itself(self.registry, name)
        {
            return self.write_own_value(half, &of, place, depth);
        }
        match ty {
            Type::Bool | Type::Int(_) => self.add_value(place),
            Type::Float(FloatType::F64) => self.call(&format!("write_num(out, {place})")),
            Type::Float(FloatType::F32) => self.call(&format!("write_num32(out, {place})")),
            Type::Char => self.call(&format!("write_character(out, {place})")),
            Type::Str => self.call(&format!("write_text(out, &{place})")),
            Type::StrView => self.call(&format!("write_text(out, {place})")),
            Type::Ref { inner, .. } => self.write(inner, &format!("(*{place})"), depth),
            Type::Enum(_) if is_json(ty) && self.is_pretty => self.call(&format!("write_pretty(out, &{place}, level + {depth})")),
            Type::Enum(_) if is_json(ty) => self.call(&format!("write_compact(out, &{place}, 0)")),
            Type::Optional(inner) => {
                self.flush();
                let name = self.new_name();
                self.line(&format!("if let {name} = &{place} {{"));
                self.write(inner, &format!("(*{name})"), depth);
                self.flush();
                self.line("} else {\nout.push_str(\"null\")\n}");
            }
            _ => {
                let of = self.ty(ty);
                let name = if self.is_pretty { "pretty_value" } else { "write_value" };
                self.call(&format!("{name}[{of}](out, &{place}, level + {depth})"));
            }
        }
    }

    /// Writes the text that is waiting, and then a value.
    fn call(&mut self, call: &str) {
        self.flush();
        self.line(call);
    }
}
