//! What the errors say that are found in more than one place, and what somebody probably meant with a
//! name that doesn't exist.

use super::fitting::{Fit, plain_text};
use super::json::{self, Way, is_json};
use super::lending::pointed_at;
use super::short_json::pointer_to_copy;
use super::numbers::{becomes_number, is_lent, number_behind, without_signs};
use super::stmts::is_assignable;
use super::written::{Edits, copied, copied_from_behind, copy_without_sign, in_front, is_new, is_place, name_of, with_sign};
use super::*;
use crate::analysis::{METHODS, Method, On, name_of_end};
use crate::diagnostics::suggest_similar;
use crate::docs;
use crate::names::{IN_MODULE, c_name, module_of};
use crate::{slips, stdlib};
use crate::types::{EQUALS, EQUATABLE, IntType, KEY, LetterOp, SigPlaces, TraitDef, built_in_members};

/// A name that can be used, and where it is declared. Something built in has no place.
pub(super) type Known<'n> = (&'n str, Span);

/// The label at a variable that changes and has no `mut`.
pub(super) const NEEDS_MUT: &str = "made without `mut`";

/// How a message ends if a `let mut` is missing. The editor offers that then.
pub(crate) const WITHOUT_MUT: [&str; 3] = ["was made without `mut`", "is a parameter", "was not made with `let mut`"];

pub(super) const BUILTIN_TYPES: &[&str] = &[
    "int", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "float", "f32", "f64",
    "bool", "char", "str",
];

/// Adds the name in `known` that `name` looks like, if there is one, and shows where it is declared.
pub(super) fn or_similar<'n>(
    found: Diagnostic,
    name: &str,
    known: impl IntoIterator<Item = Known<'n>>,
    label: &str,
) -> Diagnostic {
    let is_opposite = |other: &str| matches!((short(name), other), ("get", "set") | ("set", "get"));
    let known: HashMap<&str, Span> = known.into_iter().filter(|(other, _)| !is_opposite(other)).collect();
    let Some(better) = suggest_similar(short(name), known.keys().copied()) else {
        return found;
    };
    // Without the order of the bytes, nobody can say which one was meant.
    let is_order = |end: &&str| ["le", "be"].contains(end);
    let start = better.rsplit_once('_').filter(|(_, end)| is_order(end) && name.rsplit('_').next().is_none_or(|end| !is_order(&end)));
    if let Some((start, _)) = start
        && [format!("{start}_le"), format!("{start}_be")].iter().all(|name| known.contains_key(name.as_str()))
    {
        return found.with_help(format!("did you mean `{start}_le` or `{start}_be`?"));
    }
    let declared = known[better.as_str()];
    found.with_label(declared, label).with_help(format!("did you mean `{better}`?"))
}

/// Adds where the docs have what to use for `name`, if it is one from another language and nothing better was found.
pub(super) fn or_in_docs(found: Diagnostic, name: &str) -> Diagnostic {
    let is_variable = found.code == Some("unknown-variable");
    match docs::instead_of(short(name), is_variable).filter(|_| found.help.is_none()) {
        Some(help) => found.with_help(help),
        None => found,
    }
}

/// Adds which library has to be imported for `name`, if nothing better was found.
pub(super) fn or_in_library(found: Diagnostic, name: &str) -> Diagnostic {
    if found.help.is_some() {
        return found;
    }
    let name = short(name);
    if found.code == Some("unknown-variable") {
        return match stdlib::has_module(name) {
            true => found.with_help(format!("`{name}` is a library. To use it, write `import \"std/{name}\"` at the top of the file")),
            false => found,
        };
    }
    match stdlib::modules_with(name) {
        [] => found,
        [module] => {
            found.with_help(format!("it is in a library: write `import \"std/{module}\"` at the top of the file, and `{module}.{name}(...)`"))
        }
        [first, others @ ..] => {
            let others: Vec<String> = others.iter().map(|other| format!("`std/{other}`")).collect();
            found.with_help(format!(
                "write `import \"std/{first}\"` at the top of the file, and `{first}.{name}(...)`. There is also one in {}",
                others.join(", ")
            ))
        }
    }
}

/// The items that could be meant by `name`: the ones of its own module. What a file imports was looked
/// up before the checker runs.
pub(super) fn in_module_of<'n>(
    name: &str,
    items: impl IntoIterator<Item = Known<'n>>,
) -> impl Iterator<Item = Known<'n>> {
    let module = module_of(name).to_string();
    let here = items.into_iter().filter(move |(full, _)| module_of(full) == module);
    here.map(|(full, span)| (short(full), span))
}

/// A name without its module: `From[std/json::ParseError]` for `std/traits::From[std/json::ParseError]`.
pub(super) fn short(full: &str) -> &str {
    let name = full.split('[').next().unwrap_or(full);
    name.rfind("::").map_or(full, |at| &full[at + 2..])
}

/// `1 argument` or `2 arguments`.
pub(super) fn count(n: usize, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {what}{s}")
}

/// `A`, or `A` and `B`, or `A`, `B`, and `C`.
pub(super) fn listed(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match quoted.as_slice() {
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [start @ .., last] => format!("{}, and {last}", start.join(", ")),
        [] => String::new(),
    }
}

/// How to make two values fit together, if their types are different.
pub(super) fn how_to_fit(a: &Type, b: &Type) -> Option<&'static str> {
    if a.behind_pointers() == b.behind_pointers() && a.behind_pointers().is_numeric() {
        let is_pointer = |ty: &Type| matches!(ty, Type::Ref { .. });
        return match (is_pointer(a), is_pointer(b)) {
            (true, true) => Some("read the values behind the pointers with `*`"),
            (false, false) => None,
            _ => Some("read the value behind the pointer with `*`"),
        };
    }
    let is_letter = |a: &Type, b: &Type| *a == Type::Char && b.is_int();
    let is_number = a.is_numeric() && b.is_numeric() && a != b;
    (is_number || is_letter(a, b) || is_letter(b, a)).then_some("convert one of them with `as`")
}

/// The help for `a == b` or `a < b` with the types `a_ty` and `b_ty`, which aren't the same.
pub(super) fn how_to_compare(a_ty: &Type, a: &Expr, b_ty: &Type, b: &Expr) -> Option<String> {
    letters_or_parts(a_ty, a, b_ty, b).or_else(|| how_to_fit(a_ty, b_ty).map(str::to_string))
}

/// The same if one side is a letter, bytes or a part of a list.
pub(super) fn letters_or_parts(a_ty: &Type, a: &Expr, b_ty: &Type, b: &Expr) -> Option<String> {
    let letter = one_letter(a_ty, b).or_else(|| one_letter(b_ty, a));
    let text = || text_as_bytes(a_ty, b_ty, b).or_else(|| text_as_bytes(b_ty, a_ty, a));
    let whole = || all_items(a_ty, a, b_ty).or_else(|| all_items(b_ty, b, a_ty));
    letter.or_else(text).or_else(whole)
}

/// The help for `a == b`, if one side is a pointer to what the other side is, or if only one of the pointers can change its value.
/// Mostly there is a `*` or a `&` too many.
pub(super) fn how_to_meet(a_ty: &Type, a: &Expr, op: &str, b_ty: &Type, b: &Expr) -> Option<String> {
    let behind = |mut ty: &Type| {
        let mut pointers = 0_u32;
        while let Type::Ref { inner, .. } = ty
            && !is_view(ty)
        {
            (ty, pointers) = (&**inner, pointers + 1);
        }
        (pointers, ty.clone())
    };
    // The sign in front of a side, and the rest of it.
    let parts = |side: &Expr| match &side.kind {
        ExprKind::Unary { op: UnaryOp::Ref, expr } => Some(("&", expr.text_before_dot()?)),
        ExprKind::Unary { op: UnaryOp::RefMut, expr } => Some(("&mut", expr.text_before_dot()?)),
        ExprKind::Unary { op: UnaryOp::Deref, expr } => Some(("*", expr.text_before_dot()?)),
        _ => Some(("", side.text_before_dot()?)),
    };
    let whole = |(sign, rest): &(&str, String)| if *sign == "&mut" { format!("&mut {rest}") } else { format!("{sign}{rest}") };
    let ((a_pointers, a_value), (b_pointers, b_value)) = (behind(a_ty), behind(b_ty));
    if a_value != b_value {
        return None;
    }
    let (left, right) = (parts(a)?, parts(b)?);
    // The value behind the pointer that a side is.
    let value = |side: &(&str, String)| if side.0.starts_with('&') { side.1.clone() } else { format!("*{}", whole(side)) };
    if a_pointers == b_pointers {
        return Some(format!("compare the values: `{} {op} {}`", value(&left), value(&right)));
    }
    let left_is_deeper = a_pointers > b_pointers;
    let (deep, other) = if left_is_deeper { (&left, &right) } else { (&right, &left) };
    let in_order = |deep: String, other: String| match left_is_deeper {
        true => format!("`{deep} {op} {other}`"),
        false => format!("`{other} {op} {deep}`"),
    };
    Some(match (deep.0, other.0) {
        _ if a_pointers.abs_diff(b_pointers) > 1 => return None,
        (_, "*") => format!("leave out the `*`: {}", in_order(whole(deep), other.1.clone())),
        (sign @ ("&" | "&mut"), _) => format!("leave out the `{sign}`: {}", in_order(deep.1.clone(), whole(other))),
        _ => format!("write {}", in_order(value(deep), whole(other))),
    })
}

/// The help for a text where its bytes are needed.
fn text_as_bytes(needed: &Type, actual: &Type, value: &Expr) -> Option<String> {
    let is_list = matches!(needed, Type::List(_)) && is_bytes(needed);
    let is_needed = (is_list || *needed == bytes_view()) && actual.behind_pointers().is_text();
    let text = value.behind_ref().unwrap_or(value).text_before_dot().filter(|_| is_needed)?;
    Some(match is_list {
        true => format!("a list with a copy of its bytes is `{text}.bytes().copy()`"),
        false => format!("the bytes of a text are `{text}.bytes()`"),
    })
}

