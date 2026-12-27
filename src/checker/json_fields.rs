//! `fields()` of an `impl Codable`: other names in JSON, and fields that aren't always written.
//!
//! The compiler reads the list while it compiles, and `json` writes the code for the type from it. So the program
//! never looks into a list, and a field costs what it costs without one.

use super::calls::built_in_owner;
use super::json_own::behind_pointers;
use super::*;
use crate::names::module_of;
use crate::types::{CODABLE, JsonField, JsonFields};

const FIELD: &str = "std/json::Field";
const FIELDS: &str = "fields";

/// One of the flags behind the name of a field.
struct Flag<'p> {
    name: &'p str,
    at: Span,
    /// The text in `Name("text")`.
    text: Option<(&'p str, Span)>,
}

/// The type that a list is about: the names in the list are fields or variants.
#[derive(Clone, Copy)]
enum Listed<'p> {
    Struct(&'p StructDecl),
    Enum(&'p EnumDecl),
}

impl<'p> Listed<'p> {
    fn of(program: &'p Program, owner: &str) -> Option<Self> {
        program.items.iter().find_map(|item| match item {
            Item::Struct(s) if s.name.name == owner => Some(Self::Struct(s)),
            Item::Enum(e) if e.name.name == owner => Some(Self::Enum(e)),
            _ => None,
        })
    }

    fn name(self) -> &'p str {
        match self {
            Self::Struct(s) => &s.name.name,
            Self::Enum(e) => &e.name.name,
        }
    }

    fn functions(self) -> &'p [FnDecl] {
        match self {
            Self::Struct(s) => &s.methods,
            Self::Enum(e) => &e.methods,
        }
    }

    /// The names that can be in the list.
    fn names(self) -> Vec<&'p Ident> {
        match self {
            Self::Struct(s) => s.fields.iter().map(|field| &field.name).collect(),
            Self::Enum(e) => e.variants.iter().map(|variant| &variant.name).collect(),
        }
    }

    /// What such a name is.
    fn kind(self) -> &'static str {
        if matches!(self, Self::Struct(_)) { "field" } else { "variant" }
    }
}

impl<'p> ProgramChecker<'p> {
    /// Notes what every `impl Codable` says about its fields, and reports what can't be right.
    pub(super) fn read_json_fields(&mut self, program: &'p Program) {
        if program.items.iter().any(|item| matches!(item, Item::Impl(i) if i.trait_name() == Some(CODABLE))) {
            let structs = program.items.iter().filter_map(|item| if let Item::Struct(s) = item { Some(s) } else { None });
            self.registry.can_be_empty = structs.filter_map(|s| Some((s.name.name.clone(), has_empty(s)?))).collect();
        }
        for item in &program.items {
            let Item::Impl(i) = item else {
                continue;
            };
            let (Some(CODABLE), Some(owner)) = (i.trait_name(), i.type_name()) else {
                continue;
            };
            // Without this, the `impl` has a mistake that is reported already.
            let stored_as = built_in_owner(owner).unwrap_or(owner);
            let Some(def) = self.registry.impl_of(stored_as, CODABLE).filter(|def| def.span == i.head()) else {
                continue;
            };
            // It can have `encode` and `decode` instead, see `json_own`.
            let Some(stored) = def.functions.get(FIELDS).cloned() else {
                continue;
            };
            let Some(of) = Listed::of(program, owner) else {
                let found = Diagnostic::error(format!("`{owner}` has no fields that `fields` could say something about"), i.head())
                    .with_code("json-fields")
                    .with_help("only a struct or an enum can have an `impl Codable` with `fields`");
                self.report(found);
                continue;
            };
            let in_impl = i.functions.iter().find(|f| Some(&f.name.name) == Some(&stored));
            // `impl Codable for User {}` uses the function that `User` itself has.
            let (f, module) = match (in_impl, of.functions().iter().find(|f| f.name.name == FIELDS)) {
                (Some(f), _) => (f, i.module.as_str()),
                (None, Some(f)) => (f, module_of(owner)),
                (None, None) => continue,
            };
            if !gives_fields(f) {
                continue;
            }
            let fields = self.fields_in(f, of, module);
            let def = JsonFields { at: i.head(), function: f.name.name.clone(), module: module.to_string(), fields };
            self.registry.json_fields.insert(owner.to_string(), def);
        }
    }

