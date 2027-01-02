use super::answers::TypeAnswers;
use super::consts::Consts;
use super::generics::{Origin, Template, TemplateOrigin, Templates, Version, type_params_of, wrong_count};
use super::json::PrivateInJson;
use super::library::{Calls, InVersion, Number};
use super::limits::{EarlyDefault, EarlyType};
use super::own_names::{KnownVersion, LedTo, OwnName};
use super::traits::Traits;
use super::*;
use crate::modules::LANGUAGE_MODULE;
use crate::names::{is_std, main_number, module_of};
use crate::slips;
use crate::types::{EQUALS, SigPlaces, TASK, version_name};
use std::collections::VecDeque;

/// Functions of a type that run without a call: at the end of a value, in a `for`, for the key of a map, to show a value, and
/// to read what `fields()` says.
const CALLED_BY_ITSELF: [&str; 5] = ["close", "next", "key", "string", "fields"];

/// How to treat a source in a `from` that can't lend its borrow to the type that would keep it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Impossible {
    /// Report it.
    #[default]
    Refuse,
    /// Leave it out: with other types, the same `from` makes sense.
    LeaveOut,
    /// Report it only if no type could make it possible.
    RefuseIfCertain,
}

#[derive(Default)]
pub(super) struct ProgramChecker<'p> {
    pub(super) registry: TypeRegistry,
    pub(super) diagnostics: Vec<Diagnostic>,
    pub(super) templates: Templates<'p>,
    pub(super) consts: Consts<'p>,
    /// Mistakes in versions of generic code. A mistake that every version has is reported once.
    pub(super) in_versions: Vec<InVersion>,
    /// The same for versions of types. They only matter if the program uses the type.
    pub(super) in_types: HashMap<String, Vec<InVersion>>,
    /// The calls of the versions, for mistakes in the library.
    pub(super) calls: Calls,
    /// Every type written in the brackets of a call, as in `first[int](xs)`.
    pub(super) types_in_brackets: Vec<Type>,
    /// The place in ordinary code that led to the version being written out.
    pub(super) origin: Option<Origin>,
    /// Versions of types that were written out, but not checked as a group yet, with the note and the
    /// origin for their mistakes.
    pub(super) new_types: Vec<(Item, HashMap<String, Type>, Origin)>,
    /// Versions of functions that have a signature, but whose bodies weren't checked yet.
    pub(super) waiting: HashMap<String, Version>,
    /// The ones among those that something calls.
    pub(super) used: VecDeque<Version>,
    /// Everything that was written out and checked.
    pub(super) written_out: Vec<Item>,
    /// How many versions each generic declaration has.
    pub(super) versions: HashMap<String, usize>,
    /// How much code all versions together are.
    pub(super) written: usize,
    /// See `Program::left_out`.
    pub(super) left_out: Option<&'p HashSet<Span>>,
    /// The functions of the standard library that are only checked once something calls them, by the place of their names.
    /// Most programs need a small part of what the names in them lead to, such as a few methods of a type.
    pub(super) waiting_for_a_call: HashMap<Span, &'p FnDecl>,
    /// Where the names of the functions are that were called so far.
    pub(super) reached: Vec<Span>,
    /// How many versions of types are being written out now, each for a field of the one before.
    pub(super) types_inside: usize,
    /// The error for the version that went over a limit, after every mistake that was found before it. No
    /// other version is written out after that, so later mistakes can be consequences.
    pub(super) over_limit: Option<Vec<Diagnostic>>,
    /// Borrows with a lock, and without the data behind it (see `FnChecker::has_data_behind_locks`). Only a debug build looks for
    /// them, and it stops there if nothing is wrong in the whole program. A mistake in another function can be the reason too:
    /// when it keeps a pointer that its first line doesn't mention, nobody knows of it here.
    pub(super) without_data: Option<String>,
    pub(super) traits: Traits<'p>,
    /// Functions of an `impl` for a generic type that don't fit their trait.
    pub(super) in_impls: Vec<Diagnostic>,
    /// Mistakes in generic code that are certain because of a limit (see `take_certain_by_limits`).
    pub(super) by_limits: Vec<Diagnostic>,
    /// See `Findings::lent_by_limits`.
    pub(super) lent_by_limits: HashSet<Span>,
    /// The generic declaration that is written out or checked now. Its limits count there.
    pub(super) current: String,
    /// The function whose limits count in the body that is checked now, if that belongs to another function (see
    /// `check_what_is_called`).
    pub(super) within: Option<String>,
    /// The versions that a function with limits calls, each with the place of the call.
    pub(super) called: Vec<(Span, String)>,
    /// True once every `impl` is declared. Until then, `early_types` has the types whose limits have to be checked.
    pub(super) impls_known: bool,
    pub(super) early_types: Vec<EarlyType>,
    /// True if a type has two functions with one name, so that `check_own_names` has something to do. The fields after
    /// this one are only for that.
    pub(super) two_names: bool,
    pub(super) led_to: LedTo,
    /// The names in the last function that mean one of a trait because of a limit.
    pub(super) meant: HashMap<Span, (String, String)>,
    /// The places in each version that use a function of the type itself.
    pub(super) own_names: Vec<(String, OwnName)>,
    pub(super) versions_by_number: HashMap<Number, KnownVersion>,
    /// The types that type parameters have if a call doesn't say another one.
    pub(super) early_defaults: Vec<EarlyDefault>,
    /// True while generic code is checked by itself, with stand-ins for its type parameters.
    pub(super) alone: bool,
    pub(super) impossible: Impossible,
    /// Loops, `when` bindings and `else` whose item doesn't depend on a type parameter, and the ones
    /// whose item does.
    pub(super) settled_sites: HashSet<Span>,
    pub(super) open_sites: HashSet<Span>,
    /// What `Findings::private_in_json` has for each version.
    pub(super) private_in_json: Vec<(String, PrivateInJson)>,
    /// How much code the compiler has made itself, in bytes.
    pub(super) made_code: usize,
    /// What the functions checked so far had to know about types. Most of the next ones ask the same.
    pub(super) answers: TypeAnswers,
}

impl<'p> ProgramChecker<'p> {
    pub(super) fn error(&mut self, msg: impl Into<String>, span: Span) {
        self.report(Diagnostic::error(msg, span));
    }

