//! What is special about calls to C: the types that C knows, and the values that fit its pointers.

use super::*;

/// The pointer in `ty`, if it is `*T`, `*mut T` or one of them with a `?`: whether C can change what is
/// behind it, and the type of that.
pub(super) fn c_pointer(ty: &Type) -> Option<(bool, &Type)> {
    match ty {
        Type::CPtr { mutable, inner } => Some((*mutable, inner)),
        Type::Optional(inner) => match &**inner {
            Type::CPtr { mutable, inner } => Some((*mutable, inner)),
            _ => None,
        },
        _ => None,
    }
}

/// Numbers and `bool`, which are the same in Kraken and in C.
pub(super) fn is_plain(ty: &Type) -> bool {
    matches!(ty, Type::Int(int) if int.bits() <= 64) || matches!(ty, Type::Float(_) | Type::Bool)
}

/// Whether a value of the type `given` can go where a C function wants `wanted`, only because it is C.
fn fits_c(wanted: &Type, given: &Type) -> bool {
    let (Some((changes, wanted)), Type::Ref { mutable, inner }) = (c_pointer(wanted), given) else {
        return false;
    };
    let is_item = matches!(&**inner, Type::List(item) | Type::Array(item, _) if **item == *wanted);
    (*mutable || !changes) && (is_item || **inner == *wanted)
}

/// Whether `given` is a value of Kraken, or a pointer to one, where a pointer stays: in a field or a variable (`stays`),
/// or in a parameter of a Kraken function. Only a call to C can take these, because its pointer is gone after it.
pub(super) fn is_kept_by_c(wanted: &Type, given: &Type, stays: bool) -> bool {
    let Some((changes, _)) = c_pointer(wanted) else { return false };
    let is_text = given.is_text() || matches!(given, Type::Ref { inner, .. } if **inner == Type::Str);
    fits_c(wanted, given) || stays && (is_text || fits_c(wanted, &Type::make_ref(changes, given.clone())))
}

/// The type of a C pointer. `inner` is what is behind it.
pub(super) fn pointer_type(
    registry: &TypeRegistry,
    mutable: bool,
    inner: Type,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Type {
    let sign = if mutable { "*mut " } else { "*" };
    let is_c_struct = matches!(&inner, Type::Struct(name) if registry.c_structs.contains(name));
    let wrong = match &inner {
        Type::Error => return Type::Error,
        Type::CPtr { .. } if mutable => {
            let found = Diagnostic::error(format!("C could put null into the `{inner}` behind this pointer"), span)
                .with_help(format!("write `*mut ({inner}?)`, where null is `none`"));
            Some(found)
        }
        ty if is_plain(ty) || is_c_struct || c_pointer(ty).is_some() => None,
        ty => {
            let help = match ty {
                Type::Void => format!("write `{sign}u8` for `void *`"),
                Type::List(item) | Type::Array(item, _) => {
                    format!("write `{sign}{item}`, a pointer to the first item, and pass a `&` to the list")
                }
                Type::Str | Type::StrView => format!("write `{sign}u8` for `char *`"),
                Type::Char => format!("write `{sign}u32`"),
                _ => "it can be a number, a `bool`, a struct of C or another C pointer".to_string(),
            };
            Some(Diagnostic::error(format!("C doesn't know the type `{ty}`"), span).with_help(help))
        }
    };
    match wrong {
        Some(found) => {
            diagnostics.push(found.with_code("c-type"));
            Type::Error
        }
        None => Type::CPtr { mutable, inner: Box::new(inner) },
    }
}

/// `*p` or `p.field`, where `p` is a C pointer.
pub(super) fn only_c_reads(registry: &TypeRegistry, ty: &Type, span: Span) -> Diagnostic {
    let (message, help) = match ty {
        Type::CPtr { inner, .. } if matches!(**inner, Type::Struct(_)) && !registry.is_c_value(inner) => (
            format!("only C can read what `{ty}` points to"),
            format!(
                "write the fields that you need in the `extern` block, such as `struct {inner} {{ .. }}`, or pass it to a \
                 C function"
            ),
        ),
        _ => (
            format!("`{ty}` is a pointer of C, so the value has to be copied first"),
            "write `c.read(p)` with the pointer itself, so without a `*`, and `import \"std/c\"`".to_string(),
        ),
    };
    Diagnostic::error(message, span).with_code("c-pointer-read").with_help(help)
}

/// The mistake of using a struct of C by itself.
pub(super) fn struct_without_pointer(name: &str, span: Span) -> Diagnostic {
    Diagnostic::error(format!("`{name}` is a struct of C, so only a pointer to it can be used"), span)
        .with_code("c-struct-value")
        .with_note(format!("with fields in the `extern` block it is also a value, such as `struct {name} {{ .. }}`"))
        .with_help(format!("write `*mut {name}`, or `*{name}` if C only reads it"))
}

impl ProgramChecker<'_> {
    /// The type of `const SDL_INIT_VIDEO: u32`, if C can have such a constant.
    pub(super) fn type_of_c_const(&mut self, written: &TypeExpr) -> Option<Type> {
        let ty = self.resolve_value_type(written);
        if ty.is_error() {
            return None;
        }
        if is_plain(&ty) || ty == Type::StrView {
            return Some(ty);
        }
        let help = match &ty {
            Type::Str => "write `&str`".to_string(),
            Type::Char => "write `u8` for a letter such as `'a'`".to_string(),
            _ => "it can be a number, a `bool` or a `&str`".to_string(),
        };
        let found = Diagnostic::error(format!("a constant of C can't be a `{ty}`"), written.span);
        self.report(found.with_code("c-type").with_help(help));
        None
    }

    /// Reports what C doesn't know in the declaration of a C function.
    pub(super) fn check_c_signature(&mut self, f: &FnDecl) {
        let Some(sig) = self.registry.functions.get(&f.key()).cloned() else {
            return;
        };
        self.check_c_parts(f);
        let written = f.params.iter().map(|param| &param.ty).chain(&f.return_type);
        let types = sig.params.iter().map(|(_, ty, _)| ty).chain(f.return_type.is_some().then_some(&sig.return_type));
        for (i, (written, ty)) in written.zip(types).enumerate() {
            let is_known = ty.is_error() || is_plain(ty) || c_pointer(ty).is_some() || self.registry.is_c_value(ty);
            let is_known = is_known || written.is_c_part();
            if is_known || i < sig.params.len() && self.check_c_calls_back(&f.name, written, ty) {
                continue;
            }
            let found = Diagnostic::error(format!("C doesn't know the type `{ty}`"), written.span);
            self.report(found.with_code("c-type").with_help(c_help(&self.registry, ty)));
        }
    }
}

