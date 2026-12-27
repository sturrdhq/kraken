//! Structs of C that have fields in Kraken: which types such a field can have.

use super::c_types::is_plain;
use super::*;
use crate::names::without_modules;

impl TypeRegistry {
    /// Whether this is a struct of C without fields in Kraken, so that a program can only have a pointer to it.
    pub(super) fn is_only_in_c(&self, name: &str) -> bool {
        self.c_structs.contains(name) && !self.c_layouts.contains_key(name)
    }

    /// Whether this is a struct of C with fields.
    pub(super) fn is_c_value(&self, ty: &Type) -> bool {
        matches!(ty, Type::Struct(name) if self.c_layouts.contains_key(name))
    }
}

/// The help if a new value has too few fields.
pub(super) const ZERO_REST: &str = "or write `..` at the end, and the rest is zero";

impl FnChecker<'_> {
    /// The error for a comparison of two values with a struct of C in them that has parts only C knows.
    pub(super) fn unknown_compared(&self, name: &str, message: &str, span: Span) -> Diagnostic {
        let shown = without_modules(name);
        let note = match self.registry.is_c_union(name) {
            true => format!("`{shown}` is a union, and only C knows which of its fields is in use"),
            false => format!("`{shown}` has more fields in C than the program knows"),
        };
        Diagnostic::error(message, span).with_code("cannot-compare").with_note(note).with_help("compare its fields")
    }

    /// Whether these can be the values for a new `name(...)`, as far as only a struct of C has rules for it. `rest` is
    /// the `..` at the end.
    pub(super) fn check_c_values(&mut self, name: &str, args: &[CallArg], rest: Option<Span>, span: Span) -> bool {
        let shown = without_modules(name);
        let Some(CLayout { is_union, has_more, .. }) = self.registry.c_layouts.get(name) else {
            let Some(rest) = rest else { return true };
            let found = Diagnostic::error(format!("a new `{shown}` can't leave fields out with `..`"), rest);
            let found = found.with_code("missing-field").with_help("write all of its fields");
            self.report(found.with_note("only the fields of a struct of C can be zero by themselves"));
            return false;
        };
        let without_name = args.iter().find(|arg| arg.name.is_none());
        let found = if *is_union {
            match (args, without_name) {
                (_, Some(arg)) => Diagnostic::error(format!("which field of the union `{shown}` is this?"), arg.span)
                    .with_code("argument-form")
                    .with_help("write the name of the field before the value, and `:` between them"),
                ([first, second, ..], _) => {
                    Diagnostic::error(format!("a new `{shown}` can only have one field"), second.span)
                        .with_code("argument-form")
                        .with_label(first.span, "this one is in the same place")
                        .with_note(format!("`{shown}` is a union"))
                }
                ([], _) if rest.is_none() => {
                    Diagnostic::error(format!("a new `{shown}` needs one of its fields"), span)
                        .with_code("missing-field")
                        .with_help(format!("write `{shown}(..)` if everything in it can be zero"))
                }
                _ => return true,
            }
        } else if let (Some(arg), Some(_)) = (without_name, rest) {
            Diagnostic::error("the values before `..` need names", arg.span)
                .with_code("argument-form")
                .with_help("write the name of the field before the value, and `:` between them")
        } else if *has_more && rest.is_none() {
            Diagnostic::error(format!("`{shown}` has more fields in C"), span)
                .with_code("missing-field")
                .with_help("write `..` at the end, and the rest is zero")
        } else {
            return true;
        };
        self.report(found);
        false
    }
}

impl ProgramChecker<'_> {
    /// The type of a field in a struct of C, or an error if C has no such type.
    pub(super) fn check_c_field(&mut self, ty: Type, span: Span) -> Type {
        match self.wrong_c_field(&ty, false) {
            Some((message, help)) => {
                self.report(Diagnostic::error(message, span).with_code("c-type").with_help(help));
                Type::Error
            }
            None => ty,
        }
    }

    /// What is wrong with the type of a field, or of an item of an array in a field, and what to write.
    fn wrong_c_field(&self, ty: &Type, is_item: bool) -> Option<(String, String)> {
        let unknown = |help: &str| Some((format!("C doesn't know the type `{ty}`"), help.to_string()));
        match ty {
            Type::Error => None,
            // C could write any number there, and only a field turns that into a `bool`.
            Type::Bool if is_item => Some((
                "a struct of C can't have an array of `bool` here yet".to_string(),
                "read it with a small C function".to_string(),
            )),
            _ if is_plain(ty) || self.registry.is_c_value(ty) => None,
            Type::Array(_, 0) => Some((
                "an array in a struct of C has at least one item".to_string(),
                "C knows how many there are behind an array without a length, so read them with a small C function"
                    .to_string(),
            )),
            Type::Array(item, _) => self.wrong_c_field(item, true),
            Type::CPtr { .. } => {
                Some((format!("C could put null into this `{ty}`"), format!("write `{ty}?`, where null is `none`")))
            }
            Type::Optional(inner) if matches!(**inner, Type::CPtr { .. }) => None,
            Type::Optional(_) => unknown("only a pointer can be `none` in C"),
            Type::Ref { .. } | Type::List(_) => {
                let (sign, inner) = match ty {
                    Type::Ref { mutable, inner } => (if *mutable { "*mut " } else { "*" }, inner),
                    Type::List(item) => ("*mut ", item),
                    _ => unreachable!(),
                };
                let inner = match &**inner {
                    Type::Str => "u8".to_string(),
                    Type::List(item) | Type::Array(item, _) => item.to_string(),
                    inner => inner.to_string(),
                };
                unknown(&format!("write `{sign}{inner}?` for a pointer, which only C can make"))
            }
            Type::Str | Type::StrView => unknown("write `*u8?` for `const char *`, or `[u8; 16]` for `char[16]`"),
            Type::Char => unknown("write `u8` for `char`, or `u32`"),
            Type::Enum(_) => unknown("write `i32` for an `enum` of C"),
            Type::Fn(_) => unknown("a function in a struct of C isn't possible here yet, so use a small C function"),
            Type::Struct(_) => {
                unknown("it can only have other structs of C in it, from an `extern` block of this file")
            }
            _ => unknown("it can be a number, a `bool`, a C pointer with `?`, an array or another struct of C"),
        }
    }
}