    pub(super) fn report(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// True for a function of the standard library that the program can't call. Its body isn't checked.
    pub(super) fn is_left_out(&self, f: &FnDecl) -> bool {
        self.left_out.is_some_and(|all| all.contains(&f.span))
    }

    /// True if such a function of the standard library only runs when something that is checked calls it. The compiler calls
    /// some by itself: what an `impl` has, and a few others by their names. For `equals`, see `use_compared`.
    fn can_wait(&self, item: &Item, f: &FnDecl) -> bool {
        let name = match item {
            Item::Fn(f) => &f.name.name,
            Item::Struct(s) => &s.name.name,
            Item::Enum(e) => &e.name.name,
            _ => return false,
        };
        let by_itself = f.owner.is_some() && CALLED_BY_ITSELF.contains(&f.name.name.as_str());
        self.left_out.is_some() && !by_itself && is_std(name) && module_of(name) != LANGUAGE_MODULE
    }

    /// Checks a function that isn't generic, and adds it to `checked` if it isn't as it was written.
    fn check_ordinary(&mut self, f: &FnDecl, checked: &mut Vec<FnDecl>) {
        let mut decl = self.check_function(f, &HashMap::new());
        if let Some(same) = decl.as_mut().filter(|decl| **decl == *f) {
            // `let m: [int: Hold[str]] = [:]` stays as it is, but the later stages need `Hold[str]`.
            let used = self.types_in(&mut same.body);
            self.types_in_brackets.extend(used);
            same.body.stmts = Vec::new();
            self.registry.as_written.insert(f.key());
        }
        checked.extend(decl);
    }

    /// Checks the functions of `waiting_for_a_call` that were called, and the ones those call in turn.
    pub(super) fn check_reached(&mut self, checked: &mut Vec<FnDecl>) {
        while let Some(called) = self.reached.pop() {
            if let Some(f) = self.waiting_for_a_call.remove(&called) {
                self.check_ordinary(f, checked);
            }
        }
    }

    /// Nothing calls the functions that still wait.
    pub(super) fn leave_out_the_rest(&mut self) {
        let rest = std::mem::take(&mut self.waiting_for_a_call);
        self.registry.left_out.extend(rest.values().map(|f| f.key()));
    }

    pub(super) fn check_program(&mut self, program: &'p Program) {
        self.left_out = program.left_out.as_ref();
        self.registry.file_starts.clone_from(&program.file_starts);
        self.registry.renamed.clone_from(&program.renamed);
        self.registry.text_goes_to.clone_from(&program.text_goes_to);
        self.collect_type_names(program);
        // The types below can have a constant as the length of an array.
        self.collect_consts(program);
        program.lengths.iter().for_each(|len| self.work_out_length(len));
        self.resolve_declarations(program);
        self.resolve_consts();
        let defaults = self.collect_defaults(program);
        for f in program.items.iter().flat_map(Item::functions) {
            if f.is_c {
                self.check_c_signature(f);
            } else if !self.is_generic(f) {
                self.resolve_from_clauses(f);
                self.check_fn_types_of(f);
            }
        }
        for item in &program.items {
            if type_params_of(item).is_empty() {
                self.check_fn_types_in(item);
            }
            if let Item::Trait(t) = item {
                self.check_trait(t);
            }
        }
        self.check_impls();
        self.read_json_fields(program);
        self.read_own_json(program);
        self.registry.analyze_recursive_types();
        self.check_recursive_value_types(&program.items);
        self.check_top_level_array_sizes(&program.items);
        self.settle_new_types();
        self.check_defaults(defaults);
        if self.has_generics() {
            self.check_generics_alone();
        }

        let mut seen_tests: HashSet<&str> = HashSet::new();
        for item in &program.items {
            if let Item::Test(t) = item && !seen_tests.insert(t.name.name.as_str()) {
                self.error(format!("there are two tests called \"{}\"", t.name.name), t.name.span);
            }
        }

        let mut checked = Vec::new();
        for (item, f) in program.items.iter().flat_map(|item| item.functions().iter().map(move |f| (item, f))) {
            // Skip duplicate function definitions already reported.
            if let Some(sig) = self.registry.functions.get(&f.key())
                && sig.span != f.span
            {
                continue;
            }
            if self.is_left_out(f) {
                self.registry.left_out.insert(f.key());
            } else if !self.is_generic(f) && !f.is_c {
                if self.can_wait(item, f) {
                    self.waiting_for_a_call.insert(f.name.span, f);
                } else {
                    self.check_ordinary(f, &mut checked);
                }
            }
        }
        let mut test_idx = 0usize;
        for item in &program.items {
            if let Item::Test(t) = item {
                let synth = t.as_fn(test_idx);
                test_idx += 1;
                checked.extend(self.check_function(&synth, &HashMap::new()));
            }
        }
        if self.has_new_names() {
            self.finish_generics(program, checked);
        } else {
            self.check_reached(&mut checked);
            self.leave_out_the_rest();
            self.finish_loops(checked);
        }
        if let Some(found) = self.over_limit.take() {
            self.diagnostics = found;
        }
    }

    pub(super) fn collect_type_names(&mut self, program: &'p Program) {
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if is_builtin_type(&s.name.name) || is_builtin_function(&s.name.name) {
                        let what = if is_builtin_type(&s.name.name) { "type" } else { "function" };
                        let message = format!("cannot redefine built-in {what} `{}`", s.name.name);
                        self.error(message, s.name.span);
                        continue;
                    }
                    // A second struct of C with the same name is reported with the imports.
                    if s.c.is_some() && self.registry.type_places.contains_key(&s.name.name) || !self.is_first_type(&s.name) {
                        continue;
                    }
                    if !s.type_params.is_empty() {
                        self.add_generic_type(&s.name, &s.type_params, item);
                        continue;
                    }
                    if let Some(c) = &s.c {
                        self.registry.c_structs.insert(s.name.name.clone());
                        if c.has_fields {
                            let (is_union, has_more) = (c.is_union, c.more.is_some());
                            let layout = CLayout { is_union, has_more, ..CLayout::default() };
                            self.registry.c_layouts.insert(s.name.name.clone(), layout);
                        }
                    }
                    self.registry.structs.insert(
                        s.name.name.clone(),
                        StructDef {
                            name: s.name.name.clone(),
                            fields: Vec::new(),
                            span: s.span,
                        },
                    );
                }
                Item::Enum(e) => {
                    if is_builtin_type(&e.name.name) || is_builtin_function(&e.name.name) {
                        let what = if is_builtin_type(&e.name.name) { "type" } else { "function" };
                        let message = format!("cannot redefine built-in {what} `{}`", e.name.name);
                        self.error(message, e.name.span);
                        continue;
                    }
                    if !self.is_first_type(&e.name) {
                        continue;
                    }
                    if !e.type_params.is_empty() {
                        self.add_generic_type(&e.name, &e.type_params, item);
                        continue;
                    }
                    self.registry.enums.insert(
                        e.name.name.clone(),
                        EnumDef {
                            name: e.name.name.clone(),
                            variants: Vec::new(),
                            span: e.span,
                        },
                    );
                }
                Item::Trait(t) => {
                    if is_builtin_type(&t.name.name) || is_builtin_function(&t.name.name) {
                        let message = format!("`{}` is built in, so a trait can't have that name", t.name.name);
                        self.error(message, t.name.span);
                    } else if self.is_first_type(&t.name) {
                        self.collect_trait(t);
                        self.collect_bodies(t);
                    }
                }
                Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Impl(_) => {}
            }
        }
    }

    /// Notes where a type is declared. Reports it if there already is one with that name.
    fn is_first_type(&mut self, Ident { name, span }: &Ident) -> bool {
        if let Some(first) = self.registry.type_places.get(name) {
            let found = duplicate(format!("there are two types called `{name}`"), *span, *first);
            self.report(found);
            return false;
        }
        self.registry.type_places.insert(name.clone(), *span);
        true
    }

    pub(super) fn resolve_declarations(&mut self, program: &'p Program) {
        let mut seen_fns: HashMap<String, Span> = HashMap::new();
        self.collect_limits(program);
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    // A struct of C is only known in its file anyway.
                    for field in s.fields.iter().filter(|f| !f.is_pub && s.c.is_none()) {
                        self.registry.private.insert(format!("{}.{}", s.name.name, field.name.name), field.name.span);
                    }
                    if s.type_params.is_empty() {
                        // Never overwrite the original struct with a duplicate definition.
                        let def = self.registry.structs.get(&s.name.name);
                        if def.is_none_or(|d| d.span != s.span) {
                            continue;
                        }
                        self.resolve_fields(s);
                    } else if !self.is_template(item) {
                        continue;
                    }
                    for method in &s.methods {
                        self.declare_fn(method, &s.type_params, &mut seen_fns);
                    }
                }
                Item::Enum(e) => {
                    if e.type_params.is_empty() {
                        let def = self.registry.enums.get(&e.name.name);
                        if def.is_none_or(|d| d.span != e.span) {
                            continue;
                        }
                        self.resolve_variants(e);
                    } else if !self.is_template(item) {
                        continue;
                    }
                    for method in &e.methods {
                        let name = &method.name;
                        if let Some(variant) = e.variants.iter().find(|v| v.name.name == name.name) {
                            let message = format!("enum `{}` already has a variant named `{}`", e.name.name, name.name);
                            let found = duplicate(message, name.span, variant.name.span);
                            self.report(found);
                            continue;
                        }
                        self.declare_fn(method, &e.type_params, &mut seen_fns);
                    }
                }
                Item::Fn(f) => self.declare_fn(f, &[], &mut seen_fns),
                Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {}
            }
        }
        // An `impl` can stand before its type, and use the methods of the type.
        for item in &program.items {
            if let Item::Impl(i) = item {
                self.declare_impl(i, &mut seen_fns);
            }
        }
        self.check_early_types();
    }

    /// Works out the types of a struct's fields.
    pub(super) fn resolve_fields(&mut self, s: &StructDecl) {
        let mut fields = Vec::new();
        for (i, f) in s.fields.iter().enumerate() {
            if let Some(first) = s.fields[..i].iter().find(|other| other.name.name == f.name.name) {
                let message = format!("`{}` has two fields called `{}`", s.name.name, f.name.name);
                let found = duplicate(message, f.name.span, first.name.span);
                self.report(found);
            }
            let mut ty = self.resolve_value_type(&f.ty);
            if s.c.is_some() {
                ty = self.check_c_field(ty, f.ty.span);
            }
            fields.push((f.name.name.clone(), ty, f.name.span));
        }
        if let Some(def) = self.registry.structs.get_mut(&s.name.name) {
            def.fields = fields;
        }
    }

    /// Works out the types in an enum's variants.
    pub(super) fn resolve_variants(&mut self, e: &EnumDecl) {
        let mut variants = Vec::new();
        for (i, v) in e.variants.iter().enumerate() {
            if let Some(first) = e.variants[..i].iter().find(|other| other.name.name == v.name.name) {
                let message = format!("`{}` has two variants called `{}`", e.name.name, v.name.name);
                let found = duplicate(message, v.name.span, first.name.span);
                self.report(found);
            }
            let mut vfields = Vec::new();
            for (i, vf) in v.fields.iter().enumerate() {
                let mut earlier = v.fields[..i].iter().filter_map(|other| other.name.as_ref());
                if let Some(n) = &vf.name
                    && let Some(first) = earlier.find(|other| other.name == n.name)
                {
                    let message = format!("`{}.{}` has two fields called `{}`", e.name.name, v.name.name, n.name);
                    let found = duplicate(message, n.span, first.span);
                    self.report(found);
                }
                let ty = self.resolve_value_type(&vf.ty);
                vfields.push((vf.name.as_ref().map(|n| n.name.clone()), ty, vf.span));
            }
            variants.push(VariantDef {
                name: v.name.name.clone(),
                fields: vfields,
                span: v.name.span,
            });
        }
        if let Some(def) = self.registry.enums.get_mut(&e.name.name) {
            def.variants = variants;
        }
    }

    /// Records a function or method. `owner_params` are the type parameters of the type around it.
    pub(super) fn declare_fn(
        &mut self,
        f: &'p FnDecl,
        owner_params: &'p [Ident],
        seen_fns: &mut HashMap<String, Span>,
    ) {
        let key = f.key();
        if f.owner.is_some() && !f.is_pub {
            self.registry.private.insert(format!("{key}()"), f.name.span);
        }
        if f.owner.is_none() && is_builtin_function(&key) {
            self.error(
                format!("cannot redefine built-in function `{key}`"),
                f.name.span,
            );
            return;
        }
        if f.owner.is_some() && f.name.name == "copy" {
            let found = Diagnostic::error("cannot define a method named `copy`", f.name.span)
                .with_code("method-named-copy")
                .with_note("every type already has a built-in `.copy()` method");
            self.report(found);
            return;
        }
        if let Some(owner) = f.owner.as_ref().filter(|_| f.is_auto) {
            let by_value = matches!(f.params.as_slice(), [p] if f.has_self && !matches!(p.ty.kind, TypeKind::Ref { .. }));
            if by_value && f.return_type.is_none() && f.type_params.is_empty() {
                self.registry.auto_close.insert(owner.clone());
            } else {
                let message = "`auto fn close(self)` cannot take other parameters or return a value";
                self.report(Diagnostic::error(message, f.name.span).with_code("auto-close-signature"));
            }
        }
        if let Some(owner) = f.owner.as_ref().filter(|_| f.name.name == "equals") {
            let params: Vec<&str> = owner_params.iter().map(|p| p.name.as_str()).collect();
            if is_equals(f, owner, &params) {
                self.registry.own_equals.insert(owner.clone());
            } else {
                let of = if params.is_empty() { String::new() } else { format!("[{}]", params.join(", ")) };
                let found = Diagnostic::error("`equals` has the wrong signature for `==`", f.name.span)
                    .with_code("equals-signature")
                    .with_help(format!("write `fn equals(&self, other: &{owner}{of}) -> bool`"));
                self.report(found);
            }
        }
        if let Some(first) = seen_fns.get(&key) {
            let found = duplicate(format!("there are two functions called `{key}`"), f.name.span, *first);
            let is_rule = f.owner.is_some() && crate::names::without_impl(&f.name.name) == EQUALS;
            self.report(match is_rule {
                true => found.with_help("`==` can only follow one of them, so leave the other one out"),
                false => found,
            });
            return;
        }
        seen_fns.insert(key.clone(), f.name.span);
        if let Some(first) = self.registry.type_places.get(&key) {
            let message = format!("function `{key}` conflicts with existing type `{key}`");
            let found = duplicate(message, f.name.span, *first);
            self.report(found);
            return;
        }
        self.check_type_params(&f.type_params, owner_params);
        self.check_type_defaults(f, owner_params);
        if !self.is_generic(f) {
            self.record_signature(f);
        } else if main_number(&key).is_some() {
            self.error("`main` cannot have type parameters", f.name.span);
        } else {
            let template = Template { decl: f, owner_params, origin: TemplateOrigin::Declared };
            self.templates.functions.insert(key, template);
        }
    }

    /// Works out the types in the signature of a function that isn't generic.
    pub(super) fn record_signature(&mut self, f: &FnDecl) {
        let key = f.key();
        let sig = self.signature_of(f, key.clone());
        if f.is_c {
            self.registry.c_functions.insert(key.clone());
            if let Some(params) = c_calls_back::c_params(f) {
                self.registry.c_params.insert(key.clone(), params);
            }
        }
        self.registry.functions.insert(key, sig);
    }

    /// The same without storing it. The `from`s are still missing.
    pub(super) fn signature_of(&mut self, f: &FnDecl, key: String) -> FnSig {
        let mut params = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            if let Some(first) = f.params[..i].iter().find(|other| other.name.name == p.name.name) {
                let message = format!("`{key}` has two parameters called `{}`", p.name.name);
                let found = duplicate(message, p.name.span, first.name.span);
                self.report(found);
            }
            let ty = self.resolve_value_type(&p.ty);
            params.push((p.name.name.clone(), ty, p.span));
        }
        let return_type = f
            .return_type
            .as_ref()
            .map(|t| self.resolve_return_type(t))
            .unwrap_or(Type::Void);
        let error_type = f.error_type.as_ref().map(|t| self.resolve_value_type(t));

        if main_number(&key).is_some() {
            if !params.is_empty() {
                self.error("`main` cannot take parameters", f.name.span);
            }
            if return_type != Type::Void && !return_type.is_error() {
                self.error(
                    format!("`main` must return `void`, found `{return_type}`"),
                    f.name.span,
                );
            }
            // Its error is printed when the program ends.
            if let (Some(ty), Some(written)) = (&error_type, &f.error_type)
                && !ty.is_error()
                && !matches!(ty, Type::Str | Type::StrView)
            {
                self.report(
                    Diagnostic::error(format!("`main` can only fail with `str`, found `{ty}`"), written.span)
                        .with_code("main-error-type")
                        .with_help("write `fails str`, and turn other errors into text"),
                );
            }
        }

        FnSig {
            name: key,
            has_self: f.has_self,
            param_from: vec![Vec::new(); params.len()],
            params,
            return_type,
            return_from: None,
            error_type,
            error_from: None,
            gives_held: Vec::new(),
            is_closure: false,
            span: f.span,
            places: SigPlaces {
                name: f.name.span,
                result: f.return_type.as_ref().map(|t| t.span).unwrap_or_default(),
                error: f.error_type.as_ref().map(|t| t.span).unwrap_or_default(),
            },
        }
    }

    /// Resolves every `from` of a function, once the fields of all types are known.
    pub(super) fn resolve_from_clauses(&mut self, f: &FnDecl) {
        let key = f.key();
        let Some(mut sig) = self.registry.functions.get(&key).cloned() else {
            return;
        };
        if sig.span != f.span {
            return;
        }
        // With stand-ins for type parameters, not every mistake is reported.
        if !self.resolve_from_in(f, &mut sig) && !self.alone {
            self.traits.wrong_from.insert(key.clone());
        }
        self.registry.functions.insert(key, sig);
    }

    /// The same for a signature that isn't stored. False if there is a mistake in them.
    pub(super) fn resolve_from_in(&mut self, f: &FnDecl, sig: &mut FnSig) -> bool {
        let place = sig.name.clone();
        let impossible =
            if self.traits.repeated_from.contains(&f.span) { Impossible::LeaveOut } else { self.impossible };
        let mut check = FromCheck::new(&self.registry, impossible, &place);
        let params: Vec<&[FromPath]> = f.params.iter().map(|p| p.from.as_slice()).collect();
        check.resolve(sig, &params, &f.return_from, &f.error_from);
        let is_right = check.found.is_empty();
        self.diagnostics.extend(check.found);
        is_right
    }

    /// Reports wrong `from`s in the function types that a function has in its signature.
    pub(super) fn check_fn_types_of(&mut self, f: &FnDecl) {
        let types = f.params.iter().map(|p| &p.ty);
        self.check_fn_types(&f.key(), types.chain(&f.return_type).chain(&f.error_type));
    }

    /// Does the same for the fields of a struct or enum.
    pub(super) fn check_fn_types_in(&mut self, item: &Item) {
        match item {
            Item::Struct(s) => self.check_fn_types(&s.name.name, s.fields.iter().map(|f| &f.ty)),
            Item::Enum(e) => {
                let fields = e.variants.iter().flat_map(|v| &v.fields);
                self.check_fn_types(&e.name.name, fields.map(|f| &f.ty));
            }
            Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {}
        }
    }

    fn check_fn_types<'t>(&mut self, place: &str, types: impl Iterator<Item = &'t TypeExpr>) {
        let mut check = FromCheck::new(&self.registry, self.impossible, place);
        types.for_each(|ty| check.check_type(ty));
        self.diagnostics.extend(check.found);
    }

    pub(super) fn resolve_value_type(&mut self, te: &TypeExpr) -> Type {
        self.write_out_types_in(te);
        resolve_type_with_registry(&self.registry, te, false, &mut self.diagnostics)
    }

    pub(super) fn resolve_return_type(&mut self, te: &TypeExpr) -> Type {
        self.write_out_types_in(te);
        resolve_type_with_registry(&self.registry, te, true, &mut self.diagnostics)
    }

    /// Deterministically rejects infinite-size recursive value types (cycles that do not pass
    /// through an optional `T?`, enum payload, `[T]`, `[K: V]`, or pointer) and uninhabited
    /// recursive types that have no finite base case.
    pub(super) fn check_recursive_value_types(&mut self, items: &[Item]) {
        let mut infinite_types: HashSet<String> = HashSet::new();
        for item in items {
            if let Item::Struct(s) = item
                && self.registry.owned_cycle_types.contains(&s.name.name)
                && self.registry.closes_itself(&s.name.name)
            {
                let message = format!("recursive struct `{}` cannot have `auto fn close(self)`", s.name.name);
                let found = Diagnostic::error(message, s.name.span)
                    .with_code("recursive-type")
                    .with_note("a type that closes itself cannot contain itself, including inside a list or map");
                self.report(found);
            }
            match item {
                Item::Struct(s) => {
                    if self
                        .registry
                        .structs
                        .get(&s.name.name)
                        .is_none_or(|d| d.span != s.span)
                    {
                        continue;
                    }
                    if self.has_infinite_size(&s.name.name) {
                        infinite_types.insert(s.name.name.clone());
                        let name = &s.name.name;
                        let help = match s.c {
                            Some(_) => format!("in C this can only be a pointer, such as `*mut {name}?`"),
                            None => format!("break the cycle with `{name}?`, `[{name}]`, or an `enum`"),
                        };
                        let found = Diagnostic::error(format!("recursive struct `{name}` has infinite size"), s.span)
                            .with_code("recursive-type")
                            .with_help(help);
                        self.report(found);
                    }
                }
                Item::Enum(e) => {
                    if self
                        .registry
                        .enums
                        .get(&e.name.name)
                        .is_none_or(|d| d.span != e.span)
                    {
                        continue;
                    }
                    if self.has_infinite_size(&e.name.name) {
                        infinite_types.insert(e.name.name.clone());
                        let name = &e.name.name;
                        let found = Diagnostic::error(format!("recursive enum `{name}` has infinite size"), e.span)
                            .with_code("recursive-type")
                            .with_help(format!("break the cycle with `{name}?` or `[{name}]`"));
                        self.report(found);
                    }
                }
                Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {}
            }
        }

        for item in items {
            match item {
                Item::Struct(s) => {
                    if self
                        .registry
                        .structs
                        .get(&s.name.name)
                        .is_none_or(|d| d.span != s.span)
                        || self.registry.constructible.contains(&s.name.name)
                        || infinite_types.contains(&s.name.name)
                        || self.type_reaches_any_inline(&s.name.name, &infinite_types)
                    {
                        continue;
                    }
                    let message = format!("recursive struct `{}` has no base case", s.name.name);
                    let found = Diagnostic::error(message, s.span)
                        .with_code("recursive-type")
                        .with_note("a value of this type can never be constructed");
                    self.report(found);
                }
                Item::Enum(e) => {
                    if self
                        .registry
                        .enums
                        .get(&e.name.name)
                        .is_none_or(|d| d.span != e.span)
                        || self.registry.constructible.contains(&e.name.name)
                        || infinite_types.contains(&e.name.name)
                        || self.type_reaches_any_inline(&e.name.name, &infinite_types)
                    {
                        continue;
                    }
                    let message = format!("recursive enum `{}` has no base case", e.name.name);
                    let found = Diagnostic::error(message, e.span)
                        .with_code("recursive-type")
                        .with_note("a value of this type can never be constructed");
                    self.report(found);
                }
                Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {}
            }
        }
    }

    /// True if a value of the type `name` would hold another one of the same type, without a box.
    fn has_infinite_size(&self, name: &str) -> bool {
        // Most types aren't in a cycle at all, and then there is nothing to go through.
        self.registry.inline_cycle_types.contains(name)
            && self.type_reaches_self_post_box(name, name, &mut HashSet::new())
    }

    pub(super) fn type_reaches_self_post_box(
        &self,
        cur: &str,
        target: &str,
        visited: &mut HashSet<String>,
    ) -> bool {
        let mut children = Vec::new();
        if let Some(s) = self.registry.structs.get(cur) {
            for (_, fty, _) in &s.fields {
                self.registry.collect_post_box_inline_deps(fty, &mut children);
            }
        } else if let Some(e) = self.registry.enums.get(cur) {
            for v in &e.variants {
                for (_, fty, _) in &v.fields {
                    if !self.registry.is_boxed_enum_field(cur, fty) {
                        self.registry.collect_post_box_inline_deps(fty, &mut children);
                    }
                }
            }
        }
        for child in children {
            if child == target {
                return true;
            }
            if visited.insert(child.clone())
                && self.type_reaches_self_post_box(&child, target, visited)
            {
                return true;
            }
        }
        false
    }

    pub(super) fn type_reaches_any_inline(&self, start: &str, targets: &HashSet<String>) -> bool {
        if targets.is_empty() {
            return false;
        }
        let mut visited = HashSet::new();
        let mut stack = vec![start.to_string()];
        while let Some(cur) = stack.pop() {
            let mut children = Vec::new();
            if let Some(s) = self.registry.structs.get(&cur) {
                for (_, fty, _) in &s.fields {
                    self.registry.collect_post_box_inline_deps(fty, &mut children);
                }
            } else if let Some(e) = self.registry.enums.get(&cur) {
                for v in &e.variants {
                    for (_, fty, _) in &v.fields {
                        self.registry.collect_post_box_inline_deps(fty, &mut children);
                    }
                }
            }
            for child in children {
                if targets.contains(&child) {
                    return true;
                }
                if visited.insert(child.clone()) {
                    stack.push(child);
                }
            }
        }
        false
    }

    pub(super) fn check_top_level_array_sizes(&mut self, items: &[Item]) {
        self.check_own_keys();
        for item in items {
            match item {
                Item::Struct(s) => {
                    if let Some(def) = self.registry.structs.get(&s.name.name).cloned()
                        && def.span == s.span
                    {
                        let before = self.diagnostics.len();
                        for ((_, fty, _), field) in def.fields.iter().zip(&s.fields) {
                            check_array_size_limits(&self.registry, fty, field.span, &mut self.diagnostics);
                            check_map_keys(&self.registry, fty, &field.ty, &mut self.diagnostics);
                        }
                        if self.diagnostics.len() == before {
                            let size = self.registry.find_size(&Type::Struct(s.name.name.clone()));
                            let too_large = too_large("struct", &s.name.name, size, s.span);
                            let help = "use a dynamic list `[T]` or pointers for large fields";
                            self.diagnostics.extend(too_large.map(|found| found.with_help(help)));
                        }
                    }
                }
                Item::Enum(e) => {
                    if let Some(def) = self.registry.enums.get(&e.name.name).cloned()
                        && def.span == e.span
                    {
                        let before = self.diagnostics.len();
                        for (v, written) in def.variants.iter().zip(&e.variants) {
                            for ((_, fty, fspan), field) in v.fields.iter().zip(&written.fields) {
                                check_array_size_limits(&self.registry, fty, *fspan, &mut self.diagnostics);
                                check_map_keys(&self.registry, fty, &field.ty, &mut self.diagnostics);
                            }
                        }
                        if self.diagnostics.len() == before {
                            let size = self.registry.find_size(&Type::Enum(e.name.name.clone()));
                            let too_large = too_large("enum", &e.name.name, size, e.span);
                            let help = "use a dynamic list `[T]` or pointers for large fields";
                            self.diagnostics.extend(too_large.map(|found| found.with_help(help)));
                        }
                    }
                }
                Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {}
            }
        }
        for f in items.iter().flat_map(Item::functions) {
            self.check_fn_array_sizes(f);
        }
    }

    pub(super) fn check_fn_array_sizes(&mut self, f: &FnDecl) {
        if let Some(sig) = self.registry.functions.get(&f.key()).cloned()
            && sig.span == f.span
        {
            for (_, pty, pspan) in &sig.params {
                check_array_size_limits(&self.registry, pty, *pspan, &mut self.diagnostics);
            }
            for ((_, ty, _), param) in sig.params.iter().zip(&f.params) {
                check_map_keys(&self.registry, ty, &param.ty, &mut self.diagnostics);
            }
            if let Some(rt) = &f.return_type {
                check_array_size_limits(
                    &self.registry,
                    &sig.return_type,
                    rt.span,
                    &mut self.diagnostics,
                );
                check_map_keys(&self.registry, &sig.return_type, rt, &mut self.diagnostics);
            }
            if let (Some(et_ast), Some(et)) = (&f.error_type, &sig.error_type) {
                check_array_size_limits(&self.registry, et, et_ast.span, &mut self.diagnostics);
                check_map_keys(&self.registry, et, et_ast, &mut self.diagnostics);
            }
        }
    }
}

