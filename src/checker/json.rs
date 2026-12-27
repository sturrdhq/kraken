//! JSON for any type: `json.parse`, `json.stringify` and `json.pretty` of `std/json`.
//!
//! The library has the generic functions, and this makes the bodies of their versions. For `User`, the version
//! of `read_value` reads the fields one after the other, and the version of `write_value` writes them. Both are
//! Kraken code that could also be written by hand, so the checks for moves, borrows and closing are the usual
//! ones, and nothing about the type is left to find out while the program runs.
//!
//! The code is written as text and parsed. `T0`, `T1` and so on stand for the types in it.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::ast::{Block, Item};
use crate::lexer;
use crate::parser;
use crate::span::{Diagnostic, Span};
use crate::types::{CODABLE, FloatType, HasTrait, IntType, Limit, Type, TypeRegistry};

pub(super) const JSON: &str = "std/json::Json";
/// The functions and types of the library that the code uses by their own names.
const OF_LIBRARY: [&str; 17] = [
    "Json",
    "reader",
    "read_value",
    "write_value",
    "pretty_value",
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
];
/// The bits of one `seen`.
const MARKS: usize = 64;
/// An array with more items than this can only be read if the items are numbers, characters or `bool`.
const MOST_ITEMS: usize = 32;
/// A `when` over more names than this looks at their lengths first.
const MOST_NAMES: usize = 8;
/// How many values can be inside each other when a type that contains itself is written. The smallest stack is
/// 8 MB. In a release build, it has room for 60,000 levels of a struct with 17 fields that are lists and maps.
const MOST_LEVELS: usize = 5000;

/// A function of the library whose body is made here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Made {
    Parse,
    Read,
    Write,
    WritePretty,
}

impl Made {
    pub(super) fn of(template: &str) -> Option<Self> {
        Some(match template.strip_prefix("std/json::")? {
            "parse" => Self::Parse,
            "read_value" => Self::Read,
            "write_value" => Self::Write,
            "pretty_value" => Self::WritePretty,
            _ => return None,
        })
    }
}

/// Whether a value is read or written. Some types can only be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Read,
    Write,
}

impl Way {
    /// For a function that the user calls.
    pub(super) fn of(template: &str) -> Option<Self> {
        Some(match template {
            "std/json::parse" => Self::Read,
            "std/json::stringify" | "std/json::pretty" => Self::Write,
            _ => return None,
        })
    }
}

/// A field of a struct, and what `fields()` says about it.
struct Member<'r> {
    field: &'r str,
    ty: &'r Type,
    at: Span,
    /// Its name in JSON.
    name: &'r str,
    is_omitted: bool,
    leave_out: LeaveOut,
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
        self.leave_out != LeaveOut::IfEmpty && !matches!(self.ty, Type::Optional(_))
    }
}

/// The fields of the struct `name`, in their order.
fn members<'r>(registry: &'r TypeRegistry, name: &str) -> Vec<Member<'r>> {
    let said = registry.json_fields.get(registry.declared_name(name));
    let fields = registry.structs.get(name).into_iter().flat_map(|def| &def.fields);
    let member = |(field, ty, at): &'r (String, Type, Span)| {
        let one = said.and_then(|said| said.fields.get(field));
        let leave_out = match one {
            Some(one) if one.omit_empty && can_be_empty(ty) => LeaveOut::IfEmpty,
            Some(one) if one.omit_none && can_be_none(ty) => LeaveOut::IfNone,
            _ => LeaveOut::Never,
        };
        let name = one.and_then(|one| one.name.as_deref()).unwrap_or(field);
        Member { field, ty, at: *at, name, is_omitted: one.is_some_and(|one| one.omit), leave_out }
    };
    fields.map(member).collect()
}

/// True for the types where `OmitEmpty` leaves out some values.
fn can_be_empty(ty: &Type) -> bool {
    match ty {
        Type::Str | Type::StrView | Type::List(_) | Type::Map(..) | Type::Optional(_) => true,
        Type::Ref { inner, .. } => can_be_empty(inner),
        _ => is_json(ty),
    }
}

