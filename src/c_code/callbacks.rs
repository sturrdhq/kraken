//! Compares the functions that C calls with the C headers.
//!
//! C gets the address of a function, and calls it as the header says. So each part of its type needs the same form as in
//! the declaration in Kraken. A `long` for an `i32` would be wrong, also if C could turn one into the other.

use super::compare::{CSignature, Guesses, Lines, NO_RESULT, Place, kraken_type};
use crate::ast::{FnTypeExpr, TypeExpr, TypeKind, fmt_type};
use crate::types::{FnType, Type};

/// What clang calls the check that two values have the same form.
const OTHER_FORM: &str = "kraken-other-form";

/// A type that no function in a header has. So clang says what the type there is. Only a `void *` takes it.
pub const UNKNOWN: &str = "struct kr_unknown *";

/// A parameter of a C function that is a function.
pub struct Callback {
    pub params: Vec<Type>,
    pub result: Type,
    /// Which parameter is the `clicked.data`. C has to have a `void *` there, because nothing else is what Kraken gave it.
    data: Option<usize>,
}

impl Callback {
    pub fn new(ty: &Type, written: &TypeExpr) -> Option<Callback> {
        let FnType { params, return_type, .. } = ty.in_sum().as_fn()?;
        if written.is_c_part() {
            return Some(Callback { params: params.clone(), result: return_type.clone(), data: Some(0) });
        }
        let mut params: Vec<Type> = params.iter().map(as_pointer).collect();
        let (_, written, _) = written_parts(written)?;
        for (ty, written) in params.iter_mut().zip(&written.params) {
            // C can also give the `void *` back as a `const void *`.
            if let (true, Type::CPtr { mutable, .. }) = (written.ty.is_c_part(), ty) {
                *mutable = false;
            }
        }
        let data = written.params.iter().position(|param| param.ty.is_c_part());
        Some(Callback { params, result: return_type.clone(), data })
    }

    /// Which argument the small function gives to C for parameter `k`.
    pub fn argument(k: usize, known: Option<&CSignature>) -> String {
        match known {
            Some(c) => format!("({} (*)({}))a{k}", c.result, c.shown_params()),
            None => format!("({UNKNOWN})a{k}"),
        }
    }

    /// The type of the function in C, if `message` is about parameter `k` and it has as many parameters as this one.
    pub fn find(&self, message: &str) -> Option<CSignature> {
        let (_, ty) = message.split_once("to parameter of type '")?;
        let plain = ty.split_once("' (aka '").map_or(ty, |(_, plain)| plain.trim_end_matches(')'));
        let found = CSignature::behind_pointer(plain.trim_end_matches('\''))?;
        let has_no_name = |ty: &String| ty == "..." || ty.contains("unnamed") || ty.contains("anonymous");
        let is_right = found.params.len() == self.params.len() && !found.params.iter().any(has_no_name);
        is_right.then_some(found)
    }

    /// Adds a function that nobody calls. It has the parameters that C gives, and turns each into what Kraken gets.
    pub fn add_checks(&self, lines: &mut Lines, i: usize, k: usize, c: &CSignature, guesses: &Guesses) {
        let mut params: Vec<String> =
            c.params.iter().enumerate().map(|(j, ty)| format!("__typeof__({ty}) a{j}")).collect();
        let has_result = self.result != Type::Void;
        let gives = guesses.c_type_at(&self.result, Place::Gives(i, k));
        if has_result {
            params.push(format!("{gives} r"));
        }
        let params = if params.is_empty() { "void".to_string() } else { params.join(", ") };
        lines.add(None, &format!("__attribute__((unused)) static void kr_calls_{i}_{k}({params}) {{"));
        for (j, (ty, c)) in self.params.iter().zip(&c.params).enumerate() {
            let place = Place::Given(i, k, j);
            let own = match self.data == Some(j) {
                true => format!("const {UNKNOWN}"),
                false => guesses.c_type_at(ty, place),
            };
            lines.add(Some(place), &format!("{{ {own} b = a{j}; (void)b; {} }}", same_form(ty, &own, c)));
        }
        let place = Some(Place::Gives(i, k));
        if has_result {
            let test = same_form(&self.result, &gives, &c.result);
            lines.add(place, &format!("{{ __typeof__({}) b = r; (void)b; {test} }}", c.result));
        } else {
            let test = format!("__builtin_types_compatible_p(__typeof__({}), void)", c.result);
            lines.add(place, &format!("_Static_assert({test}, \"{NO_RESULT}\");"));
        }
        lines.add(None, "}");
    }
}

/// C has no `&`. What it gives there is a pointer.
fn as_pointer(ty: &Type) -> Type {
    match ty {
        Type::Ref { mutable, inner } => Type::CPtr { mutable: *mutable, inner: inner.clone() },
        Type::Optional(inner) => Type::Optional(Box::new(as_pointer(inner))),
        ty => ty.clone(),
    }
}

/// The check that a value of the type `ty`, which is `own` in C, looks the same as one of the type `c`.
fn same_form(ty: &Type, own: &str, c: &str) -> String {
    if ty.is_c_pointer() {
        return String::new();
    }
    let is = |ty: &str, other: &str| format!("__builtin_types_compatible_p(__typeof__({ty}), {other})");
    let is_float = |ty: &str| format!("({} || {})", is(ty, "float"), is(ty, "double"));
    let tests = [
        format!("sizeof({own}) == sizeof({c})"),
        format!("{} == {}", is(own, "_Bool"), is(c, "_Bool")),
        format!("{} == {}", is_float(own), is_float(c)),
    ];
    format!("_Static_assert({}, \"{OTHER_FORM}\");", tests.join(" && "))
}