/// Resolves the `from`s of a function or a function type, and reports the wrong ones.
pub(super) struct FromCheck<'r> {
    registry: &'r TypeRegistry,
    impossible: Impossible,
    /// The function or type around it, whose module decides which private fields it can name.
    place: &'r str,
    pub(super) found: Vec<Diagnostic>,
}

impl<'r> FromCheck<'r> {
    pub(super) fn new(registry: &'r TypeRegistry, impossible: Impossible, place: &'r str) -> Self {
        Self {
            registry,
            impossible,
            place,
            found: Vec::new(),
        }
    }

    fn report(&mut self, diagnostic: Diagnostic) {
        self.found.push(diagnostic);
    }

    /// Checks every function type in `te`.
    pub(super) fn check_type(&mut self, te: &TypeExpr) {
        te.parts().into_iter().for_each(|part| self.check_type(part));
        let TypeKind::Fn(f) = &te.kind else {
            return;
        };
        let names: Vec<&Ident> = f.params.iter().filter_map(|p| p.name.as_ref()).collect();
        for (i, name) in names.iter().enumerate() {
            if let Some(first) = names[..i].iter().find(|n| n.name == name.name) {
                let message = format!("this function type has two parameters called `{}`", name.name);
                self.report(duplicate(message, name.span, first.span).with_code("duplicate"));
            }
        }
        let from: Vec<&[FromPath]> = f.params.iter().map(|p| p.from.as_slice()).collect();
        if from.iter().all(|p| p.is_empty()) && f.return_from.is_empty() && f.error_from.is_empty() {
            return;
        }
        let registry = self.registry;
        let resolve = |ty: &TypeExpr| resolve_type_with_registry(registry, ty, true, &mut Vec::new());
        let name = |p: &FnTypeParam| p.name.as_ref().map(|n| n.name.clone()).unwrap_or_default();
        let mut sig = FnSig {
            name: String::new(),
            has_self: false,
            params: f.params.iter().map(|p| (name(p), resolve(&p.ty), p.span)).collect(),
            param_from: vec![Vec::new(); f.params.len()],
            return_type: f.return_type.as_ref().map_or(Type::Void, resolve),
            return_from: None,
            error_type: f.error_type.as_ref().map(resolve),
            error_from: None,
            gives_held: Vec::new(),
            is_closure: false,
            span: te.span,
            places: SigPlaces::default(),
        };
        self.resolve(&mut sig, &from, &f.return_from, &f.error_from);
    }