/// What to write in a declaration instead of the type `ty`, which C doesn't know.
pub(super) fn c_help(registry: &TypeRegistry, ty: &Type) -> String {
    match ty {
        Type::Str | Type::StrView => "write `*u8`, and pass a text that `c.text(...)` of \"std/c\" made".to_string(),
        Type::Ref { mutable, inner } => {
            let sign = if *mutable { "*mut " } else { "*" };
            match &**inner {
                Type::List(item) | Type::Array(item, _) => format!("write `{sign}{item}`, which takes a `{ty}`"),
                Type::Str => format!("write `{sign}u8`"),
                inner => format!("write `{sign}{inner}`, which takes a `{ty}`"),
            }
        }
        Type::List(item) | Type::Array(item, _) => format!("write `*{item}`, which takes a `&{ty}`"),
        Type::Char => "write `u32`".to_string(),
        Type::Optional(inner) => match (inner.as_closure(), &**inner) {
            (Some((_, f)), _) => format!("leave out the `&`: `({})?`", Type::Fn(Box::new(f.clone()))),
            (None, Type::Fn(_)) => c_help(registry, inner),
            (None, _) => "only a pointer or a function can be `none` in C".to_string(),
        },
        Type::Void => "leave out the `->`".to_string(),
        Type::Fn(_) => "C can't give a function to Kraken yet".to_string(),
        Type::Struct(name) if registry.is_c_value(ty) => {
            format!(
                "a function that C calls can't take or give the struct itself yet, only a pointer such as `*{name}`"
            )
        }
        Type::Struct(_) | Type::Enum(_) => {
            "declare the struct in the `extern` block, and use a pointer to it".to_string()
        }
        _ => "use a number, a `bool` or a C pointer".to_string(),
    }
}

impl<'a> FnChecker<'a> {
    /// The signature of a C function for this call. A `&T` fits a `*T`, so where that is given, it is the
    /// type of the parameter. Then the borrow rules see an ordinary call.
    pub(super) fn c_call(&mut self, sig: &FnSig, args: &'a [CallArg]) -> FnSig {
        let mut sig = self.without_c_parts(sig);
        if sig.params.len() != args.len() {
            return sig;
        }
        for (arg, (_, wanted, _)) in args.iter().zip(&mut sig.params) {
            if wanted.as_closure().is_some() && matches!(arg.value.kind, ExprKind::Closure(_)) {
                self.given_to_c.insert(arg.value.span);
            }
            let Some((_, item)) = c_pointer(wanted) else {
                continue;
            };
            let (mut given, _) = self.type_of(&arg.value);
            // The numbers in `&[1, 2]` get the type that C wants.
            if let Type::Ref { mutable, inner } = &given
                && generics::fits_several_types(&arg.value)
            {
                let inner = match &**inner {
                    Type::List(_) => Type::List(Box::new(item.clone())),
                    Type::Array(_, len) => Type::Array(Box::new(item.clone()), *len),
                    _ => item.clone(),
                };
                given = Type::make_ref(*mutable, inner);
            }
            if fits_c(wanted, &given) {
                self.findings.expr_types.insert(arg.value.span, given.clone());
                *wanted = given;
            }
        }
        sig
    }

    /// How to get a C pointer from a value of the type `given`, if there is a short way.
    pub(super) fn c_conversion(&self, wanted: &Type, given: &Type) -> Option<String> {
        let (changes, inner) = c_pointer(wanted)?;
        let sign = if changes { "&mut" } else { "&" };
        let is_optional = |ty: &Type| matches!(wanted, Type::CPtr { .. }) && c_pointer(ty) == Some((changes, inner));
        match given {
            _ if given.is_text() || matches!(given, Type::Ref { inner, .. } if **inner == Type::Str) => {
                let text = "C text ends with a zero byte: make it with `c.text(...)` of \"std/c\"";
                Some(format!("{text}, and pass that with `&`"))
            }
            Type::Optional(_) if is_optional(given) => {
                Some("it can be `none`, so use `else` first to get the pointer".to_string())
            }
            Type::Ref { mutable, inner }
                if matches!(&**inner, Type::Optional(inner) if fits_c(wanted, &Type::make_ref(*mutable, (**inner).clone()))) =>
            {
                Some("it can be `none`, so use `else` first to get the value".to_string())
            }
            Type::Ref { mutable: false, inner: given } if changes && fits_c(wanted, &Type::make_ref(true, (**given).clone())) => {
                Some("C can change it, so pass it with `&mut`".to_string())
            }
            _ => fits_c(wanted, &Type::make_ref(changes, given.clone())).then(|| format!("pass it with `{sign}`")),
        }
    }
}
