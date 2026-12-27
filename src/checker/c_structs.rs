//! Structs of C that have fields in Kraken: which types such a field can have.

use super::c_types::is_plain;
use super::*;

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