    /// Fills in the sources of a signature from what is written after each `from`.
    fn resolve(&mut self, sig: &mut FnSig, params: &[&[FromPath]], return_from: &[FromPath], error_from: &[FromPath]) {
        for (i, from) in params.iter().enumerate() {
            if from.is_empty() || sig.params[i].1.is_error() {
                continue;
            }
            let stores = self.registry.stores_in(&sig.params[i].1);
            if stores.is_empty() {
                let refuse = match self.impossible {
                    Impossible::Refuse => true,
                    Impossible::LeaveOut => false,
                    // A `&` parameter stays one, whatever is behind it.
                    Impossible::RefuseIfCertain => {
                        matches!(sig.params[i].1, Type::Ref { mutable: false, .. })
                            || !self.registry.mentions_stand_in(&sig.params[i].1)
                    }
                };
                if refuse {
                    let message = format!("`{}` is not `&mut`, so it cannot use `from`", sig.params[i].0);
                    let found = Diagnostic::error(message, from[0].span)
                        .with_code("from-not-mutable")
                        .with_help("remove this `from`");
                    self.report(found);
                }
                continue;
            }
            let label = format!("`{}`", sig.params[i].0);
            sig.param_from[i] = self
                .resolve_from(sig, from, &stores, Some(i), &label)
                .unwrap_or_default();
        }
        if !return_from.is_empty() && !sig.return_type.is_error() {
            let holder = [sig.return_type.clone()];
            let label = format!("a returned `{}`", sig.return_type);
            sig.return_from = self.resolve_from(sig, return_from, &holder, None, &label);
        }
        if !error_from.is_empty()
            && let Some(err) = sig.error_type.clone()
            && !err.is_error()
        {
            let label = format!("a failed `{err}`");
            sig.error_from = self.resolve_from(sig, error_from, &[err], None, &label);
        }
    }