/// The help for a comparison of a list or an array with a part of one, such as `list == other[1..3]`.
fn all_items(ty: &Type, value: &Expr, other: &Type) -> Option<String> {
    let (Type::List(item) | Type::Array(item, _)) = ty.behind_pointers() else { return None };
    let part = Type::make_ref(false, Type::List(item.clone()));
    let is_quoted = part == bytes_view() && *other == Type::StrView;
    let text = value.text_before_dot().filter(|_| *ty != part && (*other == part || is_quoted))?;
    Some(format!("compare all its items: `{text}[..]`"))
}

/// The help for `'a'` where a text or bytes are needed.
pub(super) fn one_letter_text(needed: &Type, value: &Expr) -> Option<String> {
    let ExprKind::Literal(Literal::Char(letter)) = &value.kind else { return None };
    (*needed == Type::StrView || *needed == bytes_view()).then(|| format!("in double quotes it is a text: `{:?}`", letter.to_string()))
}

/// The help for `"a"` where a letter is needed.
pub(super) fn one_letter(needed: &Type, value: &Expr) -> Option<String> {
    let ExprKind::Literal(Literal::Str(text)) = &value.kind else {
        return None;
    };
    let mut letters = text.chars();
    let (letter, None) = (letters.next()?, letters.next()) else {
        return None;
    };
    let fits = *needed == Type::Char || (*needed == Type::Int(IntType::U8) && letter.is_ascii());
    fits.then(|| format!("a single letter is written `{letter:?}`"))
}

/// For a letter such as `'é'` where a `u8` is needed.
pub(super) fn letter_too_large(c: char) -> String {
    format!("`{c:?}` has {} bytes, so it doesn't fit in a `u8`", c.len_utf8())
}

pub(super) fn takes_self(name: &str, span: Span) -> Diagnostic {
    Diagnostic::error(format!("`{name}` takes `self`"), span)
        .with_code("takes-self")
        .with_help(format!("call it on a value: `value.{name}(...)`"))
}

pub(super) fn takes_no_self(name: &str, owner: &str, span: Span) -> Diagnostic {
    Diagnostic::error(format!("`{name}` does not take `self`"), span)
        .with_code("takes-no-self")
        .with_help(format!("call it as `{owner}.{name}(...)`"))
}

/// The names of the built-in methods of a type.
pub(super) fn built_in_methods(ty: &Type) -> impl Iterator<Item = &'static str> {
    methods_on(ty).map(|m| m.name)
}

/// True if `name` is a built-in method of this type that doesn't change the value.
pub(crate) fn only_reads(ty: &Type, name: &str) -> bool {
    methods_on(ty).any(|m| m.name == name && !m.changes)
}

fn methods_on(ty: &Type) -> impl Iterator<Item = &'static Method> {
    let on: &[On] = match ty.behind_pointers() {
        Type::Str | Type::StrView => &[On::Text],
        Type::List(item) if item.is_text() => &[On::List, On::TextList],
        Type::List(item) if **item == Type::Int(IntType::U8) => &[On::List, On::Bytes],
        Type::Array(item, _) if **item == Type::Int(IntType::U8) => &[On::Array, On::Bytes],
        Type::List(_) => &[On::List],
        Type::Array(..) => &[On::Array],
        Type::Map(..) => &[On::Map],
        Type::Optional(_) => &[On::Optional],
        Type::Float(_) => &[On::Float],
        Type::Int(it) if it.is_signed() => &[On::SignedInt, On::Int],
        Type::Int(IntType::U8) => &[On::UnsignedInt, On::Int, On::Letter],
        Type::Char => &[On::Letter],
        Type::Int(_) => &[On::UnsignedInt, On::Int],
        _ => &[],
    };
    let on_all: &[On] = if on == [On::Optional] { &[On::Any] } else { &[On::Any, On::Value] };
    METHODS.iter().filter(move |m| on_all.contains(&m.on) || on.contains(&m.on))
}

/// True if the language gives the built-in type `owner` something with this name: a constant such as `int.max`, a
/// function such as `char.from`, or a method. The methods of `LetterOp` don't count, because one of the program is used
/// instead of them.
pub(super) fn is_built_in_member(owner: &str, name: &str) -> bool {
    if LetterOp::method(name).is_some() {
        return false;
    }
    let ty = built_in_type(owner);
    built_in_members(owner).iter().any(|member| member == name)
        || ty.is_some_and(|ty| built_in_methods(&ty).any(|method| method == name))
}

/// The type behind one of the names in `BUILTIN_TYPES`.
pub(super) fn built_in_type(name: &str) -> Option<Type> {
    match name {
        "str" => Some(Type::Str),
        "bool" => Some(Type::Bool),
        "char" => Some(Type::Char),
        _ => IntType::from_name(name).map(Type::Int).or_else(|| FloatType::from_name(name).map(Type::Float)),
    }
}

/// What is done to something that can't change.
#[derive(Clone, Copy)]
pub(super) enum Change<'n> {
    /// A call of this method.
    Call(&'n str),
    Assign,
    /// `m[key] = value` in a map.
    Mutate,
    Borrow,
}

/// How an optional is used as if it always had a value.
#[derive(Clone, Copy)]
pub(super) enum OptionalUse<'n> {
    Field(&'n str),
    Method(&'n str),
    /// `dereference`, `index` or `call`.
    Itself(&'static str),
}

/// The error for `&xs[a..b]`: a part of the type `ty` is already a pointer.
pub(super) fn extra_ref(ty: &Type, mutable: bool, span: Span) -> Diagnostic {
    if !mutable {
        return Diagnostic::error(format!("this part is already a `{ty}`"), span)
            .with_code("extra-ref")
            .with_help("leave out the `&`");
    }
    Diagnostic::error(format!("this part is a `{ty}`, so it can only be read"), span)
        .with_code("read-only-part")
        .with_help(match ty {
            Type::StrView => "leave out the `&mut`",
            _ => "change the items through the list itself",
        })
}

/// How to say what a `none` could be.
pub(super) const NONE_NEEDS_TYPE: &str = "say it with a type, such as `let x: int? = none`";

/// Where it is written which type a value has to have.
#[derive(Clone, Copy)]
pub(super) enum Wanted {
    /// Next to the value, or nowhere.
    Here,
    Param(Span),
    Return(Span),
    /// Behind `else`, with the end of what stands before it.
    Else(usize),
}

/// The help for somebody who compares two pointers, but only needs to know if they are the same.
pub(super) fn same_place_instead(left: &Expr, right: &Expr) -> Option<String> {
    let side = |expr: &Expr| match &expr.kind {
        ExprKind::Unary { op: UnaryOp::Ref, expr } => Some(format!("&{}", simple_place(expr)?)),
        _ => simple_place(expr),
    };
    let (left, right) = (side(left)?, side(right)?);
    Some(format!("to ask whether both are the same value in memory, write `same_place({left}, {right})`"))
}

/// `c` or `self.jobs`, as it is written in the program.
pub(super) fn simple_place(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::Field { object, field } => Some(format!("{}.{}", simple_place(object)?, field.name)),
        _ => None,
    }
}

/// What a method of another language is called here, if a value of this type has it.
fn own_method(ty: &Type, name: &str) -> Option<&'static str> {
    slips::method_names(name).iter().copied().find(|here| built_in_methods(ty).any(|method| method == *here))
}

/// The message for a `none` where nothing says what else could be there.
pub(super) const OPEN_NONE: &str = "nothing says what could be here instead of `none`";

/// The error for a built-in method such as `.insert(index, item)` that gets too many arguments, too few, or ones with names.
pub(super) fn wrong_arguments(call: &str, args: &[CallArg], span: Span) -> Diagnostic {
    let inside = call.split_once('(').map_or("", |(_, rest)| rest.trim_end_matches(')'));
    let wanted = if inside.is_empty() { 0 } else { inside.split(", ").count() };
    let names: Vec<&CallArg> = args.iter().filter(|arg| arg.name.is_some()).collect();
    if args.len() != wanted || names.is_empty() {
        let takes = if wanted == 0 { "no arguments".to_string() } else { count(wanted, "argument") };
        return Diagnostic::error(format!("`{call}` takes {takes}, found {}", args.len()), span).with_code("argument-form");
    }
    let change = names.iter().map(|arg| (Span::new(arg.span.start, arg.value.span.start), String::new())).collect();
    let found = Diagnostic::error(format!("the arguments of `{call}` are written without names"), span).with_code("argument-form");
    Diagnostic { help: Some("leave out the names".to_string()), change, ..found }
}

/// Whether this is a call of `str.from_utf8`. With a list of its own it can fail, and with a `&` it gives a `str?`.
fn takes_bytes(expr: &Expr) -> bool {
    let ExprKind::Call { callee, .. } = &expr.kind else { return false };
    let ExprKind::Field { object, field } = &callee.kind else { return false };
    field.name == "from_utf8" && matches!(&object.kind, ExprKind::Ident(name) if name == "str")
}