    /// Reads the list that `f` returns, for the type `of`.
    fn fields_in(&mut self, f: &'p FnDecl, of: Listed<'p>, module: &str) -> HashMap<String, JsonField> {
        let (owner, kind, known) = (of.name(), of.kind(), of.names());
        let mut all: HashMap<String, JsonField> = HashMap::new();
        let mut places: HashMap<&str, Span> = HashMap::new();
        let mut names: Vec<(&str, &str, Span)> = Vec::new();
        let last = match f.body.stmts.as_slice() {
            [Stmt { kind: StmtKind::Return(Some(value)) | StmtKind::Expr { expr: value, .. }, .. }] => value,
            _ => {
                self.not_written_out(f.name.span);
                return all;
            }
        };
        let entries = match &last.kind {
            ExprKind::Map(entries) => entries,
            // The wrong type is reported where the function is checked. That goes for some others below too.
            ExprKind::List(_) => return all,
            _ => {
                self.not_written_out(last.span);
                return all;
            }
        };
        for (key, value) in entries {
            let ExprKind::Literal(Literal::Str(name)) = &key.kind else {
                self.not_written_out(key.span);
                continue;
            };
            let Some(place) = known.iter().position(|known| known.name == *name) else {
                let mut found = Diagnostic::error(format!("`{owner}` has no {kind} `{name}`"), key.span).with_code("no-such-member");
                if let Listed::Enum(e) = of
                    && e.variants.iter().flat_map(|variant| &variant.fields).any(|field| field.name.as_ref().is_some_and(|own| own.name == *name))
                {
                    found = found.with_note("the list is about the variants, and a field inside of a variant always has its own name");
                }
                let known = known.iter().map(|known| (known.name.as_str(), known.span));
                self.report(or_similar(found, name, known, "declared here"));
                continue;
            };
            if let Some(first) = places.insert(name, key.span) {
                let found = Diagnostic::error(format!("the {kind} `{name}` is there twice"), key.span)
                    .with_code("duplicate-declaration")
                    .with_label(first, "the first one is here");
                self.report(found);
                continue;
            }
            if module_of(owner) != module && self.registry.private.contains_key(&format!("{owner}.{name}")) {
                let found = Diagnostic::error(format!("field `{name}` of `{owner}` is private"), key.span)
                    .with_code("private-field")
                    .with_label(known[place].span, "defined here without `pub`")
                    .with_help("only an `impl` in the same module can say how it is written");
                self.report(found);
                continue;
            }
            let items = match &value.kind {
                ExprKind::List(items) => items,
                ExprKind::ArrayRepeat { .. } | ExprKind::Literal(_) => continue,
                _ => {
                    self.not_written_out(value.span);
                    continue;
                }
            };
            let flags: Vec<Flag> = items.iter().filter_map(|item| self.flag_in(item)).collect();
            let one = match of {
                Listed::Struct(s) => self.field_with(&flags, &s.fields[place], &s.type_params, module),
                Listed::Enum(_) => self.variant_with(&flags, known[place]),
            };
            if let (Some(text), Some(at)) = (&one.name, flags.iter().find_map(|flag| flag.text)) {
                debug_assert_eq!(text, at.0);
                names.push((name, at.0, at.1));
            }
            all.insert(name.clone(), one);
        }
        self.check_names(of, &all, &names);
        all
    }

    fn not_written_out(&mut self, at: Span) {
        let found = Diagnostic::error("this has to be written out", at)
            .with_code("json-fields")
            .with_note("the compiler reads this list before the program runs, so no variable or function has a value yet")
            .with_help("write it like this: `return [\"id\": [Field.Name(\"user_id\")]]`");
        self.report(found);
    }