    /// Resolves the sources of one `from`. `holders` are the types that would keep the borrow, and
    /// `target` is the parameter being stored into, if any.
    ///
    /// Returns None if every source was a mistake, which is the same as writing no `from`: one error
    /// is enough.
    fn resolve_from(
        &mut self,
        sig: &FnSig,
        paths: &[FromPath],
        holders: &[Type],
        target: Option<usize>,
        label: &str,
    ) -> Option<Vec<FromSource>> {
        let mut out: Vec<FromSource> = Vec::new();
        let mut places = Vec::new();
        let before = self.found.len();
        for path in paths {
            let name = &path.param.name;
            let Some(param) = sig.params.iter().position(|(n, _, _)| n == name) else {
                let what = match sig.name.as_str() {
                    "" => "this function type".to_string(),
                    // `add` for `Stack[i64].add`
                    full => {
                        let name = full.split('[').next().unwrap_or(full);
                        let name = if full.contains("].") { full.rsplit('.').next().unwrap_or(full) } else { name };
                        format!("`{}`", name.rsplit('.').next().unwrap_or(name))
                    }
                };
                let message = format!("{what} has no parameter `{name}`");
                let found = Diagnostic::error(message, path.param.span).with_code("from-unknown-parameter");
                let known = sig.params.iter().map(|(name, _, span)| (name.as_str(), *span));
                self.report(or_similar(found, name, known, "declared here"));
                continue;
            };
            if target == Some(param) {
                let found = Diagnostic::error(format!("`{name}` already keeps its own borrows"), path.span)
                    .with_code("from-own-borrow")
                    .with_help(format!("remove `{name}` from this `from`"));
                self.report(found);
                continue;
            }
            let mut ty = sig.params[param].1.clone();
            let mut known = !ty.is_error();
            for (i, field) in path.fields.iter().enumerate() {
                if !known {
                    break;
                }
                let base = match &ty {
                    Type::Ref { inner, .. } if i == 0 => &**inner,
                    other => other,
                };
                if matches!(base, Type::Ref { .. }) {
                    // The caller can't tell apart the fields of data behind a second pointer.
                    let mut shorter = path.clone();
                    shorter.fields.truncate(i);
                    let found = Diagnostic::error(format!("`from` cannot look through pointer `{shorter}`"), path.span)
                        .with_code("from-through-pointer")
                        .with_help(format!("write `from {shorter}`"));
                    self.report(found);
                    known = false;
                    break;
                }
                if let Type::Struct(s) = base
                    && let Some(problem) = self.registry.private_member(self.place, s, field, false)
                {
                    self.report(problem);
                    known = false;
                    break;
                }
                let found = match base {
                    Type::Struct(s) => self.registry.structs.get(s).and_then(|def| {
                        let field = def.fields.iter().find(|(n, _, _)| *n == field.name);
                        field.map(|(_, fty, _)| fty.clone())
                    }),
                    _ => None,
                };
                match found {
                    Some(fty) => {
                        known = !fty.is_error();
                        ty = fty;
                    }
                    None => {
                        let message = format!("`{ty}` has no field `{}`", field.name);
                        let found = Diagnostic::error(message, field.span).with_code("no-such-member");
                        let fields = match base {
                            Type::Struct(s) => self.registry.known_fields(s),
                            _ => Vec::new(),
                        };
                        self.report(or_similar(found, &field.name, fields, "defined here"));
                        known = false;
                    }
                }
            }
            if !known {
                continue;
            }
            // A `T` can point into a field that is behind a pointer, whatever that field is.
            let is_behind_pointer = !path.fields.is_empty() && matches!(sig.params[param].1, Type::Ref { .. });
            let possible = holders.iter().any(|holder| {
                self.registry.output_can_borrow_from(holder, &ty)
                    || is_behind_pointer && self.registry.mentions_stand_in(holder)
            });
            if !possible {
                let refuse = match self.impossible {
                    Impossible::Refuse => true,
                    Impossible::LeaveOut => false,
                    Impossible::RefuseIfCertain => {
                        let open = |ty: &Type| self.registry.mentions_stand_in(ty);
                        let never_holds = |ty: &Type| !open(ty) && !self.registry.contains_borrow(ty);
                        holders.iter().all(never_holds)
                            || (!open(&ty)
                                && (!holders.iter().any(open) || !self.registry.contains_borrow(&ty)))
                    }
                };
                if refuse {
                    let found = Diagnostic::error(format!("{label} cannot hold a borrow from `{path}`"), path.span)
                        .with_code("from-cannot-hold")
                        .with_note(format!("`{path}` has type `{ty}`"));
                    self.report(found);
                }
                continue;
            }
            let source = FromSource {
                param,
                fields: path.fields.iter().map(|f| f.name.clone()).collect(),
            };
            if let Some(at) = out.iter().position(|other| *other == source) {
                let found = Diagnostic::error(format!("`{path}` is listed twice in `from`"), path.span)
                    .with_code("from-twice")
                    .with_label(places[at], "first listed here");
                self.report(found);
            } else {
                out.push(source);
                places.push(path.span);
            }
        }
        let all_mistakes = out.is_empty() && self.found.len() > before;
        (!all_mistakes).then_some(out)
    }
}