impl<'a> FnChecker<'a> {
    /// The methods of a struct or enum that can be called here on a value, or else the functions that
    /// can be called on the type itself.
    fn known_methods(&self, owner: &str, on_value: bool) -> Vec<Known<'_>> {
        let template = self.registry.declared_name(owner);
        let ordinary = self.registry.functions.iter().filter(|(_, sig)| sig.has_self == on_value);
        let ordinary =
            ordinary.filter_map(|(key, sig)| Some((key.strip_prefix(owner)?.strip_prefix('.')?, sig.places.name)));
        let generic = self.templates.functions.iter().filter(|(_, t)| t.decl.has_self == on_value);
        let generic =
            generic.filter_map(|(key, t)| Some((key.strip_prefix(template)?.strip_prefix('.')?, t.decl.name.span)));
        let can_use = |name: &str| !name.contains(['[', IN_MODULE]) && !self.registry.is_private(&self.fn_name, owner, name, true);
        ordinary.chain(generic).filter(|(name, _)| can_use(name)).collect()
    }

    /// True for a type parameter without a limit. Only the versions for actual types tell what it has, so nobody sees
    /// an error about the parameter itself, and it needs no help. Finding similar names takes long in a large program.
    pub(super) fn is_open_param(&self, name: &str) -> bool {
        self.registry.stand_ins.contains(name) && !self.registry.limited.contains(name)
    }

    /// Whether this is a type of the library that gives another handle to the same value with `share()`.
    pub(super) fn has_handles(&self, ty: &Type) -> bool {
        TypeRegistry::named(ty).is_some_and(|owner| {
            let own = || self.registry.functions.contains_key(&format!("{owner}.share"));
            self.registry.declared_name(owner).starts_with("std/") && (own() || self.method_template(owner, "share").is_some())
        })
    }

    /// `value.method()`, where the type of the value has no such method.
    pub(super) fn no_method(&mut self, value: &ExprInfo, object: &Expr, method: &Ident) -> Diagnostic {
        let (ty, name) = (&value.ty, &method.name);
        let found =
            Diagnostic::error(format!("`{ty}` has no method `{name}`"), method.span).with_code("no-such-member");
        let owner = TypeRegistry::named(ty);
        if owner.is_some_and(|owner| self.is_open_param(owner)) {
            return found;
        }
        if owner.is_some_and(|owner| self.is_only_a_field(owner, name)) {
            return found.with_help(format!("`{name}` is a field; access it without `()`"));
        }
        if name == "clone"
            && let Some(help) = self.another_handle(ty, object)
        {
            return found.with_help(help);
        }
        let mut own = owner.map(|owner| self.known_methods(owner, true)).unwrap_or_default();
        if let Some(owner) = TypeRegistry::owner_name(ty) {
            own.extend(self.functions_by_traits(owner, true, method.span));
        }
        if let Some(better) = LetterOp::instead_of(name).filter(|_| own.is_empty()) {
            let is_one = LetterOp::is_for(ty.behind_pointers());
            let help = if is_one { format!("write {better}") } else { format!("only a `char` and a `u8` have {better}") };
            return found.with_help(help);
        }
        // In other languages, this takes out a value, and here `remove` gets the number of the item.
        if matches!(ty.behind_pointers(), Type::List(_)) && matches!(name.as_str(), "Remove" | "delete" | "erase") {
            let list = simple_place(object).unwrap_or_else(|| "list".to_string());
            return found.with_help(format!(
                "`{list}.remove(i)` takes out the item with the number `i`. To take out a value, look for it first: `if let i = {list}.index_of(&value) {{ {list}.remove(i) }}`"
            ));
        }
        let is_known = |other: &str| built_in_methods(ty).any(|known| known == other) || own.iter().any(|(known, _)| *known == other);
        if let Some(end) = name_of_end(name, is_known) {
            // Elsewhere, `begin` and `end` are places, and the `peek` of a queue is its first item.
            if !own.is_empty() || matches!(name.as_str(), "begin" | "end" | "peek") {
                return found.with_help(format!("did you mean `{end}`?"));
            }
            let help = format!("this is `.{end}()` in Kraken, and it gives `none` for an empty list");
            return found.with_help(help).with_change(method.span, end);
        }
        if let Some(here) = own_method(ty, name).filter(|_| own.is_empty()) {
            return found.with_help(format!("this is `.{here}()` in Kraken")).with_change(method.span, here);
        }
        if matches!(ty.behind_pointers(), Type::Map(..)) && matches!(name.as_str(), "put" | "set" | "insert") {
            let map = simple_place(object).unwrap_or_else(|| "map".to_string());
            return found.with_help(format!("a key gets its value with `{map}[key] = value`"));
        }
        if matches!(ty.behind_pointers(), Type::Map(..)) && matches!(name.as_str(), "items" | "entries" | "iteritems") {
            let map = simple_place(object).unwrap_or_else(|| "map".to_string());
            return found.with_help(format!("a `for` goes over a map by itself: `for key, value in &{map} {{ ... }}`"));
        }
        if matches!(ty.behind_pointers(), Type::List(_)) && matches!(name.as_str(), "collect" | "iter" | "into_iter" | "to_list" | "toList") {
            return found.with_help(format!("leave out `.{name}()`: `map` and `filter` work with a list and give one back"));
        }
        let built_in = built_in_methods(ty).map(|name| (name, Span::default()));
        let found = or_similar(found, name, built_in.chain(own), "defined here");
        let found = self.with_trait_for(found, ty, method);
        let found = match name.as_str() {
            _ if found.help.is_some() => found,
            "share" => found.with_some_help(self.how_to_share(value, object)),
            "clone" if !self.registry.is_auto_copy(ty.behind_pointers()) => {
                let copy = simple_place(object).and_then(|place| self.copy_of(ty, &place));
                found.with_some_help(copy.map(|copy| format!("write `{copy}`")))
            }
            EQUALS if !self.registry.compared(ty).has_function => found.with_help("compare the two with `==`"),
            KEY if owner.is_some_and(|owner| self.registry.keyed.contains(owner)) => {
                found.with_help("only a map can use its `key`, because each type gives something else there")
            }
            // A file collects nothing that `flush` could write.
            "flush" if owner.is_some_and(|owner| self.registry.declared_name(owner) == "std/fs::File") => {
                found.with_help("a `File` writes at once; `sync()` waits until everything is on the disk")
            }
            _ => found,
        };
        // The docs have no answer for a type of the program.
        if owner.is_some() { found } else { or_in_docs(found, name) }
    }

    /// The help for somebody who wants to copy a value of the library that several can use.
    pub(super) fn another_handle(&self, ty: &Type, object: &Expr) -> Option<String> {
        let place = simple_place(object).unwrap_or_default();
        self.has_handles(ty).then(|| format!("write `{place}.share()` for another handle to the same value"))
    }

    /// The help for `user.share()`, where `user` is an ordinary value. It only says what the compiler takes there.
    fn how_to_share(&mut self, value: &ExprInfo, object: &Expr) -> Option<String> {
        let (inner, registry) = (value.ty.behind_pointers(), self.registry);
        if registry.is_auto_copy(inner) || registry.contains_borrow(inner) || registry.holds_c_pointer(inner) {
            return None;
        }
        let import = "with `import { shared } from \"std/sync\"`";
        let Some(place) = simple_place(object) else {
            let is_new = self.can_give(value, object.span) && value.place.is_none();
            return is_new.then(|| format!("put the value into `shared(...)` first, {import}"));
        };
        let copy = self.copy_of(&value.ty, &place);
        let own = match value.place.is_some() && self.can_give(value, object.span) {
            true => place.clone(),
            false => copy.clone()?,
        };
        let name = place.rsplit('.').next().filter(|name| *name != "self").unwrap_or("value");
        let or_copy = copy.map(|copy| format!(", or give a copy: `{copy}`")).unwrap_or_default();
        Some(format!("write `let {name} = shared({own})` first, {import}{or_copy}"))
    }

    /// How to copy the value at `place`, also if it is behind a pointer there.
    fn copy_of(&self, ty: &Type, place: &str) -> Option<String> {
        let can_copy = |ty: &Type| !matches!(ty, Type::Ref { .. }) && self.registry.can_explicit_copy(ty);
        match ty {
            Type::Ref { mutable, inner } if can_copy(inner) => {
                Some(if *mutable { format!("(*{place}).copy()") } else { format!("{place}.copy()") })
            }
            _ => can_copy(ty).then(|| format!("{place}.copy()")),
        }
    }

    /// Whether `value`, and not only a pointer to it, can move away at `at`.
    fn can_give(&mut self, value: &ExprInfo, at: Span) -> bool {
        if matches!(value.ty, Type::Ref { .. }) {
            return false;
        }
        let given: Vec<usize> = self.closures.iter().map(|closure| closure.given_away.len()).collect();
        let (can_move, _) = self.try_out(|me| {
            let before = me.diagnostics.len();
            me.consume_value(value, at);
            me.diagnostics.len() == before
        });
        for (closure, len) in self.closures.iter_mut().zip(given) {
            closure.given_away.truncate(len);
        }
        can_move
    }

    /// Adds which `impl` is missing, if a trait that can be used here has a function with this name.
    fn with_trait_for(&self, found: Diagnostic, ty: &Type, method: &Ident) -> Diagnostic {
        let Some(owner) = TypeRegistry::owner_name(ty).filter(|_| found.help.is_none()) else { return found };
        let traits = self.registry.traits.iter().filter(|(_, t)| t.is_seen_at(method.span));
        let has_it = |t: &TraitDef| t.functions.iter().any(|f| f.name.name == method.name && f.has_self);
        let Some((name, def)) = traits.filter(|(_, t)| has_it(t)).min_by_key(|(name, _)| *name) else {
            return found;
        };
        // `==` needs no `impl`, and a number can't have one.
        if name == EQUATABLE && !self.registry.compared(ty.behind_pointers()).has_function {
            return found.with_help("two values are compared with `==`");
        }
        let help = format!("the trait `{name}` has it, but there is no `impl {} for {}`", short(name), short(owner));
        found.with_label(def.span, "the trait is defined here").with_help(help)
    }

    /// The help for programs from before a change of the library, where this call was right. `CHANGELOG.md` has these
    /// changes.
    pub(super) fn form_since_change(&self, ty: &Type, object: &Expr, method: &Ident) -> Option<String> {
        if self.registry.declared_name(TypeRegistry::named(ty)?) != "std/sync::Channel" {
            return None;
        }
        let channel = simple_place(object).unwrap_or_else(|| "c".to_string());
        let name = &method.name;
        let form = match name.as_str() {
            "send" | "try_send" | "send_timeout" => format!("`{channel}.sender.{name}(...)`"),
            "recv" | "try_recv" => format!("`{channel}.receiver.{name}()`"),
            "recv_timeout" => format!("`{channel}.receiver.{name}(...)`"),
            "close_channel" => format!("`{channel}.sender.close()`"),
            "close" => format!("`{channel}.sender.close()` or `{channel}.receiver.close()`"),
            "share" | "clone_handle" | "clone" => format!(
                "give the task the one that it needs, `{channel}.sender` or `{channel}.receiver`. For more tasks, both \
                 have `share()`, but a receiver waits until every sender is gone"
            ),
            _ => return None,
        };
        Some(format!("a channel has two ends now: {form}"))
    }

    /// The help for reading a `Mutex` without its lock, such as `count.get()`.
    pub(super) fn only_with_lock(&self, ty: &Type, object: &Expr, method: &Ident) -> Option<String> {
        let owner = TypeRegistry::named(ty)?;
        let is_reading = matches!(method.name.as_str(), "get" | "read" | "load" | "value" | "copy" | "lock");
        if !is_reading || self.registry.declared_name(owner) != "std/sync::Mutex" {
            return None;
        }
        let (_, inner, _) = self.registry.structs.get(owner)?.fields.iter().find(|(name, ..)| name == "_t")?;
        let Type::Array(inner, _) = inner else { return None };
        let value = if self.registry.is_auto_copy(inner) { "*value" } else { ".." };
        let mutex = simple_place(object).unwrap_or_else(|| "m".to_string());
        Some(format!("only a function that has the lock can read the value: `{mutex}.with_lock(|value| {value})`"))
    }

    /// `User.create()`, where `User` has no such function.
    pub(super) fn no_function(&self, owner: &str, member: &Ident) -> Diagnostic {
        let name = &member.name;
        let found =
            Diagnostic::error(format!("`{owner}` has no method `{name}`"), member.span).with_code("no-such-member");
        if self.is_open_param(owner) {
            return found;
        }
        let mut known = self.known_methods(owner, false);
        known.extend(self.functions_by_traits(owner, false, member.span));
        or_similar(found, name, known, "defined here")
    }

    /// `value.field`, where the type of the value has no such field.
    pub(super) fn no_field(&self, ty: &Type, field: &Ident) -> Diagnostic {
        if let Type::CPtr { .. } = ty {
            return c_types::only_c_reads(self.registry, ty, field.span);
        }
        let name = &field.name;
        let found =
            Diagnostic::error(format!("`{ty}` has no field `{name}`"), field.span).with_code("no-such-member");
        let owner = TypeRegistry::named(ty);
        if owner.is_some_and(|owner| self.is_open_param(owner)) {
            return found;
        }
        let is_method = built_in_methods(ty).any(|method| method == name)
            || owner.is_some_and(|owner| self.known_methods(owner, true).iter().any(|(method, _)| method == name));
        if is_method {
            return found.with_help(format!("`{name}` is a method; call it with `.{name}()`"));
        }
        if let Some(here) = own_method(ty, name).filter(|_| owner.is_none()) {
            return found.with_help(format!("this is `.{here}()` in Kraken")).with_change(field.span, format!("{here}()"));
        }
        if is_json(ty) {
            let help = format!("use `.get(\"{name}\")`, or read the text into a struct: `let value: User = ");
            return found.with_help(help + "json.parse(text) ...`");
        }
        match owner {
            Some(owner) => or_similar(found, name, self.known_fields(owner), "defined here"),
            None => or_in_docs(found, name),
        }
    }

    /// The fields of a struct that can be used here.
    pub(super) fn known_fields(&self, owner: &str) -> Vec<Known<'_>> {
        let mut fields = self.registry.known_fields(owner);
        fields.retain(|(name, _)| !self.registry.is_private(&self.fn_name, owner, name, false));
        fields
    }

    pub(super) fn no_variant(&self, owner: &str, name: &str, span: Span) -> Diagnostic {
        let found =
            Diagnostic::error(format!("`{owner}` has no variant `{name}`"), span).with_code("no-such-member");
        let variants: Vec<Known> = match (self.registry.enums.get(owner), self.templates.types.get(owner)) {
            (Some(def), _) => def.variants.iter().map(|v| (v.name.as_str(), v.span)).collect(),
            (None, Some(Item::Enum(e))) => e.variants.iter().map(|v| (v.name.name.as_str(), v.name.span)).collect(),
            _ => Vec::new(),
        };
        or_similar(found, name, variants, "defined here")
    }

    fn trait_as_value(&self, name: &str, span: Span) -> Option<Diagnostic> {
        let def = self.registry.traits.get(name)?;
        let found = Diagnostic::error(format!("`{name}` is a trait, so there is no value of it"), span);
        Some(found.with_code("trait-as-value").with_label(def.span, "defined here"))
    }

    /// The constants that code at this place can use, if it is in this module.
    pub(super) fn constants_near(&self, module: &str, at: Span) -> impl Iterator<Item = Known<'_>> {
        let starts = &self.registry.file_starts;
        let of_c = c_name(starts.partition_point(|start| *start <= at.start).saturating_sub(1), "");
        self.registry.consts.iter().filter_map(move |(key, def)| {
            let is_here = module_of(key) == module || key.starts_with(&of_c);
            is_here.then(|| (short(key), def.span))
        })
    }

    /// What to write for a field or a function of the type around this function, if there is no `self.` or `User.` before its
    /// `name`.
    fn needs_owner(&self, name: &str, is_function: bool, span: Span) -> Option<(String, Edits)> {
        let (own, name) = (self.lookup_var("self"), short(name));
        let owner = match own {
            Some(id) => TypeRegistry::named(&self.vars[id].ty)?,
            None => self.fn_name.split_once('.')?.0,
        };
        let has = |known: Vec<Known>| known.iter().any(|(known, _)| *known == name);
        let is_there = match is_function {
            true => has(self.known_methods(owner, true)) || has(self.functions_by_traits(owner, true, span)),
            false => self.registry.structs.get(owner).is_some_and(|def| def.fields.iter().any(|(field, ..)| field == name)),
        };
        let before = |new: String| vec![(Span::new(span.start, span.start), new)];
        if !is_there {
            let ty = short(self.registry.declared_name(owner));
            let is_of_type = is_function && has(self.known_methods(owner, false));
            return is_of_type.then(|| (format!("`{name}` is a function of `{ty}`"), before(format!("{ty}."))));
        }
        let what = if is_function { "method" } else { "field" };
        Some(match own {
            Some(_) => (format!("`{name}` is a {what} of `self`"), before("self.".to_string())),
            None => {
                let help = format!("`{name}` is a {what}, and this function has no `self`. Take `&self` as its first parameter, and write `self.{name}`");
                (help, Vec::new())
            }
        })
    }

    /// The error for a name that isn't there. If it `is_assigned`, a constant can't be meant.
    pub(super) fn unknown_variable(&self, name: &str, span: Span, is_assigned: bool) -> Diagnostic {
        if let Some(found) = self.trait_as_value(name, span) {
            return found;
        }
        let found = Diagnostic::error(format!("cannot find variable `{name}`"), span).with_code("unknown-variable");
        if let Some((help, change)) = self.needs_owner(name, false, span) {
            return Diagnostic { help: Some(help), change, ..found };
        }
        let variables = self.scopes.iter().flatten().map(|(name, id)| (name.as_str(), self.vars[*id].decl_span));
        let consts = self.constants_near(module_of(name), span).filter(|_| !is_assigned);
        if let Some(here) = slips::value_name(short(name)).filter(|_| !is_assigned) {
            return found.with_help(format!("this is written `{here}`")).with_change(span, here);
        }
        // A variable hides a constant with the same name.
        let found = or_in_library(or_in_docs(or_similar(found, name, consts.chain(variables), "declared here"), name), name);
        match found.help {
            None if is_assigned => found.with_help("a new variable is made with `let`").with_change(Span::new(span.start, span.start), "let "),
            _ => found,
        }
    }

    pub(super) fn unknown_function(&self, name: &str, span: Span) -> Diagnostic {
        if let Some(found) = self.trait_as_value(name, span) {
            return found;
        }
        let found = Diagnostic::error(format!("cannot find function `{name}`"), span).with_code("unknown-function");
        if self.named_closure.as_deref() == Some(name) {
            return found.with_help("a closure can't call itself: write a function with a name for that");
        }
        if let Some((help, change)) = self.needs_owner(name, true, span) {
            return Diagnostic { help: Some(help), change, ..found };
        }
        if let Some(here) = slips::function_name(short(name)) {
            return found.with_help(format!("this is `{here}` in Kraken")).with_change(span, here);
        }
        let ordinary = self.registry.functions.iter().map(|(key, sig)| (key.as_str(), sig.places.name));
        let generic = self.templates.functions.iter().map(|(key, t)| (key.as_str(), t.decl.name.span));
        let is_plain = |(key, _): &Known| *key != "main" && !key.contains(['.', '[', '#']);
        let is_struct = |name: &str| {
            self.registry.structs.contains_key(name) || matches!(self.templates.types.get(name), Some(Item::Struct(_)))
        };
        let types = self.registry.type_places.iter().map(|(key, span)| (key.as_str(), *span));
        let structs = types.filter(|(key, _)| is_struct(key));
        let own = in_module_of(name, ordinary.chain(generic).filter(is_plain).chain(structs));
        let built_in = ["print", "str", "read_file", "assert", "replace", "same_place"].map(|name| (name, Span::default()));
        or_in_library(or_in_docs(or_similar(found, name, built_in.into_iter().chain(own), "defined here"), name), name)
    }

    /// The error for a call of a function that isn't there. In other languages, `len(xs)` is one, and here it is a method.
    pub(super) fn unknown_call(&self, name: &str, args: &[CallArg], callee: Span, span: Span) -> Diagnostic {
        let mut found = self.unknown_function(name, callee);
        if self.needs_owner(name, true, callee).is_some() {
            return found;
        }
        if slips::function_name(name) == Some("print")
            && let Some(CallArg { value, .. }) = args.first()
            && let ExprKind::Literal(Literal::Str(text)) = &value.kind
        {
            let is_c = name == "printf";
            if slips::has_places(text) || (is_c && text.contains('%')) {
                return Diagnostic { change: Vec::new(), ..found.with_help(slips::VALUES_IN_TEXT) };
            }
            if is_c {
                let end = value.span.end;
                if text.ends_with('\n') && plain_text(value).is_some() {
                    found.change.push((Span::new(end - 3, end - 1), String::new()));
                }
                return found.with_help("this is `print` in Kraken, and it ends the line by itself");
            }
        }
        let is_simple = |arg: &CallArg| {
            arg.name.is_none()
                && !arg.value.span.is_hidden()
                && matches!(
                    arg.value.kind,
                    ExprKind::Ident(_) | ExprKind::Literal(_) | ExprKind::Field { .. } | ExprKind::Call { .. } | ExprKind::Index { .. }
                )
        };
        if !args.iter().all(is_simple) {
            return found;
        }
        let places: Vec<Span> = args.iter().map(|arg| arg.value.span).collect();
        // Writes `first` before the arguments, `middle` between two of them, and `last` after them.
        let around = |first: &str, middle: &str, last: &str| {
            let starts = std::iter::once((callee.start, first)).chain(places.iter().map(|place| (place.end, middle)));
            let ends = places.iter().map(|place| place.start).chain([span.end]);
            let mut change: Vec<_> = starts.zip(ends).map(|((from, new), to)| (Span::new(from, to), new.to_string())).collect();
            change.last_mut().expect("there is an argument").1 = last.to_string();
            change
        };
        let (help, change) = match (name, args) {
            ("range", [_]) => ("the numbers from `0` up to it are written `0..n`".to_string(), around("0..", "", "")),
            ("range", [_, _]) => ("the numbers from one to another are written `a..b`".to_string(), around("", "..", "")),
            ("int" | "Int" | "parseInt" | "Atoi" | "Number", [arg]) => self.as_number(arg, "int", "parse_int", around),
            ("float" | "Float" | "parseFloat", [arg]) => self.as_number(arg, "float", "parse_float", around),
            ("max" | "min", [_]) => {
                let (larger, largest) = if name == "max" { ("larger", "largest") } else { ("smaller", "smallest") };
                let help = format!("`a.{name}(b)` is the {larger} one of two numbers. For a list, go over it with a `for`, and keep the {largest} one");
                (help, Vec::new())
            }
            ("max" | "min", [_, _]) => (format!("this is a method: `a.{name}(b)`"), around("", &format!(".{name}("), ")")),
            (_, [_]) => match slips::method_names(name) {
                [here, ..] => (format!("this is a method: `x.{here}()`"), around("", "", &format!(".{here}()"))),
                [] => return found,
            },
            _ => return found,
        };
        Diagnostic { help: Some(help), change, labels: Vec::new(), ..found }
    }

    /// `int(x)` and `float(x)`. A text is read, and another number is converted.
    fn as_number(
        &self,
        arg: &CallArg,
        ty: &str,
        read: &str,
        around: impl Fn(&str, &str, &str) -> Vec<(Span, String)>,
    ) -> (String, Vec<(Span, String)>) {
        let is_text = match &arg.value.kind {
            ExprKind::Literal(Literal::Str(_)) => Some(true),
            ExprKind::Literal(Literal::Int { .. } | Literal::Float { .. }) => Some(false),
            ExprKind::Ident(name) => self.lookup_var(name).and_then(|id| match self.vars[id].ty.behind_pointers() {
                Type::Str | Type::StrView => Some(true),
                Type::Int(_) | Type::Float(_) => Some(false),
                _ => None,
            }),
            _ => None,
        };
        match is_text {
            Some(true) => (format!("a text is read with `{read}()`"), around("", "", &format!(".{read}()"))),
            Some(false) => (format!("another number becomes one with `as {ty}`"), around("", "", &format!(" as {ty}"))),
            None => (format!("write `x as {ty}` for a number, and `x.{read}()` for a text"), Vec::new()),
        }
    }

    pub(super) fn wrong_arguments(&mut self, call: &str, args: &[CallArg], span: Span) {
        self.report(wrong_arguments(call, args, span));
    }

    /// The error for a `none`, a `[]` or a `[:]` that could have any type. `ty` is one of them.
    pub(super) fn open_type(&self, message: &str, ty: &str, value: &str, span: Span) -> Diagnostic {
        let found = Diagnostic::error(message, span).with_code("cannot-infer");
        if let Some(RemainingScope { remaining: [Stmt { kind: StmtKind::Let { name, ty: None, value: given, .. }, .. }, ..], .. }) =
            self.remaining_scopes.last()
            && given.span == span
        {
            let place = Span::new(name.span.end, name.span.end);
            return found.with_help("say it with a type, such as").with_change(place, format!(": {ty}"));
        }
        found.with_help(format!("say it with a type, such as `let x: {ty} = {value}`"))
    }

    /// The error for changing something that can't change. Without a place, it is a temporary value.
    pub(super) fn cannot_change(&self, change: Change, place: Option<&PlaceInfo>, span: Span) -> Diagnostic {
        if let Some(place) = place.filter(|p| p.through_immutable_ref) {
            return self.only_reads(change, place, span);
        }
        if let Some(id) = place.and_then(|p| p.root) {
            return self.made_without_mut(change, id, span);
        }
        if place.is_some_and(|p| p.is_const) {
            let doing = match change {
                Change::Call(method) => format!("call `.{method}()` on a constant"),
                Change::Assign | Change::Mutate => "assign to a constant".to_string(),
                Change::Borrow => "borrow a constant as `&mut`".to_string(),
            };
            return Diagnostic::error(format!("cannot {doing}"), span).with_code("changed-constant");
        }
        let found = match change {
            Change::Call(method) => Diagnostic::error(format!("cannot call `.{method}()` on a temporary value"), span)
                .with_help("store it in a `let mut` variable first"),
            Change::Assign | Change::Mutate => Diagnostic::error("cannot assign to a temporary value", span),
            Change::Borrow => Diagnostic::error("cannot take `&mut` of a temporary value", span),
        };
        found.with_code(CHANGED_TEMPORARY)
    }

    /// The error for changing the variable `id`, which was made without `mut`.
    fn made_without_mut(&self, change: Change, id: VarId, span: Span) -> Diagnostic {
        let VarInfo { name, ty, decl_span, .. } = &*self.vars[id];
        let is_let = self.first_values.get(decl_span).is_some_and(|value| !generics::is_from_iterator(value));
        let is_param = self.is_param(id);
        let [without, parameter, other] = WITHOUT_MUT;
        let why = match is_param {
            true => parameter,
            false if is_let => without,
            false => other,
        };
        let message = match change {
            Change::Assign | Change::Mutate => format!("cannot change `{name}`, because it {why}"),
            Change::Call(method) => format!("cannot change `{name}` with `.{method}()`, because `{name}` {why}"),
            Change::Borrow => format!("cannot use `&mut` on `{name}`, because it {why}"),
        };
        let found = Diagnostic::error(message, span).with_code("not-mutable");
        if let Some((help, change)) = self.needs_source(id, None, false) {
            let label = if is_let { NEEDS_MUT } else { "made here" };
            return Diagnostic { help: Some(help), change, ..found.with_label(*decl_span, label) };
        }
        if is_let {
            if let Some(help) = self.copy_or_itself(name, ty, *decl_span) {
                return found.with_label(*decl_span, NEEDS_MUT).with_help(help);
            }
            let before = Span::new(decl_span.start, decl_span.start);
            return found.with_label(*decl_span, NEEDS_MUT).with_help("write `let mut`").with_change(before, "mut ");
        }
        let found = found.with_label(*decl_span, "made here");
        let own = if name == "self" { "new" } else { name };
        let first = format!("make a variable from it first: `let mut {own} = {name}`");
        let of_caller = Type::make_ref(true, ty.clone());
        let help = match name.as_str() {
            "self" => format!("{first}. To change the value itself, take `&mut self`"),
            _ if is_param && !matches!(ty, Type::Ref { .. }) => {
                format!("{first}. To change the value of the caller instead, take `{name}: {of_caller}`")
            }
            _ => first,
        };
        found.with_help(help)
    }

    /// The error for changing something behind a `&`.
    fn only_reads(&self, change: Change, place: &PlaceInfo, span: Span) -> Diagnostic {
        let var = place.root.filter(|_| place.deref_of_imm_var).map(|id| (id, &*self.vars[id]));
        let what = var.map_or("this".to_string(), |(_, var)| format!("what `{}` points at", var.name));
        let why = var.map_or("it is behind a `&`".to_string(), |(_, var)| format!("`{}` is a `&`", var.name));
        let message = match change {
            Change::Assign | Change::Mutate => format!("cannot change {what}, because {why}"),
            Change::Call(method) => format!("cannot change {what} with `.{method}()`, because {why}"),
            Change::Borrow => format!("cannot use `&mut` on {what}, because {why}"),
        };
        let found = Diagnostic::error(message, span).with_code("read-only-borrow");
        let Some((id, VarInfo { name, ty: Type::Ref { inner, .. }, decl_span, .. })) = var else {
            return found.with_note("a `&` can only read, and a `&mut` can also change");
        };
        let found = found.with_label(*decl_span, "can only read");
        if self.is_param(id) {
            return found.with_help(match name.as_str() {
                "self" => "take `&mut self`".to_string(),
                _ => format!("take `{name}: {}`, and pass it with `&mut`", Type::make_ref(true, (**inner).clone())),
            });
        }
        if let Some((help, change)) = self.needs_source(id, None, false) {
            return Diagnostic { help: Some(help), change, ..found };
        }
        let source = self.first_values.get(decl_span).and_then(|value| Some((value.span, value.behind_ref()?)));
        let Some((at, ExprKind::Ident(source))) = source.map(|(at, value)| (at, &value.kind)) else {
            return found.with_note("a `&` can only read, and a `&mut` can also change");
        };
        let after = Span::new(at.start + 1, at.start + 1);
        match self.lookup_var(source).is_some_and(|id| self.vars[id].is_mut) {
            true => found.with_help(format!("point at `{source}` with `&mut`")).with_change(after, "mut "),
            false => found.with_help(format!("point at it with `&mut {source}`, and make it with `let mut {source}`")),
        }
    }

    /// Notes that the program asks whether `value` is `none`.
    pub(super) fn asks_for_none(&mut self, value: &Expr) {
        if let ExprKind::Ident(name) = &value.kind
            && let Some(id) = self.lookup_var(name)
        {
            self.asked_for_none.insert(self.vars[id].decl_span);
        }
    }

    /// The error for using the optional `object` before the `none` has been handled.
    pub(super) fn optional_used(&self, used: OptionalUse, object: &Expr, ty: &Type, span: Span) -> Diagnostic {
        let variable = match &object.kind {
            ExprKind::Ident(name) => self.lookup_var(name).map(|id| &self.vars[id]),
            _ => None,
        };
        let on = match variable {
            Some(var) => format!("optional value `{}`", var.name),
            None => format!("optional `{ty}`"),
        };
        let message = match used {
            OptionalUse::Field(field) => format!("cannot access `.{field}` on {on}"),
            OptionalUse::Method(method) => format!("cannot call `.{method}()` on {on}"),
            OptionalUse::Itself(verb) => format!("cannot {verb} optional `{ty}` directly"),
        };
        let found = Diagnostic::error(message, span).with_code("optional-value");
        let Some(VarInfo { name, decl_span, declared_depth, .. }) = variable.map(|var| &**var) else {
            return found.with_help("it can be `none`. Put it in a variable first: `let value = ... else { return }`");
        };
        let found = found
            .with_label(*decl_span, format!("has type `{ty}` (may be `none`)"))
            .with_primary_label(format!("`{name}` can be `none` here"));
        if self.asked_for_none.contains(decl_span) {
            let both = format!("`if let {name} = {name} {{ ... }}`, or `let {name} = {name} else {{ return }}`");
            return found.with_help(format!("ask for the `none` and get the value in one step: {both}"));
        }
        let help = "say what happens if it is `none`";
        // There, a `return` would leave out all the rounds that come after this one.
        let is_in_loop = |scope: &RemainingScope| scope.loop_depth.is_some_and(|depth| depth <= *declared_depth);
        if !self.in_closure() && self.remaining_scopes.iter().any(is_in_loop) {
            return found.with_help(format!("{help}, such as `let {name} = ... else {{ continue }}` to go on with the next round"));
        }
        let value = self.first_values.get(decl_span).filter(|value| !value.span.is_hidden() && value.let_else_block().is_none());
        // `let user: User? = find(1)` would need another type too.
        let is_short = self.return_type == Type::Void && !self.in_closure() && self.env.is_empty() && !self.with_type.contains_key(decl_span);
        match value.filter(|_| is_short) {
            Some(value) => {
                let end = Span::new(value.span.end, value.span.end);
                found.with_help(help).with_change(end, " else { return }")
            }
            None => found.with_help(format!("{help}, such as `let {name} = ... else {{ return }}`")),
        }
    }

    /// True inside a `test`, which returns nothing and can't fail.
    pub(super) fn is_test(&self) -> bool {
        self.fn_name.contains('#')
    }

    /// The error for `try` or `fail` in a function that can't fail. `err` is the type of the error.
    pub(super) fn cannot_fail_here(&self, word: &str, err: &Type, span: Span) -> Diagnostic {
        if self.in_closure() {
            let message = format!("cannot use `{word}` in this closure, because the function that calls it doesn't expect an error");
            let help = match word {
                "try" => "handle the error with `else err { ... }`, or use a loop instead of the closure",
                _ => "use a loop instead of the closure",
            };
            return Diagnostic::error(message, span).with_help(help);
        }
        let name = &self.short_name;
        let message = match self.is_test() {
            true => format!("cannot use `{word}` inside a test block"),
            false => format!("cannot use `{word}` in `{name}` because it does not declare `fails`"),
        };
        let found = Diagnostic::error(message, span);
        let handle = "handle the error with `else err { ... }`";
        let help = match word {
            "try" if self.is_test() => Some(handle.to_string()),
            "try" if self.fn_name == "main" => Some(format!("`main` cannot declare `fails`; {handle}")),
            _ if self.is_test() || self.fn_name == "main" || err.is_error() => None,
            "try" => Some(format!("add `fails {err}` to `{name}`, or {handle}")),
            _ => Some(format!("add `fails {err}` to `{name}`")),
        };
        found.with_some_help(help)
    }

    /// The code for a mistake in this function. A generic one is only reported for the versions that
    /// are used.
    pub(super) fn code_here(&self, code: &'static str) -> &'static str {
        if self.kind == BodyKind::Alone { "in-generic-function" } else { code }
    }

    /// How messages name the function or the closure that is checked.
    pub(super) fn this_function(&self) -> String {
        match self.in_closure() {
            true => self.short_name.clone(),
            false => format!("`{}`", self.short_name),
        }
    }

    /// The error for `return value` in a function that returns nothing.
    pub(super) fn returns_nothing(&self, span: Span) -> Diagnostic {
        let what = match self.is_test() && !self.in_closure() {
            true => "a test".to_string(),
            false => self.this_function(),
        };
        let header = self.sig.as_ref().map_or(Span::default(), |sig| sig.places.name);
        Diagnostic::error(format!("{what} returns nothing, so `return` cannot take a value"), span)
            .with_code(self.code_here("return-in-void"))
            .with_label(header, "returns nothing")
    }

    /// The name of the function that `expr` calls, and where its signature is.
    pub(super) fn call_in<'e>(&self, expr: &'e Expr) -> (Option<(&'e str, Span)>, SigPlaces) {
        let mut call = expr;
        while let ExprKind::Try(inner)
        | ExprKind::ElseValue { expr: inner, .. }
        | ExprKind::ElseBlock { expr: inner, .. } =
            &call.kind
        {
            call = inner;
        }
        let mut called = call;
        while let ExprKind::Call { callee: inner, .. } | ExprKind::TypeArgs { object: inner, .. } = &called.kind {
            called = inner;
        }
        let name = match &called.kind {
            ExprKind::Ident(name) => Some((name.as_str(), called.span)),
            ExprKind::Field { field, .. } => Some((field.name.as_str(), field.span)),
            _ => None,
        };
        (name, self.callees.get(&call.span).copied().unwrap_or_default())
    }

    /// The error for using what `expr` gives, which is nothing.
    pub(super) fn gives_nothing(&self, expr: &Expr) -> Diagnostic {
        let (name, places) = self.call_in(expr);
        let message = match name {
            Some((name, _)) => format!("`{name}` does not return a value"),
            None => "this expression does not produce a value".to_string(),
        };
        let found = Diagnostic::error(message, expr.span).with_code("no-value");
        match name.and_then(|(name, at)| Some((name, self.gives_nothing_because.get(&at)?))) {
            Some((name, at)) => found.with_label(*at, format!("gives nothing, so `{name}` gives nothing either")),
            None => found.with_label(places.name, "returns nothing"),
        }
    }

    /// Adds to `found` why the call in `expr` can't fail, if that is because of the function that it gets.
    pub(super) fn why_no_error(&self, expr: &Expr, found: Diagnostic) -> Diagnostic {
        let (name, _) = self.call_in(expr);
        match name.and_then(|(name, at)| Some((name, self.cannot_fail_because.get(&at)?))) {
            Some((name, at)) => found.with_label(*at, format!("can't fail, so `{name}` can't fail either")),
            None => found,
        }
    }

    /// The error for leaving out what happens if `expr` fails.
    pub(super) fn unhandled_error(&self, ty: &Type, expr: &Expr) -> Diagnostic {
        let fit = match ty {
            Type::Fallible { ok, err } if !takes_bytes(expr) => self.if_it_fails(ok, err, expr),
            _ => None,
        };
        self.unhandled_error_with(ty, expr, fit)
    }

    /// The same, with what to write.
    pub(super) fn unhandled_error_with(&self, ty: &Type, expr: &Expr, fit: Option<Fit>) -> Diagnostic {
        let Type::Fallible { err, .. } = ty else { unreachable!("only a call that can fail has an error") };
        let (name, places) = self.call_in(expr);
        let message = match (name, &expr.kind) {
            (Some((name, _)), ExprKind::Call { .. }) => format!("unhandled error from `{name}`"),
            _ => format!("unhandled error on `{ty}`"),
        };
        // `save() else _ {}` only works if nobody needs a value.
        let gives_nothing = matches!(ty, Type::Fallible { ok, .. } if **ok == Type::Void);
        let ignore = if gives_nothing { ", or write `else _ {}` if it doesn't matter" } else { "" };
        let handle = format!("handle the error with `else err {{ ... }}`{ignore}");
        let help = match &self.error_type {
            Some(own) if own == &**err => {
                format!("use `try ...` to pass the error to the caller, or `else err {{ ... }}` to handle it here{ignore}")
            }
            _ if takes_bytes(expr) => format!("{handle}, or borrow the list with `&` to get a `str?`"),
            None if self.fn_name != "main" && !self.is_test() && !self.in_closure() => {
                format!("{handle}, or add `fails {err}` to `{}` and use `try`", self.short_name)
            }
            _ => handle.to_string(),
        };
        // The message doesn't say which types these are.
        let is_open = self.is_open(ty);
        let found = Diagnostic::error(message, expr.span)
            .with_code(if is_open { "unhandled-error-of-version" } else { "unhandled-error" });
        let found = match fit {
            Some(fit) => fit.on(found),
            None => found.with_help(help),
        };
        let found = match name {
            Some((name, _)) if self.is_not_received(err) => {
                let now = match name {
                    "try_recv" => "there is nothing now (`Empty`)",
                    _ => "nothing came in time (`TimedOut`)",
                };
                let why = format!("{now}, or all senders are gone (`NoSender`)");
                found.with_note(format!("`{name}` gives no `none`. Its error says why there is no value: {why}"))
            }
            _ => found,
        };
        if places.error == Span::default() {
            return found;
        }
        found
            .with_label(places.error, format!("can fail with `{err}`"))
            .with_primary_label("error is not handled here")
    }

    /// True for the error of `try_recv` and `recv_timeout`.
    pub(super) fn is_not_received(&self, err: &Type) -> bool {
        matches!(err, Type::Enum(name) if self.registry.declared_name(name) == "std/sync::NotReceived")
    }

    /// True for a number, and for a variable that has one.
    pub(super) fn is_plain_number(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Literal(literal) => matches!(literal, Literal::Int { .. } | Literal::Float { .. }),
            ExprKind::Ident(name) => self.lookup_var(name).is_some_and(|id| matches!(self.vars[id].ty, Type::Int(_) | Type::Float(_))),
            _ => false,
        }
    }

    /// The error for `2 ** 3`, which is read as `2 * (*3)`.
    pub(super) fn no_power(&self, number: &Expr, times: &Expr, span: Span) -> Diagnostic {
        let found = Diagnostic::error("there is no `**` in Kraken", span).with_code("operand-type");
        let times = match &times.kind {
            ExprKind::Literal(Literal::Int { value, .. }) => usize::try_from(*value).ok().filter(|n| (2..=4).contains(n)),
            _ => None,
        };
        let is_short = matches!(number.kind, ExprKind::Literal(_) | ExprKind::Ident(_));
        match (number.text_before_dot(), times) {
            (Some(text), Some(times)) if is_short => {
                let product = vec![text.to_string(); times].join(" * ");
                found.with_help(format!("write `{product}`")).with_change(span, product)
            }
            _ => found.with_help("for a `float`, `math.pow(x, y)` in `std/math` does that. An `int` is multiplied in a loop"),
        }
    }

    /// The error for a `*` in front of something that isn't a pointer.
    pub(super) fn needs_pointer(&self, expected: Option<&Type>, ty: &Type, inner: &Expr, span: Span) -> Diagnostic {
        let name = inner.text_before_dot().map(|text| format!("`{text}`"));
        let on = name.as_ref().map_or(String::new(), |name| format!(" on {name}"));
        let found = Diagnostic::error(format!("cannot use `*`{on}, because it isn't a pointer"), span).with_code("operand-type");
        // In generic code, it can be a pointer with other types. And `x = 1` doesn't change what somebody else has.
        let here = self.remaining_scopes.last().and_then(|scope| scope.remaining.first()).map(|stmt| &stmt.kind);
        let is_target = matches!(here, Some(StmtKind::Assign { target, .. })
            if target.span.start <= span.start && span.end <= target.span.end);
        if !self.env.is_empty() || is_target || span.is_hidden() {
            return found.with_note(format!("the type here is `{ty}`"));
        }
        let name = name.unwrap_or_else(|| "this".to_string());
        let is_pointer_to_it = |wanted: &Type| pointed_at(wanted).is_some_and(|(mutable, inner)| !mutable && is_assignable(self.registry, inner, ty));
        let read = expected.is_none() && self.stars_for_reads.contains(&span);
        let read = read.then(|| Type::make_ref(false, ty.clone()));
        if let Some(expected) = expected.filter(|expected| is_pointer_to_it(expected)).or(read.as_ref()) {
            let help = format!("{name} is the `{ty}` itself, and a `{expected}` points at it, so write a `&` and not a `*`");
            // A value that is made here stays only for the time of a call.
            let is_in_call = !matches!(here, Some(StmtKind::Let { value, .. }) if value.span == span);
            let is_kept = (is_place(inner) || is_in_call) && !matches!(here, Some(StmtKind::Return(_)));
            return Diagnostic { change: if is_kept { with_sign(span, inner, "&") } else { Vec::new() }, ..found.with_help(help) };
        }
        let is_let = matches!(here, Some(StmtKind::Let { value, .. }) if value.span == span);
        let is_kept = is_let || expected == Some(ty);
        let is_printed = matches!(here, Some(StmtKind::Expr { expr, .. }) if matches!(&expr.kind, ExprKind::Call { callee, args }
            if matches!(&callee.kind, ExprKind::Ident(name) if name == "print") && args.iter().any(|arg| arg.value.span == span)));
        // Brackets are only needed in front of a `.`, and that reads the value.
        let is_read = !is_kept && (is_printed || inner.span.end < span.end);
        let help = format!("{name} is the `{ty}` itself, so leave out the `*`");
        if self.registry.is_auto_copy(ty) || is_read || is_new(inner) || self.is_last_use(inner) {
            return Diagnostic { change: with_sign(span, inner, ""), ..found.with_help(help) };
        }
        let is_copied = is_kept && is_place(inner) && self.registry.can_explicit_copy(ty);
        if is_copied && expected.is_none() {
            let text = inner.text_before_dot().unwrap_or_default();
            return found.with_help(format!("{name} is the `{ty}` itself. To only read it, write `&{text}`. For a copy of its own, write `{text}.copy()`"));
        }
        match is_copied {
            true => Diagnostic { change: copy_without_sign(span, inner), ..found.with_help(format!("{help}, and give a copy of it")) },
            false => found.with_help(help),
        }
    }

    /// True for a variable of this function that nothing else uses, neither after this nor through a pointer, so that its value
    /// can be given away here.
    pub(super) fn is_last_use(&self, value: &Expr) -> bool {
        let ExprKind::Ident(name) = &value.kind else { return false };
        let Some(id) = self.lookup_var(name).filter(|_| !self.in_closure()) else { return false };
        let is_pointer = matches!(self.vars[id].ty, Type::Ref { .. } | Type::StrView);
        !is_pointer && self.is_last_used_at(id, value.span)
    }

    /// What to do with a `&x` or `&mut x` where an `x` of the type `expected` itself is needed.
    fn without_reference(&self, expected: &Type, value: &Expr, inner: &Expr, wanted: Wanted) -> (String, Edits) {
        let sign = if value.behind_ref().is_some() { "&" } else { "&mut" };
        let leave_out = format!("the `{expected}` itself is needed here, and not a pointer to it, so leave out the `{sign}`");
        // In generic code, other versions have other types.
        let is_same = self.env.is_empty();
        let is_pointer = matches!(expected, Type::Ref { mutable: false, .. } | Type::StrView);
        if is_new(inner) || is_pointer || (is_same && self.is_last_use(inner)) {
            return (leave_out, with_sign(value.span, inner, ""));
        }
        if sign == "&mut" && is_place(inner) && self.can_be_meant(inner, wanted) {
            return (self.copy_or_original(expected, inner, wanted), Vec::new());
        }
        if is_same && self.registry.is_auto_copy(expected) {
            return (leave_out, with_sign(value.span, inner, ""));
        }
        if !self.registry.can_explicit_copy(expected) {
            return (format!("`{expected}` can't be copied, so give it away without the `{sign}`, or take a `&{expected}` here"), Vec::new());
        }
        if !is_place(inner) {
            return (leave_out, Vec::new());
        }
        let name = name_of(inner);
        let help = format!("the `{expected}` itself is needed here, and not a pointer to {name}, so give a copy");
        (help, copy_without_sign(value.span, inner))
    }

    /// The error for a value of the type `actual` where an `expected` has to be.
    pub(super) fn wrong_type(
        &self,
        expected: &Type,
        actual: &ExprInfo,
        value: Option<&Expr>,
        span: Span,
        wanted: Wanted,
    ) -> Diagnostic {
        let types = format!("expected `{expected}`, found `{}`", actual.ty);
        let mut found = Diagnostic::error(format!("type mismatch: {types}"), span).with_code("type-mismatch");
        let (place, label) = match wanted {
            Wanted::Here | Wanted::Else(_) => (Span::default(), String::new()),
            Wanted::Param(span) => (span, format!("parameter takes `{expected}`")),
            Wanted::Return(span) => (span, format!("return type is `{expected}`")),
        };
        if place != Span::default() {
            found = found.with_label(place, label).with_primary_label(types);
        }
        if let Some(change) = value.and_then(|value| pointer_to_copy(expected, &actual.ty, value)) {
            let help = match value.is_some_and(is_new) {
                true => "the function only reads this value, so write a `&` in front",
                false => "make the JSON of a copy",
            };
            return Diagnostic { change, ..found.with_help(help) };
        }
        let behind = value.and_then(Expr::behind_ref);
        let behind = behind.filter(|_| actual.ty == Type::make_ref(false, expected.clone()));
        if behind.is_some_and(Expr::is_part) {
            return extra_ref(expected, false, span);
        }
        if let (Type::Ref { mutable: true, inner: exp_in }, Type::Ref { inner: act_in, .. }) = (expected, &actual.ty)
            && let (Type::List(el), Type::Array(ae, len)) = (exp_in.as_ref(), act_in.as_ref())
            && el == ae
        {
            return found
                .with_note(format!("`{expected}` points to a dynamic list, not a fixed array"))
                .with_help(format!("use `&mut [{ae}; {len}]` as the parameter type"));
        }
        if matches!((expected, &actual.ty), (Type::Fn(a), Type::Fn(b)) if a.types().eq(b.types())) {
            return found.with_note("this function can borrow or store more than the expected function type allows");
        }
        let value = value.filter(|value| !value.span.is_hidden());
        let with = |found: Diagnostic, (help, change): (String, Edits)| Diagnostic { help: Some(help), change, ..found };
        if let (Some(inner), Some(value), true) = (behind, value, matches!(expected, Type::StrView | Type::Ref { mutable: false, .. })) {
            return with(found, ("leave out the `&`".to_string(), with_sign(value.span, inner, "")));
        }
        // `&r` with a `r: &int`. Without the `&`, the number is read.
        if let (Some(value), Type::Ref { inner, .. }) = (value, &actual.ty)
            && is_lent(value)
            && **inner != *expected
            && becomes_number(expected, &actual.ty)
        {
            let sign = if value.behind_ref().is_some() { "&" } else { "&mut" };
            let help = format!("the `{expected}` itself is needed here, and not a pointer to it, so leave out the `{sign}`");
            return with(found, (help, with_sign(value.span, without_signs(value), "")));
        }
        if let (Some(value), Type::Ref { inner: behind, mutable }) = (value, &actual.ty)
            && **behind == *expected
        {
            if let ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr: inner } = &value.kind {
                return with(found, self.without_reference(expected, value, inner, wanted));
            }
            let name = value.text_before_dot().map_or("this".to_string(), |text| format!("`{text}`"));
            if self.registry.is_auto_copy(expected) && self.env.is_empty() {
                return with(found, (format!("{name} is a pointer, and a `*` gives the value behind it"), in_front(value, "*")));
            }
            if self.registry.can_explicit_copy(expected) {
                return with(found, match mutable {
                    true => {
                        let help = format!("{name} can be changed here, but isn't yours to give away, so give a copy of it");
                        (help, copied_from_behind(value))
                    }
                    false => (format!("{name} is only borrowed here, so give a copy of it"), copied(value)),
                });
            }
        }
        if let (Type::Optional(wanted), Type::Optional(pointer), Some(value)) = (expected, &actual.ty, value)
            && number_behind(pointer) == Some(&**wanted)
        {
            let what = if wanted.is_numeric() { "number" } else { "value" };
            let help = format!("the {what} can be missing, so it isn't copied by itself, and `.copy()` copies it if it is there");
            return with(found, (help, copied(value)));
        }
        if let Some(help) = self.conversion(expected, actual, value, wanted) {
            return found.with_help(help);
        }
        if let Some(fit) = self.needs_reference(expected, actual, value, wanted) {
            return with(found, fit);
        }
        // In generic code, other versions have other types.
        let number = number_behind(&actual.ty);
        let given = number.unwrap_or(&actual.ty);
        // In `ages.get("ada") else 0`, both sides can be numbers.
        let expected = if matches!(wanted, Wanted::Else(_)) { number_behind(expected).unwrap_or(expected) } else { expected };
        let convert = || {
            let can_convert = expected.is_numeric() && given.is_numeric() && given != expected;
            can_convert.then(|| format!("convert it with `as {expected}`"))
        };
        // `r as float` reads the number, and `&r as float` is a mistake.
        let bare = value.map(|value| if number.is_some() { without_signs(value) } else { value });
        match bare.and_then(|value| self.to_fit(expected, given, value, wanted)) {
            Some(fit) => {
                let mut found = fit.on(found);
                if let (Some(value), Some(bare)) = (value, bare)
                    && value.span != bare.span
                    && !found.change.is_empty()
                {
                    found.change.extend(with_sign(value.span, bare, ""));
                }
                found
            }
            None => found.with_some_help(convert()),
        }
    }

    /// `wrong_type` shows how to convert a number on the spot. After `if let x: float =`, the value can still be missing there, so
    /// only `x` can be converted. `first` is the place of its error in the list, if there is one.
    pub(super) fn convert_in_block(&mut self, first: usize, name: &Ident, given: &Type, wanted: &Type) {
        let given = number_behind(given).unwrap_or(given);
        let made = match wanted {
            Type::Str => format!("f\"{{{}}}\"", name.name),
            _ if wanted.is_numeric() => format!("{} as {wanted}", name.name),
            _ => return,
        };
        let is_number = given.is_numeric() || matches!(given, Type::Bool | Type::Char);
        let Some(ty) = self.with_type.get(&name.span).filter(|_| is_number).copied() else { return };
        if let Some(found) = self.diagnostics.get_mut(first).filter(|found| !found.change.is_empty()) {
            found.help = Some(format!("the value can be missing here, so leave out the type, and write `{made}` in the block"));
            found.change = vec![(Span::new(name.span.end, ty.end), String::new())];
        }
    }

    /// The help where a task stands in the place of what it gives. `after` comes behind it if it can fail, and a `try` in
    /// front of it if that is empty.
    pub(super) fn wait_first(&self, task: &Type, value: Option<&Expr>, after: &str) -> Option<String> {
        let fails = matches!(self.registry.result_of_task(task)?, Type::Fallible { .. });
        let text = value.and_then(Expr::text_before_dot).unwrap_or_else(|| "task".to_string());
        let (before, after) = match fails {
            true => (if after.is_empty() { "try " } else { "" }, after),
            false => ("", ""),
        };
        Some(format!("wait for the task: `{before}{text}.wait(){after}`"))
    }

    /// The help for `stream.park(..) else { .. }`, `try stream.park(..)` or `let _ = stream.park(..)`. Until 0.5, a
    /// connection could refuse to wait.
    pub(super) fn parks_always(&mut self, call: &'a Expr, word: &str) -> Option<String> {
        let ExprKind::Call { callee, .. } = &call.kind else {
            return None;
        };
        let callee = bracket_types(callee).map_or(&**callee, |(callee, _)| callee);
        let ExprKind::Field { object, field } = &callee.kind else {
            return None;
        };
        let name = &field.name;
        if !matches!(name.as_str(), "park" | "park_with" | "park_writing_with") {
            return None;
        }
        let object = self.type_of(object).0;
        let owner = self.registry.declared_name(TypeRegistry::named(&object)?);
        let is_connection = ["std/net::TcpStream", "std/net::UnixStream", "std/tls::TlsStream", "std/http::Connection"];
        is_connection.contains(&owner).then(|| {
            format!(
                "`{name}` can't fail any more, leave out the `{word}`. If the connection can't wait, the handler gets \
                 `Closed`, so it has to clean up"
            )
        })
    }

    /// The same as `form_since_change`, for a value that had the right type before the change.
    fn type_since_change(&self, expected: &Type, actual: &Type, value: Option<&Expr>) -> Option<String> {
        let declared = |ty| TypeRegistry::named(ty).map(|name| self.registry.declared_name(name));
        let bytes = Type::List(Box::new(Type::Int(IntType::U8)));
        let part = Type::make_ref(false, bytes.clone());
        let text = value.and_then(|value| value.behind_ref().unwrap_or(value).text_before_dot());
        let shared = "many responses can share a body now";
        Some(match (declared(expected), declared(actual)) {
            (Some("std/sync::Channel"), Some("std/sync::Sender" | "std/sync::Receiver")) => {
                format!("a channel has two ends now: the function can take `{actual}`")
            }
            (Some(end @ ("std/sync::Sender" | "std/sync::Receiver")), Some("std/sync::Channel")) => {
                let end = if end.ends_with("Sender") { "sender" } else { "receiver" };
                let and = if matches!(expected, Type::Ref { .. }) { "&" } else { "" };
                let form = text.map_or(format!("take the `{end}` of it"), |text| format!("`{and}{text}.{end}`"));
                format!("a channel has two ends now: {form}")
            }
            (Some("std/http::Body"), None) if *actual == bytes => {
                let text = text.unwrap_or_else(|| "...".to_string());
                format!("{shared}: `http.Body.Bytes(content: {text})`")
            }
            (Some("std/http::Body"), None) if *actual == part => match text {
                Some(text) => format!("{shared}: `http.Body.Bytes(content: {text}.copy())`"),
                None => format!("{shared}: `http.Body.Bytes(content: ...)` with a `.copy()` of the bytes"),
            },
            (None, Some("std/http::Body")) if *expected == part || *expected == bytes => {
                let form = if *expected == part { ".bytes()" } else { ".bytes().copy()" };
                match text {
                    Some(text) => format!("{shared}: `{text}{form}`"),
                    None => format!("{shared}, and `{form}` gives what is in it"),
                }
            }
            _ => return None,
        })
    }

    /// How to turn a value into one of the type that is expected, if there is a short way.
    fn conversion(&self, expected: &Type, actual: &ExprInfo, value: Option<&Expr>, wanted: Wanted) -> Option<String> {
        let gives = self.registry.result_of_task(&actual.ty);
        if gives.is_some_and(|ty| matches!(ty, Type::Fallible { ok, .. } if **ok == *expected) || ty == expected) {
            return self.wait_first(&actual.ty, value, "");
        }
        if let (Type::Optional(wanted), Type::Optional(text)) = (expected, &actual.ty)
            && (&**wanted, &**text) == (&Type::Str, &Type::StrView)
        {
            let text = value.and_then(Expr::text_before_dot).unwrap_or_default();
            return Some(format!("copy the text, if there is one: `{text}.copy()`"));
        }
        if c_types::is_kept_by_c(expected, &actual.ty, matches!(wanted, Wanted::Here | Wanted::Else(_))) {
            return Some("only a pointer that C gave can be here, because C could use it for longer than the value lives".into());
        }
        if let Some(help) = self.c_conversion(expected, &actual.ty) {
            return Some(help);
        }
        if let Some(help) = value.and_then(|value| one_letter(expected, value).or_else(|| one_letter_text(expected, value))) {
            return Some(help);
        }
        if let Some(help) = value.and_then(|value| text_as_bytes(expected, &actual.ty, value)) {
            return Some(help);
        }
        if let Some(help) = self.type_since_change(expected, &actual.ty, value) {
            return Some(help);
        }
        if is_json(&actual.ty) && json::problem(self.registry, expected, Way::Read, self.limits).is_none() {
            let help = "say the type where the text is read, and it becomes that: `let value: ";
            return Some(format!("{help}{expected} = json.parse(text) ...`"));
        }
        None
    }
}