/// True for an optional, and for a pointer to one.
fn can_be_none(ty: &Type) -> bool {
    match ty {
        Type::Optional(_) => true,
        Type::Ref { inner, .. } => can_be_none(inner),
        _ => false,
    }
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

/// Why a type has no JSON.
pub(super) struct Problem {
    pub(super) message: String,
    /// The field with the wrong type, and what is wrong with it.
    pub(super) label: Option<(Span, String)>,
    pub(super) help: Option<String>,
    /// The type parameter that would need the limit `Codable`.
    param: Option<Type>,
}

/// Whether a type has the trait `Codable`. It needs no `impl` for that, JSON only has to be able to read and write it.
pub(crate) fn is_codable(registry: &TypeRegistry, ty: &Type, here: &[Limit]) -> HasTrait {
    match [Way::Read, Way::Write].into_iter().find_map(|way| problem(registry, ty, way, here)) {
        Some(found) => {
            HasTrait::No { inner: found.param.unwrap_or_else(|| ty.clone()), needs: CODABLE.to_string() }
        }
        None if registry.mentions_stand_in(ty) => HasTrait::Open,
        None => HasTrait::Yes,
    }
}

/// Finds the first type in `ty` that JSON has nothing for. `here` are the limits of the code around it.
pub(super) fn problem(registry: &TypeRegistry, ty: &Type, way: Way, here: &[Limit]) -> Option<Problem> {
    let mut search = Search { registry, way, here, seen: HashSet::new(), field: None, param: None };
    let (why, help) = search.problem(ty)?;
    let does = if way == Way::Read { "read from JSON" } else { "written as JSON" };
    let (message, label) = match search.field {
        Some((owner, field, span)) => {
            (format!("`{owner}` can't be {does} because of its field `{field}`"), Some((span, why)))
        }
        None => (format!("{why}, so it can't be {does}"), None),
    };
    let help = match &search.param {
        Some(Type::Struct(param)) => Some(super::limits::one_more(param, CODABLE, here)),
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
    /// The field that is being looked at: its struct, its name and its place.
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
            Type::Map(key, value) => match &**key {
                Type::StrView if is_read => Some((format!("the key of `{ty}` only points at a text"), Some("use `str`"))),
                Type::Str | Type::StrView | Type::Int(_) if !is_large(key) => self.problem(value),
                _ => Some((format!("names in JSON are text, and `{ty}` has a `{key}` as the key"), None)),
            },
            Type::Optional(inner) => match &**inner {
                Type::Optional(_) => Some((format!("a `{ty}` has two kinds of `none`, and JSON only has `null`"), None)),
                _ => self.problem(inner),
            },
            Type::Struct(name) => {
                if self.registry.stand_ins.contains(name) {
                    if let HasTrait::No { inner, .. } = self.registry.has_trait(ty, CODABLE, self.here) {
                        self.param = Some(inner);
                        return Some((format!("no limit says that a `{ty}` has JSON"), None));
                    }
                    return None;
                }
                if !self.seen.insert(name.clone()) {
                    return None;
                }
                if let Some(found) = self.of_library(name) {
                    return Some(found);
                }
                for member in members(self.registry, name) {
                    if member.is_omitted && !is_read {
                        continue;
                    }
                    let outer = self.field.replace((name.clone(), member.field.to_string(), member.at));
                    if let Some(found) = self.problem(member.ty) {
                        return Some(found);
                    }
                    self.field = outer;
                }
                None
            }
            Type::Enum(name) if name == JSON => None,
            Type::Enum(name) => Some((format!("the enum `{name}` has no JSON yet"), None)),
            _ => Some((format!("JSON has nothing for a `{ty}`"), None)),
        }
    }

    /// Why a type of the library that hides its fields has no JSON, and what to do instead.
    fn of_library(&self, name: &str) -> Option<(String, Option<&'static str>)> {
        let declared = self.registry.declared_name(name);
        let is_private = |field: &str| self.registry.private.contains_key(&format!("{declared}.{field}"));
        if !declared.starts_with("std/") || !self.registry.structs.get(name)?.fields.iter().any(|(f, ..)| is_private(f)) {
            return None;
        }
        let (yet, help) = match (declared, self.way) {
            ("std/collections::BTreeMap", Way::Read) => (" yet", "read a map, and insert its members into the `BTreeMap`"),
            ("std/collections::BTreeMap", Way::Write) => (" yet", "write a map, or a list of its entries"),
            ("std/collections::Set" | "std/collections::Deque", Way::Read) => (" yet", "read a list, and insert its items"),
            ("std/collections::Set" | "std/collections::Deque", Way::Write) => (" yet", "write a list of its items"),
            (_, Way::Read) => ("", "read the values that it is made from"),
            (_, Way::Write) => ("", "write only the values from it that you need"),
        };
        Some((format!("a `{name}` has no JSON{yet}"), Some(help)))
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

/// The structs in `ty` with a private field that `fields()` doesn't name, and that field.
pub(super) fn private_fields(registry: &TypeRegistry, ty: &Type, way: Way) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    each_struct(registry, ty, way, &mut seen, &mut |name| {
        let declared = registry.declared_name(name);
        let said = registry.json_fields.get(declared);
        let fields = registry.structs.get(name).into_iter().flat_map(|def| &def.fields);
        let fields = fields.filter(|(field, _, _)| said.is_none_or(|said| !said.fields.contains_key(field)));
        let mut private = fields.filter(|(field, _, _)| registry.private.contains_key(&format!("{declared}.{field}")));
        found.extend(private.next().map(|(field, _, _)| (name.to_string(), field.clone())));
    });
    found
}

/// Calls `f` for each struct in `ty` that is read or written, also inside of another one.
fn each_struct(registry: &TypeRegistry, ty: &Type, way: Way, seen: &mut HashSet<String>, f: &mut impl FnMut(&str)) {
    match ty {
        Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) | Type::Ref { inner, .. } => {
            each_struct(registry, inner, way, seen, f);
        }
        Type::Map(_, value) => each_struct(registry, value, way, seen, f),
        Type::Struct(name) if seen.insert(name.clone()) => {
            f(name);
            for member in members(registry, name) {
                if way == Way::Read || !member.is_omitted {
                    each_struct(registry, member.ty, way, seen, f);
                }
            }
        }
        _ => {}
    }
}