/// True if `f` is an `equals` that `==` can use for the type `owner`.
fn is_equals(f: &FnDecl, owner: &str, params: &[&str]) -> bool {
    let is_owner = |ty: &TypeExpr| match &ty.kind {
        TypeKind::Named(name) => name == owner && params.is_empty(),
        TypeKind::Generic { name, args } => {
            let same = |(arg, param): (&TypeExpr, &&str)| matches!(&arg.kind, TypeKind::Named(n) if n == param);
            name.name == owner && args.len() == params.len() && args.iter().zip(params).all(same)
        }
        _ => false,
    };
    let shared = |ty: &TypeExpr| matches!(&ty.kind, TypeKind::Ref { mutable: false, inner } if is_owner(inner));
    let gives_bool = f.return_type.as_ref().is_some_and(|ty| matches!(&ty.kind, TypeKind::Named(n) if n == "bool"));
    f.has_self
        && f.params.len() == 2
        && matches!(f.params[0].ty.kind, TypeKind::Ref { mutable: false, .. })
        && shared(&f.params[1].ty)
        && gives_bool
        && f.error_type.is_none()
        && f.type_params.is_empty()
        && !f.is_auto
}

/// The error for a second declaration with the same name.
fn duplicate(message: String, span: Span, first: Span) -> Diagnostic {
    Diagnostic::error(message, span).with_code("duplicate-declaration").with_label(first, "first defined here")
}