/// The function type in a declaration, with what stands in front of it and behind it: `&`, `&mut `, `( )?`, `(& )?` or
/// nothing.
pub fn written_parts(ty: &TypeExpr) -> Option<(&'static str, &FnTypeExpr, &'static str)> {
    match &ty.kind {
        TypeKind::Fn(f) => Some(("", f, "")),
        TypeKind::Optional(inner) => match &inner.kind {
            TypeKind::Fn(f) => Some(("(", f, ")?")),
            TypeKind::Ref { mutable, inner } => match &inner.kind {
                TypeKind::Fn(f) => Some((if *mutable { "(&mut " } else { "(&" }, f, ")?")),
                _ => None,
            },
            _ => None,
        },
        TypeKind::Ref { mutable, inner } => match &inner.kind {
            TypeKind::Fn(f) => Some((if *mutable { "&mut " } else { "&" }, f, "")),
            _ => None,
        },
        _ => None,
    }
}

/// Whether C says nothing about what is behind a pointer.
pub fn is_any(c: &str) -> bool {
    c.split_whitespace().filter(|word| *word != "const" && !word.starts_with("_N")).eq(["void", "*"])
}

/// Whether a `clicked.data` or `clicked.free` can stand where C has the type `c`.
pub fn fits_part(part: &TypeExpr, c: &str) -> bool {
    if is_any_part(part) { is_any(c) } else { is_free(c) }
}

/// Whether it is a `clicked.data`, and not a `clicked.free`.
pub fn is_any_part(part: &TypeExpr) -> bool {
    matches!(&part.kind, TypeKind::CPart { part, .. } if part.name != "free")
}

/// Whether C has a function there that can free a `clicked.data`.
pub fn is_free(c: &str) -> bool {
    CSignature::behind_pointer(c).is_some_and(|c| c.result == "void" && c.params.len() == 1 && is_any(&c.params[0]))
}

/// `*i32` as a `&i32`, or with a `?`, if it was written like that before. With `is_any`, what was written behind the pointer
/// is as good as anything else.
fn fits_behind(ty: String, was: &TypeExpr, is_any: bool) -> String {
    let (was, is_optional) = match &was.kind {
        TypeKind::Optional(inner) => (&**inner, true),
        _ => (was, false),
    };
    let (sign, inner) = match &was.kind {
        TypeKind::Ref { inner, .. } => ("&", inner),
        TypeKind::CPtr { inner, .. } => ("*", inner),
        _ => return ty,
    };
    let Some(behind) = ty.strip_prefix('*') else { return ty };
    let changes = if behind.starts_with("mut ") { "mut " } else { "" };
    let behind = if is_any { fmt_type(inner) } else { behind.trim_start_matches("mut ").to_string() };
    format!("{sign}{changes}{behind}{}", if is_optional { "?" } else { "" })
}

/// How the type of a function pointer has to be written. `own` is what stands there now, and `is_wrong` tells which
/// parameters of it are wrong, or with `None` whether the result is. Without `has_data`, C can't give a `clicked.data`.
pub fn in_kraken(
    c: &CSignature,
    own: Option<&TypeExpr>,
    has_data: bool,
    is_wrong: impl Fn(Option<usize>) -> bool,
    structs: &mut Vec<String>,
) -> Option<String> {
    let (before, own, behind) = match own.and_then(written_parts) {
        Some((before, own, behind)) => (before, Some(own), behind),
        None => ("", None, ""),
    };
    let part = own.and_then(|f| f.params.iter().find(|param| has_data && param.ty.is_c_part()));
    let part = part.map(|param| fmt_type(&param.ty));
    let own = own.filter(|f| f.params.len() == c.params.len());
    // A `clicked.data` goes where C has a `void *`. It stays where it is, if that is one.
    let is_right = |j: &usize| own.is_some_and(|f| f.params[*j].ty.is_c_part()) && is_any(&c.params[*j]);
    let place = (0..c.params.len()).find(is_right).or_else(|| c.params.iter().position(|c| is_any(c)));
    let mut params = Vec::new();
    for (j, c) in c.params.iter().enumerate() {
        if let Some(part) = part.as_ref().filter(|_| place == Some(j)) {
            params.push(part.clone());
            continue;
        }
        params.push(match own {
            Some(f) if !is_wrong(Some(j)) && !f.params[j].ty.is_c_part() => fmt_type(&f.params[j].ty),
            Some(f) => fits_behind(kraken_type(c, c, false, structs)?, &f.params[j].ty, is_any(c)),
            None => kraken_type(c, c, false, structs)?,
        });
    }
    let result = match own.map(|f| &f.return_type) {
        Some(was) if !is_wrong(None) => was.as_ref().map(fmt_type),
        _ if c.result == "void" => None,
        _ => Some(kraken_type(&c.result, &c.result, false, structs)?),
    };
    let result = result.map_or(String::new(), |ty| format!(" -> {ty}"));
    Some(format!("{before}fn({}){result}{behind}", params.join(", ")))
}