/// True if a value of the struct `name` can have others of the same type inside.
fn contains_itself(registry: &TypeRegistry, name: &str) -> bool {
    let mut seen = HashSet::new();
    let mut found = false;
    for member in members(registry, name).iter().filter(|member| !member.is_omitted) {
        each_struct(registry, member.ty, Way::Write, &mut seen, &mut |inner| found |= inner == name);
    }
    found
}

/// True if there can be any number of levels in a value of the type `ty`.
fn has_no_end(registry: &TypeRegistry, ty: &Type) -> bool {
    let mut found = false;
    each_struct(registry, ty, Way::Write, &mut HashSet::new(), &mut |name| found |= contains_itself(registry, name));
    found
}

/// True if a value of the type `ty` can have a field with `Omit` in it. A message never shows what is in such a field.
fn has_omitted(registry: &TypeRegistry, ty: &Type) -> bool {
    let mut found = false;
    each_struct(registry, ty, Way::Read, &mut HashSet::new(), &mut |name| {
        found |= members(registry, name).iter().any(|member| member.is_omitted);
    });
    found
}

/// The body that `made` has for the type `ty`, and what the names of types in it stand for. Its places start
/// at `start`. None if there is no JSON for `ty`, which is reported where the user calls it.
pub(super) fn body(
    registry: &TypeRegistry,
    made: Made,
    ty: &Type,
    start: usize,
) -> Option<(Block, HashMap<String, Type>, usize)> {
    let way = if matches!(made, Made::Parse | Made::Read) { Way::Read } else { Way::Write };
    if problem(registry, ty, way, &[]).is_some() {
        return None;
    }
    let is_pretty = made == Made::WritePretty;
    let mut code = Code { fail: "return none", is_pretty, is_deep: is_pretty && has_no_end(registry, ty), ..Code::new(registry) };
    match made {
        Made::Parse => {
            // A text for a `Json` can't have the wrong types, so it doesn't need the messages about them.
            code.fail = match is_json(ty) {
                true => "fail parser.json_error()",
                false if has_omitted(registry, ty) => "fail parser.error_without_values()",
                false => "fail parser.make_error()",
            };
            code.line("let mut state = reader(text)");
            code.line("let parser = &mut state");
            code.line("let level = 0");
            let value = code.read(ty, 0);
            code.line(&format!("if !parser.is_done() {{ {} }}", code.fail));
            code.line(&format!("return {value}"));
        }
        Made::Read => code.read_whole(ty),
        Made::Write | Made::WritePretty => {
            code.write_whole(ty);
            code.flush();
        }
    }
    let text = format!("fn made() {{\n{}}}\n", code.out);
    let (mut tokens, errors) = lexer::lex_with_recovery(&text);
    for token in &mut tokens {
        token.span = token.span.moved(start);
    }
    let (program, wrong) = parser::parse_with_recovery(&tokens);
    let found = errors.first().or(wrong.first());
    assert!(found.is_none(), "the code for `{ty}` is wrong: {found:?}\n{text}");
    let Some(Item::Fn(f)) = program.items.into_iter().next() else {
        unreachable!("it is one function");
    };
    let types = code.types.into_iter().enumerate().map(|(i, ty)| (format!("T{i}"), ty)).collect();
    Some((f.body, types, text.len()))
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
        Type::Enum(_) => "Json.Null".to_string(),
        Type::Array(inner, len) => format!("[{}; {len}]", zero(inner)?),
        _ => return zero(ty),
    })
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
        Self { registry, out: String::new(), types: Vec::new(), names: 0, text: String::new(), has_values: false, fail: "", is_pretty: false, is_deep: false }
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
        let (call, cast) = match ty {
            Type::Bool => ("parser.truth()".to_string(), None),
            Type::Str => ("parser.written()".to_string(), None),
            Type::Char => ("parser.character()".to_string(), None),
            Type::Float(FloatType::F64) => ("parser.float()".to_string(), None),
            Type::Float(FloatType::F32) => ("parser.float32()".to_string(), None),
            Type::Enum(_) => (format!("parser.value(level + {depth})"), None),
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
        let value = match ty {
            Type::Struct(name) => return self.read_struct(name),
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
        let mut cast = String::new();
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
                cast = format!(" as {}", int.as_str());
            }
            // The name comes as a pointer to a `&str`, like every item in code for many types.
            _ => self.line("let key = (*name).copy()"),
        }
        self.line("let at = parser.name_at");
        let read = self.read(value, 1);
        self.line("let count = all.len()");
        self.line(&format!("all[key{cast}] = {read}"));
        self.line("if all.len() == count {\nparser.wrong(at, 23u8, \"\")\nreturn none\n}");
        self.line("}");
        self.line("if parser.err_code != 0u8 { return none }");
        "all".to_string()
    }

    /// The whole body that reads a struct.
    ///
    /// Most texts have the fields in the same order as the struct, without spaces. So it first looks for exactly
    /// the next name, and only reads a name if that isn't there.
    ///
    /// Each way out of the function closes every field again, so there are only a few: after a mistake, the loop
    /// ends, and `parser` knows what it was.
    fn read_struct(&mut self, name: &str) {
        let registry = self.registry;
        let mut fields = members(registry, name);
        // A text that this program wrote doesn't have the fields with `Omit`, so they aren't expected between others.
        fields.sort_by_key(|member| member.is_omitted);
        self.line("parser.next_byte()");
        self.line("let start = parser.at");
        self.line("if !parser.open(123u8, level, \"an object\") { return none }");
        for (i, Member { ty, .. }) in fields.iter().enumerate() {
            let (ty, value) = match empty(ty) {
                Some(value) => ((*ty).clone(), value),
                None => (Type::Optional(Box::new((*ty).clone())), "none".to_string()),
            };
            let of = self.ty(&ty);
            self.line(&format!("let mut f{i}: {of} = {value}"));
        }
        let groups: Vec<_> = fields.chunks(MARKS).collect();
        for i in 0..groups.len() {
            self.line(&format!("let mut seen{i} = 0u64"));
        }
        self.line("let mut is_first = true");
        self.line("let mut next = 0");
        self.line("while true {");
        if !fields.is_empty() {
            self.line("let is_next = when next {");
            for (i, member) in fields.iter().enumerate() {
                let comma = if i == 0 { "" } else { "," };
                self.line(&format!("{i} {{ parser.goes_on({}) }}", literal(&format!("{comma}\"{}\":", escaped(member.name)))));
            }
            self.line("_ { false }\n}");
            self.line("if !is_next {");
        }
        self.line("let name = parser.name(is_first) else { break }");
        let names: Vec<(&str, usize)> = fields.iter().enumerate().map(|(i, member)| (member.name, i)).collect();
        self.find_name(&names, fields.len());
        if !fields.is_empty() {
            self.line("}");
        }
        self.line("is_first = false");
        for i in 0..groups.len() {
            let is_here = match groups.len() {
                1 => format!("next < {}", fields.len()),
                _ => format!("next / {MARKS} == {i} && next < {}", fields.len()),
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
            let value = self.read(member.ty, 1);
            self.line(&format!("f{i} = {value}\n}}"));
        }
        self.line("_ { if !parser.skip(level + 1) { break } }\n}");
        self.line("next += 1");
        self.line("}");
        for (i, group) in groups.iter().enumerate() {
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
        let mut parts = Vec::new();
        for (i, Member { field, ty, .. }) in fields.iter().enumerate() {
            if empty(ty).is_none() {
                self.line(&format!("let g{i} = f{i} else {{ return none }}"));
                parts.push(format!("{field}: g{i}"));
            } else {
                parts.push(format!("{field}: f{i}"));
            }
        }
        let of = self.ty(&Type::Struct(name.to_string()));
        self.line(&format!("return {of}({})", parts.join(", ")));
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

    /// The whole body that writes a value of the type `ty`.
    fn write_whole(&mut self, ty: &Type) {
        match ty {
            Type::Struct(name) => self.write_struct(name),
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
                let line = if self.is_pretty { "out.push_str(is_first ? first : line)" } else { "if !is_first { out.push(',') }" };
                self.line(line);
                self.far("line");
                self.line("is_first = false");
                match &**key {
                    Type::Str => self.line("write_text(out, key)"),
                    Type::StrView => self.line("write_text(out, *key)"),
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
                    me.line(if me.is_pretty { "out.push_str(is_first ? first : line)" } else { "if !is_first { out.push(',') }" });
                    me.far("line");
                    me.line("is_first = false");
                    me.write_member(member.name, ty, place);
                });
            }
            if !fields.is_empty() && self.is_pretty {
                self.line("if !is_first {\nout.push_str(last)");
                self.far("last");
                self.line("}");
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
        if member.leave_out == LeaveOut::IfEmpty && can_be_empty(ty) {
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
        match ty {
            Type::Bool | Type::Int(_) => self.add_value(place),
            Type::Float(FloatType::F64) => self.call(&format!("write_num(out, {place})")),
            Type::Float(FloatType::F32) => self.call(&format!("write_num32(out, {place})")),
            Type::Char => self.call(&format!("write_character(out, {place})")),
            Type::Str => self.call(&format!("write_text(out, &{place})")),
            Type::StrView => self.call(&format!("write_text(out, {place})")),
            Type::Ref { inner, .. } => self.write(inner, &format!("(*{place})"), depth),
            Type::Enum(_) if self.is_pretty => self.call(&format!("write_pretty(out, &{place}, level + {depth})")),
            Type::Enum(_) => self.call(&format!("write_compact(out, &{place}, 0)")),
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