/// The error for a type that doesn't fit on the stack. Its size is None if that is too large to count.
fn too_large(kind: &str, name: &str, size: Option<usize>, span: Span) -> Option<Diagnostic> {
    let message = match size {
        None => format!("{kind} `{name}` exceeds the maximum stack size"),
        Some(bytes) if bytes > MAX_ARRAY_BYTES => {
            format!("{kind} `{name}` is too large for the stack ({bytes} bytes, limit is {MAX_ARRAY_BYTES})")
        }
        Some(_) => return None,
    };
    Some(Diagnostic::error(message, span).with_code("type-size"))
}

pub(super) fn check_array_size_limits(
    registry: &TypeRegistry,
    ty: &Type,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match ty {
        Type::Array(inner, len) => {
            if *len > 0 {
                let size = registry.estimated_type_size(ty);
                if let Some(found) = too_large("fixed array", &ty.to_string(), size, span) {
                    diagnostics.push(found.with_help(format!("use a dynamic list `[{inner}]` instead")));
                    return;
                }
            }
            check_array_size_limits(registry, inner, span, diagnostics);
        }
        Type::List(inner) | Type::Optional(inner) | Type::Ref { inner, .. } => {
            check_array_size_limits(registry, inner, span, diagnostics);
        }
        Type::Map(k, v) => {
            check_array_size_limits(registry, k, span, diagnostics);
            check_array_size_limits(registry, v, span, diagnostics);
        }
        Type::Fallible { ok, err } => {
            check_array_size_limits(registry, ok, span, diagnostics);
            check_array_size_limits(registry, err, span, diagnostics);
        }
        Type::Fn(f) => {
            for ty in f.types() {
                check_array_size_limits(registry, ty, span, diagnostics);
            }
        }
        _ => {}
    }
}