    /// `Field.Omit` or `Field.Name("id")`. Nothing after a mistake, which is reported here if nobody else does.
    fn flag_in(&mut self, item: &'p Expr) -> Option<Flag<'p>> {
        let (path, args) = match &item.kind {
            ExprKind::Call { callee, args } => (&**callee, args.as_slice()),
            _ => (item, &[][..]),
        };
        let ExprKind::Field { object, field } = &path.kind else {
            self.not_written_out(item.span);
            return None;
        };
        if !matches!(&object.kind, ExprKind::Ident(name) if name == FIELD) {
            self.not_written_out(item.span);
            return None;
        }
        let text = match args {
            [] => None,
            [CallArg { value: Expr { kind: ExprKind::Literal(Literal::Str(text)), span }, .. }, ..] => Some((text.as_str(), *span)),
            [CallArg { value: Expr { kind: ExprKind::Literal(_), .. }, .. }, ..] => return None,
            [arg, ..] => {
                self.not_written_out(arg.value.span);
                return None;
            }
        };
        Some(Flag { name: &field.name, at: item.span, text })
    }

    /// The same for a variant, which can only have another name.
    fn variant_with(&mut self, flags: &[Flag], variant: &Ident) -> JsonField {
        for (i, flag) in flags.iter().enumerate() {
            let is_twice = flags[..i].iter().any(|other| other.name == flag.name);
            let why = match flag.name {
                _ if is_twice => format!("`{}` has it already", variant.name),
                "Name" => continue,
                _ => "a variant is always written".to_string(),
            };
            let found = Diagnostic::error(format!("this `{}` does nothing", flag.name), flag.at)
                .with_code("json-fields")
                .with_primary_label(why)
                .with_label(variant.span, "the variant is here");
            self.report(found);
        }
        let name = flags.iter().find_map(|flag| flag.text).map(|(text, _)| text.to_string());
        JsonField { name, omit: false, omit_none: false, omit_empty: false }
    }

    /// Puts the flags of one field together, and reports those that do nothing.
    fn field_with(&mut self, flags: &[Flag], field: &Field, params: &[Ident], module: &str) -> JsonField {
        let has = |name: &str| flags.iter().any(|flag| flag.name == name);
        let name = &field.name.name;
        for (i, flag) in flags.iter().enumerate() {
            let is_twice = flags[..i].iter().any(|other| other.name == flag.name);
            let why = match flag.name {
                _ if is_twice => format!("`{name}` has it already"),
                "OmitNone" if !can_be_none(&field.ty, params) => format!("`{name}` is never `none`"),
                "OmitNone" if has("Omit") => format!("`{name}` is never written, because of `Omit`"),
                "OmitNone" if has("OmitEmpty") => "`OmitEmpty` leaves out `none` too".to_string(),
                "OmitEmpty" if !self.can_be_empty(&field.ty, params, module) => format!("`{name}` is never empty"),
                _ => continue,
            };
            let mut found = Diagnostic::error(format!("this `{}` does nothing", flag.name), flag.at)
                .with_code("json-fields")
                .with_label(field.name.span, "the field is here");
            let hidden = behind_pointers(&field.ty).item_name().filter(|name| self.registry.can_be_empty.contains_key(*name));
            if flag.name == "OmitEmpty" && !is_twice && let Some(ty) = hidden {
                let help = format!("write `pub` before `new` and `is_empty` of `{}`", short(ty));
                found = found.with_primary_label("this module can't call `new` and `is_empty` of the type").with_help(help);
                self.report(found);
                continue;
            }
            found = found.with_primary_label(why);
            if flag.name == "OmitEmpty" && !is_twice {
                found = found
                    .with_note("only an optional, a text, a list, a map and a `Json` can be empty: 0 and `false` are always written")
                    .with_note("a struct can be empty if it has `fn new()` without parameters, and `fn is_empty(&self) -> bool`");
            }
            self.report(found);
        }
        JsonField {
            name: flags.iter().find_map(|flag| flag.text).map(|(text, _)| text.to_string()),
            omit: has("Omit"),
            omit_none: has("OmitNone"),
            omit_empty: has("OmitEmpty"),
        }
    }

    /// True if a value of this type can be empty, as `json::can_be_empty` says it for each type that stands for `T`.
    fn can_be_empty(&self, ty: &TypeExpr, params: &[Ident], module: &str) -> bool {
        match &ty.kind {
            TypeKind::Optional(_) | TypeKind::List(_) | TypeKind::Map(..) => true,
            TypeKind::Ref { inner, .. } => self.can_be_empty(inner, params, module),
            TypeKind::Named(name) if name == "str" || name == super::json::JSON || is_param(ty, params) => true,
            _ => ty.item_name().is_some_and(|name| super::json::has_empty(&self.registry, name, module)),
        }
    }

    /// Two fields or variants can't have the same name in JSON.
    fn check_names(&mut self, of: Listed, all: &HashMap<String, JsonField>, names: &[(&str, &str, Span)]) {
        for (i, (field, text, at)) in names.iter().enumerate() {
            let known = of.names();
            let other = known.iter().find(|other| {
                let own = &other.name;
                own != field && own == text && all.get(own).is_none_or(|one| one.name.is_none())
            });
            let other = other.map(|other| other.span);
            let before = || names[..i].iter().find(|(_, other, _)| other == text).map(|(_, _, at)| *at);
            if let Some(other) = other.or_else(before) {
                let found = Diagnostic::error(format!("two {}s of `{}` have the name `{text}` in JSON", of.kind(), of.name()), *at)
                    .with_code("json-fields")
                    .with_label(other, "the other one is here");
                self.report(found);
            }
        }
    }
}

/// True for `T`, which can stand for anything.
fn is_param(ty: &TypeExpr, params: &[Ident]) -> bool {
    matches!(&ty.kind, TypeKind::Named(name) if params.iter().any(|param| param.name == *name))
}

/// For a struct with a `new()` that makes an empty one, and an `is_empty()`: whether every module can call the two.
fn has_empty(s: &StructDecl) -> Option<bool> {
    let function = |name: &str| s.methods.iter().find(|f| f.name.name == name && f.error_type.is_none() && f.type_params.is_empty());
    let is_struct = |ty: &TypeExpr| ty.item_name() == Some(&s.name.name);
    let gives = |f: &FnDecl, is_right: &dyn Fn(&TypeExpr) -> bool| f.return_type.as_ref().is_some_and(is_right);
    let new = function("new").filter(|f| f.params.is_empty() && gives(f, &is_struct))?;
    let is_empty = function("is_empty").filter(|f| {
        let is_pointer = matches!(f.params.as_slice(), [this] if matches!(this.ty.kind, TypeKind::Ref { mutable: false, .. }));
        f.has_self && is_pointer && gives(f, &|ty| ty.item_name() == Some("bool"))
    })?;
    Some(new.is_pub && is_empty.is_pub)
}

/// True if a value of this type can be `none`, as `json::can_be_none` says it for each type that stands for `T`.
fn can_be_none(ty: &TypeExpr, params: &[Ident]) -> bool {
    match &ty.kind {
        TypeKind::Optional(_) => true,
        TypeKind::Ref { inner, .. } => can_be_none(inner, params),
        _ => is_param(ty, params),
    }
}

/// True for `fn fields() -> [&str: [Field]]`. Anything else is reported where it is compared with the trait.
fn gives_fields(f: &FnDecl) -> bool {
    let is_list = |ty: &TypeExpr| matches!(&ty.kind, TypeKind::List(item) if item.item_name() == Some(FIELD));
    f.params.is_empty() && matches!(f.return_type.as_ref().map(|ty| &ty.kind), Some(TypeKind::Map(_, value)) if is_list(value))
}