fn unknown_type(registry: &TypeRegistry, name: &str, span: Span) -> Diagnostic {
    if let Some(def) = registry.traits.get(name) {
        return Diagnostic::error(format!("`{name}` is a trait, not a type"), span)
            .with_code("unknown-type")
            .with_label(def.span, "defined here");
    }
    if short(name) == SELF {
        return traits::no_self_here(span);
    }
    let found = Diagnostic::error(format!("cannot find type `{name}`"), span).with_code("unknown-type");
    if matches!(short(name), "number" | "Number") {
        return found.with_help("a whole number has the type `int`, and a number with a point has the type `float`");
    }
    if let Some(here) = slips::type_name(short(name)) {
        return found.with_help(format!("this type is called `{here}`")).with_change(span, here);
    }
    let built_in = BUILTIN_TYPES.iter().map(|name| (*name, Span::default()));
    let declared = registry.type_places.iter().map(|(name, span)| (name.as_str(), *span));
    or_in_docs(or_similar(found, name, built_in.chain(in_module_of(name, declared)), "defined here"), name)
}

/// Works out a type. With `is_result`, it is what a function or a task gives, so it can also be `void` or say how
/// it fails.
pub(super) fn resolve_type_with_registry(
    registry: &TypeRegistry,
    te: &TypeExpr,
    is_result: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> Type {
    match &te.kind {
        TypeKind::Named(name) => {
            if let Some(it) = IntType::from_name(name) {
                Type::Int(it)
            } else if let Some(ft) = FloatType::from_name(name) {
                Type::Float(ft)
            } else if name == "char" {
                Type::Char
            } else if name == "bool" {
                Type::Bool
            } else if name == "str" {
                Type::Str
            } else if name == "void" {
                if is_result {
                    Type::Void
                } else {
                    diagnostics.push(Diagnostic::error(nothing::VOID_AS_VALUE, te.span));
                    Type::Error
                }
            } else if name == REPORTED {
                Type::Error
            } else if registry.is_only_in_c(name) {
                diagnostics.push(c_types::struct_without_pointer(name, te.span));
                Type::Error
            } else if registry.structs.contains_key(name) {
                Type::Struct(name.clone())
            } else if registry.enums.contains_key(name) {
                Type::Enum(name.clone())
            } else if let Some(params) = registry.generic_types.get(name) {
                let blanks = vec!["..."; params.len()].join(", ");
                let message = format!("`{name}` is generic and requires type arguments");
                let found = Diagnostic::error(message, te.span)
                    .with_code("needs-type-arguments")
                    .with_help(format!("specify them in brackets: `{name}[{blanks}]`"));
                diagnostics.push(found);
                Type::Error
            } else {
                diagnostics.push(unknown_type(registry, name, te.span));
                Type::Error
            }
        }
        TypeKind::Generic { name, args } => {
            let args: Vec<Type> = args
                .iter()
                .map(|a| resolve_type_with_registry(registry, a, name.name == TASK, diagnostics))
                .collect();
            if name.name == REPORTED {
                return Type::Error;
            }
            let problem = match registry.generic_types.get(&name.name) {
                Some(params) => wrong_count(&name.name, params.len(), args.len())
                    .map(|problem| Diagnostic::error(problem, te.span).with_code("type-argument-count")),
                None if registry.is_type_name(&name.name) || is_builtin_type(&name.name) => {
                    Some(Diagnostic::error(not_generic(&name.name), te.span).with_code("not-generic"))
                }
                None => Some(unknown_type(registry, &name.name, te.span)),
            };
            if let Some(problem) = problem {
                diagnostics.push(problem);
                return Type::Error;
            }
            // Missing only if one of the types has a mistake, or if this version was refused.
            let full = version_name(&name.name, &args);
            if registry.structs.contains_key(&full) {
                Type::Struct(full)
            } else if registry.enums.contains_key(&full) {
                Type::Enum(full)
            } else {
                Type::Error
            }
        }
        TypeKind::Fails { ok, err } if is_result => Type::Fallible {
            ok: Box::new(resolve_type_with_registry(registry, ok, true, diagnostics)),
            err: Box::new(resolve_type_with_registry(registry, err, false, diagnostics)),
        },
        TypeKind::Fails { .. } => {
            let found = Diagnostic::error(format!("`{}` is not a type of its own", fmt_type(te)), te.span)
                .with_code("fails-in-type")
                .with_help("only a task can have it, as in `sync.Task[int fails str]`");
            diagnostics.push(found);
            Type::Error
        }
        TypeKind::Qualified { module, .. } => {
            let message = format!("cannot find import `{}` in this file", module.name);
            diagnostics.push(Diagnostic::error(message, module.span).with_code("unknown-import"));
            Type::Error
        }
        TypeKind::CPart { part, .. } => {
            let data = Type::CPtr { mutable: true, inner: Box::new(Type::Int(IntType::U8)) };
            if part.name == "free" {
                Type::Fn(Box::new(FnType { is_closure: false, ..FnType::of_closure(vec![data], Type::Void) }))
            } else {
                data
            }
        }
        TypeKind::List(inner) => Type::List(Box::new(resolve_type_with_registry(
            registry,
            inner,
            false,
            diagnostics,
        ))),
        TypeKind::Array { elem, len } => {
            let elem = resolve_type_with_registry(registry, elem, false, diagnostics);
            // A length with a mistake was reported.
            len.get().map_or(Type::Error, |len| Type::Array(Box::new(elem), len))
        }
        TypeKind::Map(k, v) => {
            let kt = resolve_type_with_registry(registry, k, false, diagnostics);
            let at = diagnostics.len();
            let vt = resolve_type_with_registry(registry, v, false, diagnostics);
            // The fields of a struct may not be known yet. `check_map_keys` looks at those.
            if !kt.is_made_of_keys() && registry.no_key(&kt).is_some() {
                diagnostics.insert(at, wrong_map_key(registry, &kt, value_to_show(&vt, Some(v.span)), k.span));
            }
            Type::Map(Box::new(kt), Box::new(vt))
        }
        TypeKind::Ref { mutable, inner } => {
            let resolved = resolve_type_with_registry(registry, inner, false, diagnostics);
            Type::make_ref(*mutable, resolved)
        }
        TypeKind::CPtr { mutable, inner } => {
            let behind = match &inner.kind {
                TypeKind::Named(name) if registry.is_only_in_c(name) => Type::Struct(name.clone()),
                _ => resolve_type_with_registry(registry, inner, true, diagnostics),
            };
            c_types::pointer_type(registry, *mutable, behind, inner.span, diagnostics)
        }
        TypeKind::Optional(inner) => Type::Optional(Box::new(resolve_type_with_registry(
            registry,
            inner,
            false,
            diagnostics,
        ))),
        TypeKind::Fn(f) => {
            let mut part = |ty: &TypeExpr, is_result| resolve_type_with_registry(registry, ty, is_result, diagnostics);
            let params = f.params.iter().map(|p| part(&p.ty, false)).collect();
            let return_type = f.return_type.as_ref().map_or(Type::Void, |ty| part(ty, true));
            let error_type = f.error_type.as_ref().map(|ty| part(ty, false));
            Type::Fn(Box::new(FnType::from_written(f, params, return_type, error_type)))
        }
    }
}
