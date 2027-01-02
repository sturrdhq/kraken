//! Generic structs, enums and functions.
//!
//! Every version that a program uses, such as `Stack[int]` or `first[str]`, is written out as an
//! ordinary declaration and checked like one. The checker works out the missing types of a call and
//! puts the full names back into the code, so the later stages never see anything generic.
//!
//! A generic function is also checked once by itself, with a stand-in for each type parameter. That
//! finds mistakes in code that nobody uses yet, and a missing `from` before a caller runs into it.

use super::closure_return::CLOSURE_RETURN;
use super::*;
use super::calls::results;
use super::chains::{Chains, ListCall, Places, name_the_chains};
use super::defaults::{self, Copies, Defaults, LeftOut, PutIn};
use super::json::{self, Made, PrivateInJson, Way};
use super::library::{InVersion, number};
use super::limits::EarlyDefault;
use super::nothing::{self, Nothing};
use super::own_names::{KnownVersion, OwnName};
use super::quoted::Late;
use super::short_json::{self, Part, ShortJson, calculates_with_number};
use super::stmts::is_assignable;
use super::numbers::{becomes_number, number_behind, with_stars};
use super::taken::TakenAlong;
use super::traits::type_named;
use super::written::Edits;
use crate::names::{IN_MODULE, is_std, main_number, name_in_trait, owner_of_impl, without_modules};
use crate::token::IntSuffix;
use crate::types::{ConstArm, ImplDef, NOTHING, RECEIVER, TASK, TEXT_OF, version_name};
use std::collections::BTreeSet;

/// How deep the types of one version can nest, and how long its name can get. Generics that would expand
/// forever always get this far, because there are only so many types up to a certain depth.
const MAX_NESTING: usize = 48;
const MAX_NAME: usize = 2000;
/// How many versions of types can be inside each other, each as a field of the one before. The compiler
/// goes as deep, and its stack has room for more than twice as many.
const MAX_INSIDE: usize = 3000;
/// Versions with deeper types than this are checked before all others. So a program that needs endless
/// versions gets to the limit soon, and not after all the versions with fewer levels, which can be
/// millions. For a program that has an end, only the order changes.
const DEEP: usize = 4;
/// How much code all versions of a program can be together, in bytes. This is only for a program that
/// has an end, but far too many versions. One with 300 types, each of them in two collections and sorted,
/// gets to 15 MB.
pub(super) const MAX_WRITTEN: usize = 200_000_000;
/// Where the places in code start that the compiler makes. No program is that long.
const MADE_CODE: usize = 1 << 40;
/// What a version needs besides its code, for its signature and its places in the lists.
const VERSION_SIZE: usize = 500;
/// What `sync.catch_panic` is for a function without a result.
pub(super) const CATCH_PANIC_ONLY: &str = "std/sync::catch_panic_only";

pub(super) const WAIT_EACH: &str = "std/sync::wait_each";
/// The methods that always call the function that they get, once, as their last argument.
pub(super) const RUNS_ONCE: [&str; 4] = [
    "std/sync::Mutex.update",
    "std/sync::Mutex.update_with",
    "std/sync::Mutex.with_lock",
    "std/sync::Mutex.with_lock_with",
];

/// `sync.spawn` and `sync.spawn_os`, whose type parameter is all that a function gives.
pub(super) fn starts_task(template: &str) -> bool {
    matches!(template, "std/sync::spawn" | "std/sync::spawn_os")
}

/// The generic declarations of a program.
#[derive(Default, Clone)]
pub(super) struct Templates<'p> {
    pub(super) types: HashMap<String, &'p Item>,
    /// By name, or `Stack.push` for a method.
    pub(super) functions: HashMap<String, Template<'p>>,
}

#[derive(Clone, Copy)]
pub(super) struct Template<'p> {
    pub(super) decl: &'p FnDecl,
    /// The type parameters of the struct or enum that a method belongs to.
    pub(super) owner_params: &'p [Ident],
    pub(super) origin: TemplateOrigin,
}

/// Where a generic function comes from. In the ones from a trait, `Self` is a type parameter too.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum TemplateOrigin {
    /// It is written like this in the program.
    Declared,
    /// A function with a body in a trait. This one is only checked by itself.
    Trait,
    /// The same function, or one without a body for a stand-in, as a method of a type with the trait.
    OfType,
}

/// The place in ordinary code that needs a version of something generic.
#[derive(Debug, Clone, Copy)]
pub(super) struct Origin {
    pub(super) span: Span,
    /// What is written next to it.
    pub(super) label: &'static str,
}

impl Origin {
    pub(super) fn call(span: Span) -> Self {
        Self { span, label: "called here" }
    }

    /// A type, or a function that is used as a value.
    pub(super) fn mention(span: Span) -> Self {
        Self { span, label: "used here" }
    }
}

/// Something generic that a function uses, and that has to be written out first.
#[derive(Debug, Clone)]
pub(super) enum Need {
    Type {
        template: String,
        args: Vec<Type>,
        span: Span,
    },
    Function {
        template: String,
        /// The struct or enum a method is called on: `Stack[i64]`.
        owner: Option<String>,
        args: Vec<Type>,
        origin: Origin,
    },
}

/// One version of a generic function whose body still has to be checked.
pub(super) struct Version {
    pub(super) decl: FnDecl,
    pub(super) env: HashMap<String, Type>,
    pub(super) origin: Origin,
    /// Mistakes in its signature. They only matter once something really calls this version.
    pub(super) found: Vec<InVersion>,
}

/// What kind of function body is being checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BodyKind {
    Ordinary,
    /// One version of a generic function.
    Version,
    /// A generic function by itself, with stand-ins for its type parameters.
    Alone,
}

/// What a name in front of a `.` or a `(` stands for.
pub(super) enum Named {
    /// An ordinary type, or one version of a generic one.
    Type(String),
    /// A generic type without its types: `Stack.new()`.
    Generic(String),
    /// A version that isn't written out yet, or a mistake that was already reported.
    NotReady,
}

/// What the checker found out about the names in one function body.
#[derive(Default)]
pub(super) struct Findings {
    /// The full name for the name at each of these places: `first` becomes `first[i64]`.
    pub(super) names: HashMap<Span, String>,
    /// Brackets that hold types, not an index.
    pub(super) type_args: HashSet<Span>,
    /// The types in them.
    pub(super) types_in_brackets: Vec<Type>,
    /// The generic functions being called, by where their names are written.
    pub(super) calls: HashMap<Span, String>,
    /// The versions of a generic `equals` that an `==` uses.
    pub(super) by_itself: BTreeSet<String>,
    /// Where the name of each function is that this one can call, for `ProgramChecker::waiting_for_a_call`.
    pub(super) reached: Vec<Span>,
    /// The loops over a type with its own `next`, by where the iterator is written. Nothing inside
    /// them has been checked: see `OwnLoops`.
    pub(super) own_loops: HashMap<Span, Hold>,
    /// The calls of `filter`, `map` and the others like them, and the `for` loops over what they give. See `chains`.
    pub(super) list_calls: HashMap<Span, ListCall>,
    pub(super) chain_loops: HashMap<Span, bool>,
    /// Loops, `when` bindings and `else` whose item doesn't depend on a type parameter.
    pub(super) settled_sites: HashSet<Span>,
    /// The ones whose item does, so it comes as a pointer.
    pub(super) open_sites: HashSet<Span>,
    /// The type of every `if`, `when` and `? :` that gives a value, and of every function value that is
    /// called.
    pub(super) expr_types: HashMap<Span, Type>,
    /// Every `word.copy()` that gives a `str` although `word` is a pointer to a `&str` or a `&mut str`, because a `str` is
    /// needed there.
    pub(super) text_copies: HashSet<Span>,
    /// The pointers that are read because a number is needed there, and how many `*` that takes. See `numbers`.
    pub(super) stars: HashMap<Span, usize>,
    /// Every `word.copy()` as a key for `get_or_insert`, and whether the map can make it itself, only if the key is new.
    pub(super) late_copies: HashMap<Span, Late>,
    /// Every `str` that is given away as the key in `m.get_or_insert(name, 0)`, and how to write `name.copy()` instead.
    pub(super) given_keys: HashMap<Span, Edits>,
    /// Every `p.a` that moves the field out of `p`.
    pub(super) moved_fields: HashSet<Span>,
    /// Every place that takes a variable or a field of one away. What is only tried out can be in here too.
    pub(super) gone: Vec<Span>,
    /// The same for every call that gives something with a `close` of its own.
    pub(super) closing: Vec<Span>,
    /// The trait that each call of a function means because of a limit, by where its name is written.
    pub(super) by_limit: HashMap<Span, (String, String)>,
    /// The calls of a function that a type parameter has because of a limit, if the `from` of the trait says that the
    /// result points into something, and the variables that it points into.
    pub(super) lent_by_limits: HashSet<Span>,
    /// The functions that a limited type is given to without a call: a `close`, and the ones of an `impl` that another
    /// limit asks for. Each has the first place that leads to it. If a type has two functions with one name, every
    /// `close` in a version is in here.
    pub(super) without_a_call: HashMap<String, Span>,
    /// The calls of `string` for a type without an `impl Debug`. They become `f"{value}"`.
    pub(super) shown: HashSet<Span>,
    /// The calls of `equals` for a type without one, in a version. They become `==`. With how many pointers are in front
    /// of each of the two values.
    pub(super) compared: HashMap<Span, Vec<usize>>,
    /// The functions that the type has itself, in a version, although an `impl` gives it others with the same names.
    pub(super) own_names: Vec<OwnName>,
    /// JSON for types with private fields, in a version whose own module can't see them.
    pub(super) private_in_json: Vec<PrivateInJson>,
    /// What moves into each closure that owns what it uses, by where the closure is.
    pub(super) taken: HashMap<Span, TakenAlong>,
    /// The types of the closures that are kept and have variables of their own.
    pub(super) counted: Vec<Type>,
    /// The arms of each `when` with a constant of C.
    pub(super) c_arms: Vec<Vec<ConstArm>>,
    pub(super) union_changes: Vec<UnionChange>,
    /// See `TypeRegistry::open_errors`.
    pub(super) open_errors: HashSet<Span>,
    /// What a version does with nothing.
    pub(super) nothing: Nothing,
    /// The calls that leave out something with a default value.
    pub(super) defaults: HashMap<Span, Vec<LeftOut>>,
    /// What stands where a `Json` is needed and becomes one. See `short_json`. If a place is there more than once, the last
    /// one counts. What is only tried out takes its own away again.
    pub(super) json: Vec<(Span, Part)>,
}

// =============================================================================
// Walking over a function body
// =============================================================================

pub(super) trait Rewrite {
    fn type_expr(&mut self, _ty: &mut TypeExpr) {}
    /// Called after everything inside the expression.
    fn expr(&mut self, _expr: &mut Expr) {}
    /// Called after everything inside the statement.
    fn stmt(&mut self, _stmt: &mut Stmt) {}
    /// Called after everything inside the block.
    fn block(&mut self, _stmts: &mut Vec<Stmt>) {}
    /// False if the bodies of loops and closures stay as they are.
    fn goes_into_loops(&self) -> bool {
        true
    }
}

pub(super) fn walk_type(ty: &mut TypeExpr, r: &mut impl Rewrite) {
    match &mut ty.kind {
        TypeKind::Named(_) | TypeKind::CPart { .. } => {}
        TypeKind::Generic { args, .. } => args.iter_mut().for_each(|a| walk_type(a, r)),
        TypeKind::Qualified { item, .. } => {
            if let TypeKind::Generic { args, .. } = &mut item.kind {
                args.iter_mut().for_each(|a| walk_type(a, r));
            }
        }
        TypeKind::List(inner)
        | TypeKind::Array { elem: inner, .. }
        | TypeKind::Ref { inner, .. }
        | TypeKind::CPtr { inner, .. }
        | TypeKind::Optional(inner) => walk_type(inner, r),
        TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => {
            walk_type(k, r);
            walk_type(v, r);
        }
        TypeKind::Fn(f) => f.types_mut().for_each(|t| walk_type(t, r)),
    }
    r.type_expr(ty);
}

pub(super) fn walk_block(block: &mut Block, r: &mut impl Rewrite) {
    for stmt in &mut block.stmts {
        match &mut stmt.kind {
            StmtKind::Let { ty, value, .. } => {
                if let Some(ty) = ty {
                    walk_type(ty, r);
                }
                walk_expr(value, r);
            }
            StmtKind::Assign { target, value, .. } => {
                walk_expr(target, r);
                walk_expr(value, r);
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
                walk_expr(e, r);
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                walk_expr(cond, r);
                if r.goes_into_loops() {
                    walk_block(body, r);
                }
            }
            StmtKind::For { iter, body, .. } => {
                walk_expr(iter, r);
                if r.goes_into_loops() {
                    walk_block(body, r);
                }
            }
        }
        r.stmt(stmt);
    }
    r.block(&mut block.stmts);
}

pub(super) fn walk_expr(expr: &mut Expr, r: &mut impl Rewrite) {
    match &mut expr.kind {
        ExprKind::Literal(_) | ExprKind::Ident(_) => {}
        ExprKind::Format(parts) => {
            for part in parts {
                if let FormatPart::Value { expr: e, .. } = part {
                    walk_expr(e, r);
                }
            }
        }
        ExprKind::List(items) => items.iter_mut().for_each(|e| walk_expr(e, r)),
        ExprKind::ArrayRepeat { value: e, .. }
        | ExprKind::Unary { expr: e, .. }
        | ExprKind::Field { object: e, .. }
        | ExprKind::Try(e) => walk_expr(e, r),
        ExprKind::Map(entries) => {
            for (k, v) in entries {
                walk_expr(k, r);
                walk_expr(v, r);
            }
        }
        ExprKind::Binary {
            left: a, right: b, ..
        }
        | ExprKind::Index { object: a, index: b }
        | ExprKind::ElseValue { expr: a, fallback: b } => {
            walk_expr(a, r);
            walk_expr(b, r);
        }
        ExprKind::Range { start, end, .. } => start.iter_mut().chain(end).for_each(|e| walk_expr(e, r)),
        ExprKind::TypeArgs { object, args } => {
            walk_expr(object, r);
            args.iter_mut().for_each(|a| walk_type(a, r));
        }
        ExprKind::Cast { expr: e, ty } => {
            walk_expr(e, r);
            walk_type(ty, r);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            walk_expr(cond, r);
            walk_expr(then_expr, r);
            walk_expr(else_expr, r);
        }
        ExprKind::Let { ty, value, .. } => {
            if let Some(ty) = ty {
                walk_type(ty, r);
            }
            walk_expr(value, r);
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            walk_expr(cond, r);
            walk_block(then_branch, r);
            match else_branch.as_deref_mut() {
                Some(ElseBranch::If(e)) => walk_expr(e, r),
                Some(ElseBranch::Block(b) | ElseBranch::Named(_, b)) => walk_block(b, r),
                None => {}
            }
        }
        ExprKind::When { scrutinee, arms } => {
            walk_expr(scrutinee, r);
            arms.iter_mut().for_each(|a| walk_block(&mut a.body, r));
        }
        ExprKind::Call { callee, args } => {
            walk_expr(callee, r);
            args.iter_mut().for_each(|a| walk_expr(&mut a.value, r));
        }
        ExprKind::ElseBlock { expr: e, block, .. } => {
            walk_expr(e, r);
            walk_block(block, r);
        }
        ExprKind::Block(block) => walk_block(block, r),
        ExprKind::Closure(closure) => {
            closure.params.iter_mut().filter_map(|p| p.ty.as_mut()).for_each(|ty| walk_type(ty, r));
            closure.taken.iter_mut().for_each(|taken| walk_expr(&mut taken.place, r));
            if r.goes_into_loops() {
                walk_block(&mut closure.body, r);
            }
        }
    }
    r.expr(expr);
}

/// Writes the actual types in place of the type parameters.
pub(super) struct Substitute<'a>(pub(super) &'a HashMap<String, Type>);

impl Rewrite for Substitute<'_> {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        if let TypeKind::Named(name) = &ty.kind
            && let Some(actual) = self.0.get(name)
        {
            *ty = type_to_expr(actual, ty.span);
        }
        // With `int fails str` for the `R` in `fn() -> R`, that is `fn() -> int fails str`.
        if let TypeKind::Fn(f) = &mut ty.kind {
            split_result(&mut f.return_type, &mut f.error_type);
        }
        if self.0.values().any(|ty| *ty == Type::Void) {
            nothing::leave_out_of_type(ty);
        }
    }
}

/// Makes a result that says how it fails into the two results of a function.
fn split_result(gives: &mut Option<TypeExpr>, fails: &mut Option<TypeExpr>) {
    if let Some(TypeExpr { kind: TypeKind::Fails { ok, err }, .. }) = gives {
        let (ok, err) = ((**ok).clone(), (**err).clone());
        (*gives, *fails) = (Some(ok), Some(err));
    }
}

/// Writes the type of an `impl` in place of each `Self` in it.
struct ReplaceSelf<'a>(&'a TypeExpr);

impl ReplaceSelf<'_> {
    /// `Circle`, `geo.Circle` or `Pair[T]`, as if it was written at `at`.
    fn written_at(&self, at: Span) -> TypeExpr {
        let simple = |ty: &TypeExpr| match &ty.kind {
            TypeKind::Generic { name, args } => {
                let args = args.iter().map(|arg| TypeExpr { kind: arg.kind.clone(), span: at }).collect();
                TypeKind::Generic { name: Ident::new(name.name.clone(), at), args }
            }
            kind => kind.clone(),
        };
        let kind = match &self.0.kind {
            TypeKind::Qualified { module, item } => TypeKind::Qualified {
                module: Ident::new(module.name.clone(), at),
                item: Box::new(TypeExpr { kind: simple(item), span: at }),
            },
            _ => simple(self.0),
        };
        TypeExpr { kind, span: at }
    }
}

impl Rewrite for ReplaceSelf<'_> {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        if matches!(&ty.kind, TypeKind::Named(name) if name == SELF) {
            *ty = self.written_at(ty.span);
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match &mut expr.kind {
            ExprKind::Ident(name) if name == SELF => *expr = type_as_expr(&self.written_at(expr.span)),
            ExprKind::When { arms, .. } => {
                for pattern in arms.iter_mut().flat_map(|arm| std::iter::once(&mut arm.pattern).chain(&mut arm.others))
                {
                    if let Pattern::Variant { qualifier: Some(name), module, .. } = pattern
                        && name.name == SELF
                    {
                        name.name = self.0.item_name().unwrap_or(REPORTED).to_string();
                        if let TypeKind::Qualified { module: of_type, .. } = &self.0.kind {
                            *module = Some(Box::new(Ident::new(of_type.name.clone(), name.span)));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The functions of the library that the compiler can call for `function`, or in place of it, without a word about them in
/// the program.
pub(crate) fn also_calls(function: &str) -> Vec<String> {
    let forms: &[&str] = match function {
        "std/sync::catch_panic" | "std/sync::spawn" | "std/sync::spawn_os" => &["_only"],
        WAIT_EACH => &["_only", "_or_fail", "_only_or_fail"],
        // Without this type, nothing can be a `Json`.
        json::JSON => return short_json::MAKERS.iter().map(|name| format!("std/json::{name}")).collect(),
        _ => &[],
    };
    forms.iter().map(|form| format!("{function}{form}")).chain(json::calls_in_made(function)).collect()
}

/// Gives the functions of the library their full names in the code that the compiler makes.
struct OfLibrary;

impl Rewrite for OfLibrary {
    fn expr(&mut self, expr: &mut Expr) {
        if let ExprKind::Ident(name) = &mut expr.kind
            && let Some(full) = json::of_library(name)
        {
            *name = full;
        }
    }
}

/// How the type of an `impl` is written where a value could stand, such as in `Pair[int](a: 1, b: 2)`.
fn type_as_expr(ty: &TypeExpr) -> Expr {
    let boxed = |kind: ExprKind| Box::new(Expr { kind, span: ty.span });
    let kind = match &ty.kind {
        TypeKind::Named(name) => ExprKind::Ident(name.clone()),
        TypeKind::Generic { name, args } => {
            ExprKind::TypeArgs { object: boxed(ExprKind::Ident(name.name.clone())), args: args.clone() }
        }
        TypeKind::Qualified { module, item } => {
            let field = Ident::new(item.item_name().unwrap_or(REPORTED), item.span);
            let of_module = ExprKind::Field { object: boxed(ExprKind::Ident(module.name.clone())), field };
            match &item.kind {
                TypeKind::Generic { args, .. } => ExprKind::TypeArgs { object: boxed(of_module), args: args.clone() },
                _ => of_module,
            }
        }
        _ => ExprKind::Ident(REPORTED.to_string()),
    };
    Expr { kind, span: ty.span }
}

/// Gives the type parameters of a function other names, and makes it one without any.
pub(super) fn rename_type_params(f: &mut FnDecl, names: &[Ident]) {
    let old = std::mem::take(&mut f.type_params);
    let env = old.into_iter().zip(names).map(|(p, new)| (p.name, Type::Struct(new.name.clone()))).collect();
    let mut r = Substitute(&env);
    let types = f.params.iter_mut().map(|p| &mut p.ty);
    types.chain(&mut f.return_type).chain(&mut f.error_type).for_each(|ty| walk_type(ty, &mut r));
}

/// Writes the type `ty` in place of each `Self` in the functions of an `impl`.
pub(crate) fn replace_self(functions: &mut [FnDecl], ty: &TypeExpr) {
    let mut r = ReplaceSelf(ty);
    for f in functions {
        let types = f.params.iter_mut().map(|p| &mut p.ty).chain(f.type_defaults.iter_mut().map(|(_, ty)| ty));
        types.chain(&mut f.return_type).chain(&mut f.error_type).for_each(|ty| walk_type(ty, &mut r));
        walk_block(&mut f.body, &mut r);
    }
}

/// Collects the types that are written in a body.
#[derive(Default)]
struct WrittenTypes(Vec<TypeExpr>);

impl Rewrite for WrittenTypes {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        if matches!(ty.kind, TypeKind::Generic { .. }) {
            self.0.push(ty.clone());
        }
    }
}

/// Collects the versions of generic types that a program uses, with everything inside them.
struct TypesInUse<'a> {
    registry: &'a TypeRegistry,
    names: BTreeSet<String>,
}

impl TypesInUse<'_> {
    fn add(&mut self, ty: &Type) {
        match ty {
            Type::Struct(name) | Type::Enum(name) => {
                if self.registry.instances.contains_key(name) && self.names.insert(name.clone()) {
                    self.add_fields_of(name);
                }
            }
            Type::List(t) | Type::Array(t, _) | Type::Optional(t) | Type::Range(t) => self.add(t),
            Type::Ref { inner, .. } => self.add(inner),
            Type::Map(a, b) | Type::Fallible { ok: a, err: b } => {
                self.add(a);
                self.add(b);
            }
            Type::Fn(f) => f.types().for_each(|t| self.add(t)),
            _ => {}
        }
    }

    fn add_fields_of(&mut self, name: &str) {
        let registry = self.registry;
        if let Some(def) = registry.structs.get(name) {
            def.fields.iter().for_each(|(_, ty, _)| self.add(ty));
        }
        if let Some(def) = registry.enums.get(name) {
            let fields = def.variants.iter().flat_map(|v| &v.fields);
            fields.for_each(|(_, ty, _)| self.add(ty));
        }
    }
}

impl Rewrite for TypesInUse<'_> {
    fn type_expr(&mut self, ty: &mut TypeExpr) {
        if matches!(ty.kind, TypeKind::Named(_) | TypeKind::Generic { .. }) {
            let ty = resolve_type_with_registry(self.registry, ty, true, &mut Vec::new());
            self.add(&ty);
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        if let ExprKind::Ident(name) = &expr.kind
            && self.registry.instances.contains_key(name)
        {
            self.add(&Type::Struct(name.clone()));
        }
    }
}

/// How a loop holds the iterator that has a `next` of its own, or the receiver of a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    /// `for x in walk`, `for x in &mut walk`: the loop keeps the value that is written there.
    AsWritten,
    /// `for x in r`, where `r` is a `&mut Walk` that can be used again after the loop.
    Through,
    /// `for x in c.receiver.share()`, `for x in work().lines`: the loop keeps the receiver that is written there, and
    /// closes it at the end.
    Receiver,
    /// `for x in c.receiver`: the loop only reads it, and it can be used again after the loop.
    ReceiverAt,
    /// `for x in r`, where `r` is a pointer to a receiver.
    ReceiverThrough,
}

impl Hold {
    fn is_receiver(self) -> bool {
        matches!(self, Hold::Receiver | Hold::ReceiverAt | Hold::ReceiverThrough)
    }
}

/// The variable that holds the iterator. No name in a program can have spaces in it.
pub(super) const ITERATOR: &str = "the iterator of this loop";
/// The variable that holds the receiver of a channel, or a pointer to it.
pub(super) const RECEIVER_HELD: &str = "the receiver of this loop";
/// The variable with the number of the next round.
const COUNT: &str = "the number of the next round";

/// Whether `value` is what a loop over an iterator or a receiver gives to its own variables, and nothing that the
/// program says.
pub(super) fn is_from_iterator(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Ident(name) => [ITERATOR, RECEIVER_HELD, COUNT].contains(&name.as_str()),
        ExprKind::ElseBlock { expr, .. } => is_from_iterator(expr),
        ExprKind::Call { callee, .. } => is_from_iterator(callee),
        ExprKind::Field { object, .. } => is_from_iterator(object),
        _ => false,
    }
}

/// Writes out loops that call `next`, so that every rule for borrows, moves and closing comes from
/// code that could also be written by hand:
/// ```text
/// for x in walk { ... }
/// { let mut it = walk; while true { let x = it.next() else { break }; ... } }
/// ```
/// A loop over the receiver of a channel is the one with `recv`, which only reads the receiver:
/// ```text
/// { let it = &c.receiver; while true { let x = it.recv() else { break }; ... } }
/// ```
/// With `for i, x in walk`, there is `let mut count = 0usize` in front of the loop, and `let i = count; count += 1` after `x`.
struct OwnLoops(HashMap<Span, Hold>);

impl Rewrite for OwnLoops {
    fn stmt(&mut self, stmt: &mut Stmt) {
        let StmtKind::For { iter, .. } = &stmt.kind else {
            return;
        };
        let Some(hold) = self.0.get(&iter.span) else {
            return;
        };
        let StmtKind::For { binding, value, iter, body } = std::mem::replace(&mut stmt.kind, StmtKind::Break) else {
            return;
        };
        let (number, binding) = match value {
            Some(value) => (Some(binding), value),
            None => (None, binding),
        };
        let from = iter.span;
        // Nothing else in the program has this span: `x in walk`.
        let span = binding.span.merge(from);
        let expr = |kind: ExprKind| Expr { kind, span };
        let statement = |kind: StmtKind| Stmt { kind, span };
        let through = |op: UnaryOp, e: Expr| Expr {
            kind: ExprKind::Unary { op, expr: Box::new(e) },
            span: from,
        };
        let held = match hold {
            Hold::AsWritten | Hold::Receiver => iter,
            Hold::Through => through(UnaryOp::RefMut, through(UnaryOp::Deref, iter)),
            Hold::ReceiverAt => through(UnaryOp::Ref, iter),
            Hold::ReceiverThrough => through(UnaryOp::Ref, through(UnaryOp::Deref, iter)),
        };
        let (holder, takes) = if hold.is_receiver() { (RECEIVER_HELD, "recv") } else { (ITERATOR, "next") };
        let next = expr(ExprKind::Call {
            callee: Box::new(expr(ExprKind::Field {
                object: Box::new(expr(ExprKind::Ident(holder.to_string()))),
                field: Ident {
                    name: takes.to_string(),
                    span,
                },
            })),
            args: Vec::new(),
        });
        let item = expr(ExprKind::ElseBlock {
            expr: Box::new(next),
            binding: None,
            block: Block {
                stmts: vec![statement(StmtKind::Break)],
                span,
            },
        });
        let let_ = |mutable: bool, name: Ident, value: Expr| {
            statement(StmtKind::Let {
                mutable,
                name,
                ty: None,
                value,
            })
        };
        let literal = |value: u128, suffix: Option<IntSuffix>| expr(ExprKind::Literal(Literal::Int { value, suffix }));
        let count = || Ident { name: COUNT.to_string(), span };
        let mut stmts = Vec::new();
        let mut round = vec![let_(false, binding, item)];
        if let Some(number) = number {
            stmts.push(let_(true, count(), literal(0, Some(IntSuffix::Usize))));
            round.push(let_(false, number, expr(ExprKind::Ident(COUNT.to_string()))));
            let target = expr(ExprKind::Ident(COUNT.to_string()));
            round.push(statement(StmtKind::Assign { target, op: AssignOp::AddAssign, value: literal(1, None) }));
        }
        round.extend(body.stmts);
        let iterator = Ident {
            name: holder.to_string(),
            span: from,
        };
        stmts.extend([
            let_(!hold.is_receiver(), iterator, held),
            statement(StmtKind::While {
                cond: expr(ExprKind::Literal(Literal::Bool(true))),
                body: Block {
                    stmts: round,
                    span: body.span,
                },
            }),
        ]);
        stmt.kind = StmtKind::Expr {
            expr: Expr {
                kind: ExprKind::Block(Block { stmts, span: stmt.span }),
                span: stmt.span,
            },
            has_semi: true,
        };
    }
}

/// `x` or `i, x`, if `stmt` is what `OwnLoops` has made of `for x in` or `for i, x in` with what is at `over`.
pub(super) fn names_of_loop(stmt: &Stmt, over: Span) -> Option<String> {
    let StmtKind::While { cond, body } = &stmt.kind else { return None };
    if cond.span.end != over.end || cond.span.start >= over.start {
        return None;
    }
    let StmtKind::Let { name: item, .. } = &body.stmts.first()?.kind else { return None };
    let number = body.stmts.get(1).and_then(|stmt| match &stmt.kind {
        StmtKind::Let { name, value, .. } => {
            let is_number = matches!(&value.kind, ExprKind::Ident(of) if of == COUNT);
            is_number.then_some(&name.name)
        }
        _ => None,
    });
    Some(match number {
        Some(number) => format!("{number}, {}", item.name),
        None => item.name.clone(),
    })
}

/// What the program says that a loop goes over, without the pointer that `OwnLoops` puts around it.
pub(super) fn as_written(held: &Expr) -> &Expr {
    match &held.kind {
        ExprKind::Unary { expr, .. } if expr.span == held.span => as_written(expr),
        _ => held,
    }
}

/// Mistakes in a loop that calls `next` or `recv` can be about the variable that `OwnLoops` adds.
fn name_the_iterator(mut d: Diagnostic) -> Diagnostic {
    let calls_next = d.mentions(&format!("`{ITERATOR}`"));
    let labels = d.labels.iter_mut().map(|label| &mut label.message);
    let texts = std::iter::once(&mut d.message).chain(labels).chain(&mut d.notes).chain(&mut d.help);
    // With one loop in another, it can be about both.
    texts.for_each(|text| {
        for name in [ITERATOR, RECEIVER_HELD] {
            *text = text.replace(&format!("`{name}`"), name);
        }
    });
    if d.notes.is_empty() && calls_next {
        d.notes.push(
            "the loop calls `next` for each item. To keep an item longer than one round, `next` has to say with `from` what it borrows"
                .to_string(),
        );
    }
    d
}

/// The type parameters of a struct or enum.
pub(super) fn type_params_of(item: &Item) -> &[Ident] {
    match item {
        Item::Struct(s) => &s.type_params,
        Item::Enum(e) => &e.type_params,
        Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => &[],
    }
}

fn type_name(item: &Item) -> Option<&str> {
    match item {
        Item::Struct(StructDecl { name, .. }) | Item::Enum(EnumDecl { name, .. }) => Some(&name.name),
        Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => None,
    }
}

impl Rewrite for Findings {
    fn expr(&mut self, expr: &mut Expr) {
        let span = expr.span;
        match &mut expr.kind {
            ExprKind::Ident(name) => {
                if let Some(full) = self.names.get(&span) {
                    *name = full.clone();
                }
            }
            ExprKind::Field { field, .. } => {
                if let Some(full) = self.names.get(&field.span) {
                    field.name = full.clone();
                }
            }
            ExprKind::Index { object, .. } | ExprKind::TypeArgs { object, .. }
                if self.type_args.contains(&span) =>
            {
                let object = std::mem::replace(
                    &mut **object,
                    Expr {
                        kind: ExprKind::Literal(Literal::None),
                        span,
                    },
                );
                *expr = object;
            }
            ExprKind::Call { callee, args } if self.shown.contains(&span) => {
                // `value.string()` or `Debug.string(&value)`
                let value = args.pop().map(|arg| arg.value).or_else(|| match &mut callee.kind {
                    ExprKind::Field { object, .. } => {
                        Some(std::mem::replace(&mut **object, Expr { kind: ExprKind::Literal(Literal::None), span }))
                    }
                    _ => None,
                });
                expr.kind =
                    ExprKind::Format(value.into_iter().map(|expr| FormatPart::Value { expr, spec: None }).collect());
            }
            ExprKind::Call { callee, args } if self.compared.contains_key(&span) => {
                // `a.equals(b)` or `Equatable.equals(a, b)`
                let nothing = || Expr { kind: ExprKind::Literal(Literal::None), span };
                let first = match &mut callee.kind {
                    ExprKind::Field { object, .. } if args.len() == 1 => Some(std::mem::replace(&mut **object, nothing())),
                    _ => None,
                };
                let both = first.into_iter().chain(args.drain(..).map(|arg| arg.value));
                let both = both.zip(&self.compared[&span]).map(|(value, pointers)| {
                    (0..*pointers).fold(Box::new(value), |expr, n| {
                        let span = expr.span.shown().hidden(n + 1);
                        Box::new(Expr { kind: ExprKind::Unary { op: UnaryOp::Deref, expr }, span })
                    })
                });
                if let Ok([left, right]) = <[Box<Expr>; 2]>::try_from(both.collect::<Vec<_>>()) {
                    expr.kind = ExprKind::Binary { left, op: BinaryOp::Eq, right };
                }
            }
            ExprKind::Closure(closure) => {
                if let Some(along) = self.taken.get(&span) {
                    walk_block(&mut closure.body, &mut NamesInside(&along.names));
                    closure.taken.clone_from(&along.taken);
                }
            }
            _ => {}
        }
        if let Some(count) = self.stars.get(&expr.span) {
            let span = expr.span;
            with_stars(expr, *count, span);
        }
    }
}

/// Writes the names that places outside have in the body of a closure that owns them.
struct NamesInside<'a>(&'a HashMap<Span, String>);

impl Rewrite for NamesInside<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        // The `&` that `OwnLoops` adds is written nowhere, so it has the place of what it points to.
        if matches!(&expr.kind, ExprKind::Unary { expr: inner, .. } if inner.span == expr.span) {
            return;
        }
        if let Some(name) = self.0.get(&expr.span) {
            expr.kind = ExprKind::Ident(name.clone());
        }
    }
}

/// The type that a type stands for in the code of one version.
pub(crate) fn type_to_expr(ty: &Type, span: Span) -> TypeExpr {
    let inner = |t: &Type| Box::new(type_to_expr(t, span));
    let kind = match ty {
        Type::List(t) => TypeKind::List(inner(t)),
        Type::Array(t, len) => TypeKind::Array {
            elem: inner(t),
            len: ArrayLen::Number(*len),
        },
        Type::Map(k, v) => TypeKind::Map(inner(k), inner(v)),
        Type::Optional(t) => TypeKind::Optional(inner(t)),
        Type::Ref { mutable, inner: t } => TypeKind::Ref {
            mutable: *mutable,
            inner: inner(t),
        },
        Type::CPtr { mutable, inner: t } => TypeKind::CPtr {
            mutable: *mutable,
            inner: inner(t),
        },
        Type::StrView => TypeKind::Ref {
            mutable: false,
            inner: inner(&Type::Str),
        },
        Type::Fn(f) => TypeKind::Fn(Box::new(fn_type_to_expr(f, span))),
        Type::Fallible { ok, err } => TypeKind::Fails { ok: inner(ok), err: inner(err) },
        other => TypeKind::Named(other.to_string()),
    };
    TypeExpr { kind, span }
}

fn fn_type_to_expr(f: &FnType, span: Span) -> FnTypeExpr {
    let path = |source: &FromSource| FromPath {
        param: Ident::new(FnType::param_name(source.param), span),
        fields: source.fields.iter().map(|field| Ident::new(field, span)).collect(),
        span,
    };
    let of_result = |sources: &Option<Vec<FromSource>>| match sources.as_deref() {
        None => Vec::new(),
        Some([]) => vec![FromPath {
            param: Ident::new(NOTHING, span),
            fields: Vec::new(),
            span,
        }],
        Some(sources) => sources.iter().map(path).collect(),
    };
    let param = |(i, (ty, from)): (usize, (&Type, &Vec<FromSource>))| FnTypeParam {
        name: f.has_from().then(|| Ident::new(FnType::param_name(i), span)),
        ty: type_to_expr(ty, span),
        from: from.iter().map(path).collect(),
        span,
    };
    FnTypeExpr {
        params: f.params.iter().zip(&f.param_from).enumerate().map(param).collect(),
        return_type: (f.return_type != Type::Void).then(|| type_to_expr(&f.return_type, span)),
        return_from: of_result(&f.return_from),
        error_type: f.error_type.as_ref().map(|ty| type_to_expr(ty, span)),
        error_from: of_result(&f.error_from),
        is_closure: f.is_closure,
    }
}

/// The type that a function has as a value, as it is written.
pub(super) fn fn_type_of(decl: &FnDecl) -> TypeExpr {
    let param = |p: &Param| FnTypeParam {
        name: Some(p.name.clone()),
        ty: p.ty.clone(),
        from: p.from.clone(),
        span: p.span,
    };
    TypeExpr {
        kind: TypeKind::Fn(Box::new(FnTypeExpr {
            params: decl.params.iter().map(param).collect(),
            return_type: decl.return_type.clone(),
            return_from: decl.return_from.clone(),
            error_type: decl.error_type.clone(),
            error_from: decl.error_from.clone(),
            is_closure: false,
        })),
        span: decl.span,
    }
}

/// Reads an index as a type, for `Stack[int]` and `Stack[[&str]]`.
fn expr_to_type(expr: &Expr) -> Option<TypeExpr> {
    let inner = |e: &Expr| expr_to_type(e).map(Box::new);
    let generic = |object: &Expr, args: Vec<TypeExpr>| match expr_to_type(object)?.kind {
        TypeKind::Named(name) => Some(TypeKind::Generic {
            name: Ident::new(name, object.span),
            args,
        }),
        TypeKind::Qualified { module, item } => {
            let TypeKind::Named(name) = item.kind else {
                return None;
            };
            Some(TypeKind::Qualified {
                module,
                item: Box::new(TypeExpr {
                    kind: TypeKind::Generic {
                        name: Ident::new(name, item.span),
                        args,
                    },
                    span: item.span.merge(expr.span),
                }),
            })
        }
        _ => None,
    };
    let kind = match &expr.kind {
        ExprKind::Ident(name) => TypeKind::Named(name.clone()),
        ExprKind::List(items) if items.len() == 1 => TypeKind::List(inner(&items[0])?),
        ExprKind::ArrayRepeat { value, len } => TypeKind::Array {
            elem: inner(value)?,
            len: len.clone(),
        },
        ExprKind::Map(entries) if entries.len() == 1 => {
            TypeKind::Map(inner(&entries[0].0)?, inner(&entries[0].1)?)
        }
        ExprKind::Unary {
            op: op @ (UnaryOp::Ref | UnaryOp::RefMut),
            expr: e,
        } => TypeKind::Ref {
            mutable: *op == UnaryOp::RefMut,
            inner: inner(e)?,
        },
        // `*mut T` is in `TypeArgs`, because it can't be a value.
        ExprKind::Unary { op: UnaryOp::Deref, expr: e } => TypeKind::CPtr {
            mutable: false,
            inner: inner(e)?,
        },
        ExprKind::Index { object, index } => generic(object, vec![expr_to_type(index)?])?,
        ExprKind::TypeArgs { object, args } => generic(object, args.clone())?,
        ExprKind::Field { object, field } => {
            let ExprKind::Ident(module) = &object.kind else {
                return None;
            };
            TypeKind::Qualified {
                module: Ident::new(module.clone(), object.span),
                item: Box::new(TypeExpr {
                    kind: TypeKind::Named(field.name.clone()),
                    span: field.span,
                }),
            }
        }
        _ => return None,
    };
    Some(TypeExpr {
        kind,
        span: expr.span,
    })
}

/// Splits `Stack[int]` into `Stack` and the types after it, if the brackets can be read as types.
pub(crate) fn bracket_types(expr: &Expr) -> Option<(&Expr, Vec<TypeExpr>)> {
    match &expr.kind {
        ExprKind::Index { object, index } => Some((object, vec![expr_to_type(index)?])),
        ExprKind::TypeArgs { object, args } => Some((object, args.clone())),
        _ => None,
    }
}

fn cannot_send_c(registry: &TypeRegistry, ty: &Type, span: Span) -> Diagnostic {
    let what = match registry.only_unknown_parts(ty) {
        Some(name) => format!("only C knows all parts of `{}`, and one of them could be a C pointer", without_modules(&name)),
        None => format!("`{ty}` contains a C pointer"),
    };
    Diagnostic::error(format!("cannot send `{ty}` across tasks"), span)
        .with_code("c-pointer-in-task")
        .with_note(format!("{what}, and many C libraries don't work with several tasks at once"))
        .with_help("make the value in the task that uses it")
}

/// The errors for the types whose values can't go to another task.
pub(super) fn wrong_to_send(registry: &TypeRegistry, types: &[Type], span: Span) -> Vec<Diagnostic> {
    let known = types.iter().filter(|ty| !ty.is_error() && !registry.mentions_stand_in(ty));
    known
        .filter_map(|ty| match ty {
            _ if registry.contains_borrow(ty) => Some(cannot_send(ty, span)),
            _ if registry.holds_c_pointer(ty) => Some(cannot_send_c(registry, ty, span)),
            _ => None,
        })
        .collect()
}

fn cannot_send(ty: &Type, span: Span) -> Diagnostic {
    Diagnostic::error(format!("cannot send `{ty}` across tasks"), span)
        .with_code("borrow-in-task")
        .with_note(format!("`{ty}` contains a borrow that may not outlive the task"))
        .with_help("send owned data without borrows instead")
}

pub(super) fn wrong_count(name: &str, want: usize, got: usize) -> Option<String> {
    (want != got).then(|| format!("`{name}` takes {}, found {got}", count(want, "type argument")))
}

pub(super) fn not_generic(name: &str) -> String {
    format!("`{name}` is not generic and takes no type arguments")
}

/// What a call stands before.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    Nothing,
    TryOrElse,
    /// An `else` without a name, after a call that can fail. If the result were an optional too, the `else` could be for
    /// both, so that is always an error.
    OnlyElse,
}

/// The part of `expected` that a result of type `written` fills. A `Box[T]` can go where a
/// `Box[u8]?` is wanted, so the `Box[u8]` is what tells the `T`. A plain `T` can be the whole type.
fn inside_optional<'t>(written: &TypeExpr, mut expected: &'t Type) -> &'t Type {
    if !matches!(written.kind, TypeKind::Named(_) | TypeKind::Optional(_)) {
        while let Type::Optional(inner) = expected {
            expected = inner;
        }
    }
    expected
}

pub(super) fn mentions(ty: &TypeExpr, params: &dyn Fn(&str) -> bool) -> bool {
    match &ty.kind {
        TypeKind::Named(name) => params(name),
        TypeKind::CPart { .. } => false,
        TypeKind::Generic { args, .. } => args.iter().any(|a| mentions(a, params)),
        TypeKind::Qualified { item, .. } => {
            matches!(item.kind, TypeKind::Generic { .. }) && mentions(item, params)
        }
        TypeKind::List(t)
        | TypeKind::Array { elem: t, .. }
        | TypeKind::Ref { inner: t, .. }
        | TypeKind::CPtr { inner: t, .. }
        | TypeKind::Optional(t) => mentions(t, params),
        TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => mentions(k, params) || mentions(v, params),
        TypeKind::Fn(f) => f.types().any(|t| mentions(t, params)),
    }
}

/// True once every part of a type is known. An empty list `[]` isn't.
pub(super) fn is_known(ty: &Type) -> bool {
    match ty {
        Type::Unknown | Type::Error | Type::Never | Type::Void | Type::Range(_) => false,
        Type::List(t) | Type::Array(t, _) | Type::Optional(t) => is_known(t),
        Type::Ref { inner, .. } => match &**inner {
            Type::Fn(f) => f.types().all(|ty| *ty == Type::Void || is_known(ty)),
            _ => is_known(inner),
        },
        Type::Map(k, v) => is_known(k) && is_known(v),
        Type::Fallible { .. } => false,
        // It has no size, so it can only be behind a pointer.
        Type::Fn(f) if f.is_closure => false,
        Type::Fn(f) => {
            let has_result = f.return_type != Type::Void;
            f.params.iter().chain(has_result.then_some(&f.return_type)).chain(&f.error_type).all(is_known)
        }
        _ => true,
    }
}

/// Like `is_known`, for what a function gives: that can also be nothing, or fail.
fn is_known_result(ty: &Type) -> bool {
    match ty {
        Type::Void => true,
        Type::Fallible { ok, err } => is_known_result(ok) && is_known(err),
        ty => is_known(ty),
    }
}

/// Whether an `actual` is copied where `wanted` is needed: a `&str` for a `str`, or a `&int` for an `int`.
fn is_read_as(wanted: &Type, actual: &Type) -> bool {
    becomes_str(wanted, actual) || becomes_number(wanted, actual)
}

/// Literals fit several types, so they only decide a type parameter when nothing else does.
pub(crate) fn fits_several_types(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::None) => true,
        ExprKind::List(items) => items.iter().all(fits_several_types),
        ExprKind::Map(entries) => entries
            .iter()
            .all(|(k, v)| fits_several_types(k) && fits_several_types(v)),
        ExprKind::ArrayRepeat { value, .. } => fits_several_types(value),
        ExprKind::Unary { expr, .. } => fits_several_types(expr),
        ExprKind::Binary { left, right, .. } => fits_several_types(left) && fits_several_types(right),
        ExprKind::Ternary {
            then_expr, else_expr, ..
        } => fits_several_types(then_expr) && fits_several_types(else_expr),
        _ => takes_other_type(expr),
    }
}

// =============================================================================
// Writing out the versions
// =============================================================================

impl<'p> ProgramChecker<'p> {
    pub(super) fn has_generics(&self) -> bool {
        !self.templates.types.is_empty() || !self.templates.functions.is_empty()
    }

    /// True for a function that has type parameters, or belongs to a type that has them.
    pub(super) fn is_generic(&self, f: &FnDecl) -> bool {
        let owner = f.owner.as_ref();
        !f.type_params.is_empty() || owner.is_some_and(|o| self.registry.generic_types.contains_key(o))
    }

    /// Records a generic struct or enum.
    pub(super) fn add_generic_type(&mut self, name: &Ident, params: &[Ident], item: &'p Item) {
        let names = params.iter().map(|p| p.name.clone()).collect();
        self.registry.generic_types.insert(name.name.clone(), names);
        self.templates.types.insert(name.name.clone(), item);
    }

    /// False for a second generic type with the same name, which was already reported.
    pub(super) fn is_template(&mut self, item: &Item) -> bool {
        let (name, params) = match item {
            Item::Struct(s) => (&s.name.name, &s.type_params),
            Item::Enum(e) => (&e.name.name, &e.type_params),
            Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {
                return false;
            }
        };
        let is_it = self
            .templates
            .types
            .get(name)
            .is_some_and(|t| std::ptr::eq(*t, item));
        if is_it {
            self.check_type_params(params, &[]);
        }
        is_it
    }

    /// Reports type parameters that have the name of a type, or of one from the type around them.
    pub(super) fn check_type_params(&mut self, params: &[Ident], outer: &[Ident]) {
        for p in params {
            let name = &p.name;
            if is_builtin_type(name)
                || self.registry.is_type_name(name)
                || self.registry.generic_types.contains_key(name)
            {
                let same = self.registry.type_places.get(name).copied().unwrap_or_default();
                let found = Diagnostic::error(format!("type parameter `{name}` has the same name as a type"), p.span)
                    .with_code("type-parameter-name")
                    .with_label(same, "defined here");
                self.report(found);
            } else if let Some(first) = outer.iter().find(|o| o.name == *name) {
                let message = format!("type parameter `{name}` is already declared on the enclosing type");
                let found = Diagnostic::error(message, p.span)
                    .with_code("type-parameter-twice")
                    .with_label(first.span, "first declared here");
                self.report(found);
            }
        }
    }

    /// Reports a default that uses a type parameter, or a type that doesn't exist or doesn't have a trait that it needs.
    pub(super) fn check_type_defaults(&mut self, f: &FnDecl, outer: &[Ident]) {
        for (i, ty) in &f.type_defaults {
            let is_param = |name: &str| f.type_params.iter().chain(outer).any(|p| p.name == name);
            if mentions(ty, &is_param) {
                let found = Diagnostic::error("a default can't use a type parameter", ty.span)
                    .with_code("type-parameter-default")
                    .with_help("write a type that doesn't depend on the call, such as `int`");
                self.report(found);
            } else {
                let (ty, at) = (self.resolve_value_type(ty), ty.span);
                self.early_defaults.push(EarlyDefault { template: f.key(), param: outer.len() + i, ty, at });
            }
        }
    }

    /// Runs `f` for one version of generic code. The mistakes it finds get a note about the types, and
    /// the place in ordinary code that led here.
    fn as_version<R>(
        &mut self,
        env: &HashMap<String, Type>,
        name: &str,
        origin: Origin,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = self.origin.replace(origin);
        let before = self.diagnostics.len();
        let result = f(self);
        let mut found = self.diagnostics.split_off(before);
        let alone = self.alone;
        // Only the first one of these is shown.
        if !alone && is_std(name) {
            let mut known = HashSet::new();
            found.retain(|d| known.insert(d.message.clone()));
        }
        let function = self.registry.functions.contains_key(name).then(|| number(name));
        let found = found.into_iter().map(|d| if alone { d } else { in_version(d, name, env, origin) });
        self.in_versions.extend(found.map(|found| InVersion { found, function }));
        self.origin = outer;
        result
    }

    /// Writes out every version that a type mentions, so the type can be looked up.
    pub(super) fn write_out_types_in(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            TypeKind::Named(_) | TypeKind::Qualified { .. } | TypeKind::CPart { .. } => {}
            TypeKind::Array { elem, len } => {
                self.write_out_types_in(elem);
                if let ArrayLen::Constant(len) = len {
                    self.work_out_length(len);
                }
            }
            TypeKind::List(t)
            | TypeKind::Ref { inner: t, .. }
            | TypeKind::CPtr { inner: t, .. }
            | TypeKind::Optional(t) => self.write_out_types_in(t),
            TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => {
                self.write_out_types_in(k);
                self.write_out_types_in(v);
            }
            TypeKind::Fn(f) => f.types().for_each(|t| self.write_out_types_in(t)),
            TypeKind::Generic { name, args } => {
                for a in args {
                    self.write_out_types_in(a);
                }
                let count = self.registry.generic_types.get(&name.name).map(Vec::len);
                if count != Some(args.len()) {
                    return;
                }
                let mut ignored = Vec::new();
                let is_result = name.name == TASK;
                let args: Vec<Type> = args
                    .iter()
                    .map(|a| resolve_type_with_registry(&self.registry, a, is_result, &mut ignored))
                    .collect();
                if args.iter().all(if is_result { is_known_result } else { is_known }) {
                    self.check_limits_of_type(&name.name, &args, ty.span);
                    self.write_out_type(&name.name, args, ty.span);
                }
            }
        }
    }

    /// True if there is room for one more version, with `code` bytes of code. Reports generics that would
    /// expand forever.
    fn has_room(&mut self, name: &str, template: &str, args: &[Type], span: Span, code: usize) -> bool {
        if self.registry.refused.contains(name) {
            return false;
        }
        if self.over_limit.is_none() {
            *self.versions.entry(template.to_string()).or_default() += 1;
            // Every expression keeps its type, so code with long types takes more memory.
            self.written += VERSION_SIZE + name.len() + code * (1 + name.len() / 50);
            let deepest = args.iter().map(|a| self.registry.nesting(a)).max().unwrap_or(0);
            let found = if deepest > MAX_NESTING || name.len() > MAX_NAME {
                Diagnostic::error(format!("`{template}` requires infinitely many generic versions"), span)
                    .with_code("endless-versions")
                    .with_note("each version instantiates another with a deeper type")
            } else if self.types_inside > MAX_INSIDE {
                // There may be an end to it, so this can't say "infinitely many".
                Diagnostic::error("the program has too many generic types inside each other", span)
                    .with_code("endless-versions")
                    .with_note(format!("the fields of one need the next one, more than {MAX_INSIDE} times in a row"))
            } else if self.written > MAX_WRITTEN {
                self.too_many_versions(span)
            } else {
                return true;
            };
            let mut all = self.diagnostics.clone();
            self.add_version_mistakes(&mut all, self.in_versions.clone(), self.calls.clone());
            all.push(match self.origin {
                Some(origin) if !self.alone => found.with_label(origin.span, origin.label).with_origin(origin.span),
                _ => found,
            });
            self.over_limit = Some(all);
        }
        self.registry.refused.insert(name.to_string());
        false
    }

    fn too_many_versions(&self, span: Span) -> Diagnostic {
        let all: usize = self.versions.values().sum();
        let most = self.versions.iter().max_by_key(|&(name, count)| (count, name));
        let (name, count) = most.expect("there is at least one version");
        Diagnostic::error("the program requires too many generic versions", span)
            .with_code("endless-versions")
            .with_note(format!("there are {all} so far, and {count} of them are for `{name}`"))
            .with_note("this happens when generic code instantiates other generic code with new types each time")
    }

    /// Writes out one version of a generic struct or enum, and everything its fields need.
    pub(super) fn write_out_type(&mut self, template: &str, args: Vec<Type>, span: Span) {
        let name = version_name(template, &args);
        if self.registry.is_type_name(&name) {
            return;
        }
        let Some(item) = self.templates.types.get(template).copied() else {
            return;
        };
        // The methods aren't a part of it. Each has versions of its own.
        let size = |span: Span, methods: &[FnDecl]| {
            let of_methods: usize = methods.iter().map(|m| m.span.end - m.span.start).sum();
            (span.end - span.start).saturating_sub(of_methods)
        };
        let (code, declared) = match item {
            Item::Struct(s) => (size(s.span, &s.methods), s.name.span),
            Item::Enum(e) => (size(e.span, &e.methods), e.name.span),
            Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => return,
        };
        let place = if span == Span::default() { declared } else { span };
        if !self.has_room(&name, template, &args, place, code) {
            return;
        }
        let params = self.registry.generic_types[template].clone();
        let env: HashMap<String, Type> = params.into_iter().zip(args.iter().cloned()).collect();
        let origin = self.origin.unwrap_or(Origin::mention(span));
        self.registry
            .instances
            .insert(name.clone(), (template.to_string(), args));
        let mut r = Substitute(&env);
        let before = self.in_versions.len();
        let around = std::mem::replace(&mut self.current, template.to_string());
        let written = match item {
            Item::Struct(s) => {
                let mut fields = s.fields.clone();
                fields.iter_mut().for_each(|f| walk_type(&mut f.ty, &mut r));
                let def = StructDef {
                    name: name.clone(),
                    fields: Vec::new(),
                    span: s.span,
                };
                self.registry.structs.insert(name.clone(), def);
                let decl = StructDecl {
                    is_pub: s.is_pub,
                    name: Ident::new(name.clone(), s.name.span),
                    type_params: Vec::new(),
                    type_limits: Vec::new(),
                    fields,
                    methods: Vec::new(),
                    c: s.c.clone(),
                    span: s.span,
                };
                self.types_inside += 1;
                self.as_version(&env, &name, origin, |me| me.resolve_fields(&decl));
                self.types_inside -= 1;
                Item::Struct(decl)
            }
            Item::Enum(e) => {
                let mut variants = e.variants.clone();
                for field in variants.iter_mut().flat_map(|v| &mut v.fields) {
                    walk_type(&mut field.ty, &mut r);
                }
                let def = EnumDef {
                    name: name.clone(),
                    variants: Vec::new(),
                    span: e.span,
                };
                self.registry.enums.insert(name.clone(), def);
                let decl = EnumDecl {
                    is_pub: e.is_pub,
                    name: Ident::new(name.clone(), e.name.span),
                    type_params: Vec::new(),
                    type_limits: Vec::new(),
                    variants,
                    methods: Vec::new(),
                    span: e.span,
                };
                self.types_inside += 1;
                self.as_version(&env, &name, origin, |me| me.resolve_variants(&decl));
                self.types_inside -= 1;
                Item::Enum(decl)
            }
            Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => return,
        };
        self.current = around;
        let found = self.in_versions.split_off(before);
        self.in_types.entry(name).or_default().extend(found);
        self.new_types.push((written, env, origin));
    }

    /// Writes out the signature of one version of a generic function. Its body is only checked if
    /// something calls it.
    fn write_out_function(
        &mut self,
        template: &str,
        owner: Option<String>,
        args: Vec<Type>,
        origin: Origin,
        impossible: Impossible,
    ) {
        let Some(t) = self.templates.functions.get(template).copied() else {
            return;
        };
        let owner_args = owner
            .as_ref()
            .and_then(|o| self.registry.instances.get(o))
            .map(|(_, args)| args.clone())
            .unwrap_or_default();
        let names = t.owner_params.iter().chain(&t.decl.type_params);
        let types = owner_args.iter().chain(&args);
        let mut env: HashMap<String, Type> = names.map(|p| p.name.clone()).zip(types.cloned()).collect();
        let mut name = t.decl.name.name.as_str();
        if t.origin == TemplateOrigin::OfType
            && let Some(owner) = &owner
        {
            env.insert(SELF.to_string(), type_named(&self.registry, owner));
            name = template.strip_prefix(self.registry.declared_name(owner)).map_or(name, |name| &name[1..]);
        }

        let mut decl = t.decl.clone();
        decl.type_params = Vec::new();
        decl.type_limits = Vec::new();
        decl.name.name = nothing::name_of_version(name, t.decl, &args, !owner_args.is_empty());
        decl.owner = owner;
        let key = decl.key();
        if self.registry.functions.contains_key(&key) {
            return;
        }
        let all: Vec<Type> = owner_args.into_iter().chain(args).collect();
        let place = if origin.span == Span::default() { decl.name.span } else { origin.span };
        if !self.has_room(&key, template, &all, place, decl.span.end - decl.span.start) {
            return;
        }
        self.registry.written_from.insert(key.clone(), template.to_string());
        if let Some(made) = Made::of(template).filter(|_| !self.alone) {
            self.make_body(made, &all, &mut decl, &mut env);
            self.registry.made.insert(key.clone());
        }
        let mut r = Substitute(&env);
        for p in &mut decl.params {
            walk_type(&mut p.ty, &mut r);
        }
        for ty in decl.return_type.iter_mut().chain(&mut decl.error_type) {
            walk_type(ty, &mut r);
        }
        split_result(&mut decl.return_type, &mut decl.error_type);
        if env.values().any(|ty| *ty == Type::Void) {
            nothing::leave_out_of_function(&mut decl);
        }
        walk_block(&mut decl.body, &mut r);

        let origin = self.origin.unwrap_or(origin);
        let before = self.in_versions.len();
        let around = std::mem::replace(&mut self.current, template.to_string());
        self.as_version(&env, &key, origin, |me| {
            me.record_signature(&decl);
            me.impossible = impossible;
            me.resolve_from_clauses(&decl);
            if let Some(of_self) = env.get(SELF).filter(|_| t.origin != TemplateOrigin::Declared)
                && let Some(mut sig) = me.registry.functions.remove(&key)
            {
                me.settle_self(t.decl, of_self, &mut sig);
                me.registry.functions.insert(key.clone(), sig);
            }
            if me.alone {
                me.check_fn_types_of(&decl);
            }
            me.impossible = Impossible::Refuse;
            me.check_fn_array_sizes(&decl);
        });
        self.current = around;
        let version = Version {
            decl,
            env,
            origin,
            found: self.in_versions.split_off(before),
        };
        self.waiting.insert(key, version);
    }

    /// Writes the body of a function of the library that is different for each type. `args` are what stands for its type
    /// parameters.
    fn make_body(&mut self, made: Made, args: &[Type], decl: &mut FnDecl, env: &mut HashMap<String, Type>) {
        let (ty, variant) = match args {
            [ty, Type::Array(_, number)] => (ty, Some(*number)),
            _ => (&args[0], None),
        };
        self.write_out_json_types(ty, made.way());
        let start = MADE_CODE + self.made_code;
        let Some((mut body, types, values, len)) = json::body(&self.registry, made, ty, variant, &mut decl.params, start) else {
            return;
        };
        self.made_code += len;
        walk_block(&mut body, &mut OfLibrary);
        // After the names of the library: a constant of the program in one of them can have the same name.
        walk_block(&mut body, &mut PutIn::new(&values));
        decl.body = body;
        env.extend(types);
    }

    /// Writes out the types that `encode` gives and `decode` takes. Nothing else may mention them yet.
    fn write_out_json_types(&mut self, ty: &Type, way: Way) {
        let mut before = Vec::new();
        loop {
            let unknown = json::unknown_types(&self.registry, ty, way);
            if unknown == before {
                return;
            }
            unknown.iter().for_each(|ty| self.write_out_types_in(ty));
            before = unknown;
        }
    }

    fn write_out(&mut self, need: Need) {
        match need {
            Need::Type { template, args, span } => self.write_out_type(&template, args, span),
            Need::Function {
                template,
                owner,
                args,
                origin,
            } => self.write_out_function(&template, owner, args, origin, Impossible::LeaveOut),
        }
    }

    /// Checks the types that were just written out as a group, once all of them are known.
    ///
    /// An older type can't mention a newer one, so nothing that was already decided changes.
    pub(super) fn settle_new_types(&mut self) {
        while !self.new_types.is_empty() {
            self.settle_a_group();
        }
    }

    fn check_std_sync_type_send_safety(&mut self, name: &str, origin: Span) {
        let Some((template, args)) = self.registry.instances.get(name).cloned() else {
            return;
        };
        if !matches!(
            template.as_str(),
            "std/sync::Channel"
                | "std/sync::Sender"
                | "std/sync::Receiver"
                | "std/sync::Mutex"
                | "std/sync::Shared"
                | TASK
        ) {
            return;
        }
        // A task only gives a `&str` that is written in the program: a function without parameters has no other one, and
        // what a closure gives is checked where it is.
        let is_fixed_text = |ty: &&Type| template == TASK && **ty == Type::StrView;
        let args: Vec<Type> = args.iter().flat_map(Type::results).filter(|ty| !is_fixed_text(ty)).cloned().collect();
        let found = wrong_to_send(&self.registry, &args, origin);
        found.into_iter().for_each(|d| self.report(d));
    }

    fn settle_a_group(&mut self) {
        let new = std::mem::take(&mut self.new_types).into_iter();
        let (items, new): (Vec<Item>, Vec<_>) = new.map(|(item, env, origin)| (item, (env, origin))).unzip();
        self.registry.analyze_new_types(items.iter().filter_map(type_name).map(str::to_string).collect());
        let before = self.diagnostics.len();
        self.check_recursive_value_types(&items);
        let recursive = self.diagnostics.split_off(before);
        for (item, (env, origin)) in items.iter().zip(&new) {
            let Some(name) = type_name(item) else {
                continue;
            };
            let quoted = format!("`{name}`");
            let mut found: Vec<Diagnostic> = recursive.iter().filter(|d| d.message.contains(&quoted)).cloned().collect();
            self.check_top_level_array_sizes(std::slice::from_ref(item));
            found.extend(self.diagnostics.split_off(before));
            if !self.alone {
                found = found.into_iter().map(|d| in_version(d, name, env, *origin)).collect();
                self.check_std_sync_type_send_safety(name, origin.span);
                found.extend(self.diagnostics.split_off(before).into_iter().map(|d| d.with_origin(origin.span)));
            }
            let found = found.into_iter().map(|found| InVersion { found, function: None });
            self.in_types.entry(name.to_string()).or_default().extend(found);
        }
        // A type that closes itself uses its `close` everywhere, so that one is written out as well.
        for (item, (_, origin)) in items.iter().zip(&new) {
            if let Some(name) = type_name(item)
                && self.registry.closes_itself(name)
            {
                let template = format!("{}.close", self.registry.declared_name(name));
                let impossible = if self.alone { Impossible::RefuseIfCertain } else { Impossible::LeaveOut };
                self.write_out_function(&template, Some(name.to_string()), Vec::new(), *origin, impossible);
            }
        }
        self.written_out.extend(items);
    }

    /// Checks a function body, and writes out whatever generic code it uses. It returns the function
    /// if that changed: with full names in a program that has anything generic, and with a `while`
    /// loop in place of each loop that calls `next`.
    pub(super) fn check_function(&mut self, f: &FnDecl, env: &HashMap<String, Type>) -> Option<FnDecl> {
        let kind = match self.origin {
            _ if self.alone => BodyKind::Alone,
            Some(_) => BodyKind::Version,
            None => BodyKind::Ordinary,
        };
        let mut decl = self.has_new_names().then(|| f.clone());
        if let Some(decl) = &mut decl {
            let mut written = WrittenTypes::default();
            walk_block(&mut decl.body, &mut written);
            let template = self.registry.written_from.get(&f.key()).cloned().unwrap_or_default();
            let around = std::mem::replace(&mut self.current, template);
            for ty in &written.0 {
                self.write_out_types_in(ty);
            }
            self.current = around;
            self.settle_new_types();
        }
        let (mut settled_sites, mut open_sites) = (HashSet::new(), HashSet::new());
        let mut places = Places::new();
        let mut next_copy = defaults::FIRST_PLACE;
        let mut next_json = short_json::FIRST_PLACE;
        loop {
            let mut checker = FnChecker::new(&self.registry, &self.templates, env, kind, f);
            if let Some(within) = &self.within {
                checker.limits = self.registry.limits_in(within);
            }
            checker.two_names = self.two_names && kind == BodyKind::Version && self.registry.limited.is_empty();
            checker.answers = std::mem::take(&mut self.answers).for_types_in(&self.registry);
            checker.check_body(&decl.as_ref().unwrap_or(f).body);
            self.answers = std::mem::take(&mut checker.answers);
            if !checker.findings.defaults.is_empty() || !checker.findings.json.is_empty() {
                let calls = std::mem::take(&mut checker.findings.defaults);
                let parts = std::mem::take(&mut checker.findings.json).into_iter().collect();
                let gone = std::mem::take(&mut checker.findings.gone);
                let closing = std::mem::take(&mut checker.findings.closing);
                let values = std::mem::take(&mut checker.findings.expr_types);
                let mut found = Defaults { calls, values: &self.registry.defaults, next: &mut next_copy };
                let body = &mut decl.get_or_insert_with(|| f.clone()).body;
                walk_block(body, &mut found);
                let places = Copies { next: &mut next_json };
                walk_block(body, &mut ShortJson { parts, places, gone: &gone, closing: &closing, values: &values });
                continue;
            }
            self.without_data = self.without_data.take().or(checker.without_data.take());
            checker.findings.settled_sites.extend(settled_sites.drain());
            checker.findings.open_sites.extend(open_sites.drain());
            let mut found = checker.findings;
            if !found.nothing.is_empty() && !checker.diagnostics.iter().any(nothing::is_about_nothing) {
                walk_block(&mut decl.get_or_insert_with(|| f.clone()).body, &mut found.nothing);
                continue;
            }
            if !found.own_loops.is_empty() || !found.list_calls.is_empty() {
                (settled_sites, open_sites) = (found.settled_sites, found.open_sites);
                let body = &mut decl.get_or_insert_with(|| f.clone()).body;
                walk_block(body, &mut OwnLoops(std::mem::take(&mut found.own_loops)));
                walk_block(body, &mut Chains::new(found.list_calls, found.chain_loops, &mut places));
                continue;
            }
            checker.findings = found;
            if checker.needs.is_empty() || !self.has_new_names() {
                let mut findings = checker.findings;
                let found = checker.diagnostics;
                let found: Vec<Diagnostic> = found.into_iter().map(name_the_iterator).collect();
                let found = match (kind, self.origin) {
                    (BodyKind::Version, Some(origin)) if env.values().any(|ty| *ty == Type::Void) => {
                        let template =
                            self.registry.written_from.get(&f.key()).and_then(|t| self.templates.functions.get(t));
                        nothing::explain(found, template.map_or(f, |t| t.decl), env, origin.span)
                    }
                    _ => found,
                };
                self.diagnostics.extend(name_the_chains(found, &places));
                self.lent_by_limits.extend(findings.lent_by_limits.drain());
                self.registry.open_errors.extend(findings.open_errors.drain());
                let types = std::mem::take(&mut findings.expr_types);
                self.registry.expr_types.insert(f.key(), types);
                self.registry.c_arms.append(&mut findings.c_arms);
                self.registry.union_changes.append(&mut findings.union_changes);
                self.registry.text_copies.insert(f.key(), std::mem::take(&mut findings.text_copies));
                let late = findings.late_copies.iter().filter(|(_, late)| **late != Late::No).map(|(copy, _)| *copy);
                self.registry.late_copies.insert(f.key(), late.collect());
                self.registry.moved_fields.insert(f.key(), std::mem::take(&mut findings.moved_fields));
                if kind != BodyKind::Alone {
                    let counted = findings.counted.iter().filter_map(Type::as_fn).map(FnType::without_from);
                    self.registry.counted.extend(counted);
                }
                if kind != BodyKind::Alone && self.within.is_none() {
                    self.reached.append(&mut findings.reached);
                }
                if self.has_new_names() {
                    decl.iter_mut().for_each(|decl| walk_block(&mut decl.body, &mut findings));
                    self.use_findings(&f.key(), kind, findings);
                } else if !(findings.shown.is_empty()
                    && findings.compared.is_empty()
                    && findings.taken.is_empty()
                    && findings.stars.is_empty())
                {
                    walk_block(&mut decl.get_or_insert_with(|| f.clone()).body, &mut findings);
                }
                return decl;
            }
            let known = |me: &Self| {
                let r = &me.registry;
                r.functions.len() + r.structs.len() + r.enums.len() + r.refused.len()
            };
            let before = known(self);
            for need in checker.needs {
                self.write_out(need);
            }
            assert!(known(self) > before, "nothing was written out for `{}`", f.key());
            self.settle_new_types();
        }
    }

    /// Keeps the functions that changed while they were checked, for the later stages.
    /// This is for a program without anything generic and without an `impl`.
    pub(super) fn finish_loops(&mut self, changed: Vec<FnDecl>) {
        if self.diagnostics.is_empty() {
            self.registry.changed = changed.into_iter().map(|f| (f.key(), f)).collect();
        }
    }

    fn use_findings(&mut self, caller: &str, kind: BodyKind, findings: Findings) {
        if self.alone && !self.registry.limited.is_empty() {
            let without_a_call = findings.without_a_call.iter().map(|(key, span)| (span, key));
            let called = findings.calls.iter().chain(without_a_call);
            self.called = called.map(|(span, key)| (*span, key.clone())).collect();
            self.called.sort_by(|(a, one), (b, other)| (a.start, one).cmp(&(b.start, other)));
        }
        if self.within.is_some() {
            if self.two_names {
                self.meant = findings.by_limit;
            }
            return;
        }
        if self.alone {
            self.settled_sites.extend(findings.settled_sites);
            self.open_sites.extend(findings.open_sites);
            let traits = findings.by_limit.into_iter().map(|(at, (_, of_trait))| (at, of_trait));
            self.registry.by_limit.extend(traits);
            return;
        }
        self.registry.pointer_sites.extend(findings.open_sites);
        self.private_in_json.extend(findings.private_in_json.into_iter().map(|p| (caller.to_string(), p)));
        self.types_in_brackets.extend(findings.types_in_brackets);
        let mut calls: Vec<(Span, String)> = findings.calls.into_iter().collect();
        // A value that becomes a `Json` begins where the call in it begins.
        calls.sort_by_key(|(span, _)| (span.start, span.end));
        match kind {
            BodyKind::Version => {
                let called = calls.iter().map(|(_, key)| key);
                let called = called.chain(&findings.by_itself).chain(findings.without_a_call.keys());
                self.calls.add_inside(caller, called.map(String::as_str));
                self.calls.add_in_generic(caller, &calls);
                self.own_names.extend(findings.own_names.into_iter().map(|used| (caller.to_string(), used)));
            }
            BodyKind::Ordinary | BodyKind::Alone => self.calls.add(caller, &calls),
        }
        for key in calls.into_iter().map(|(_, key)| key).chain(findings.by_itself) {
            if let Some(version) = self.waiting.remove(&key) {
                if version.env.values().any(|ty| self.registry.nesting(ty) > DEEP) {
                    self.used.push_front(version);
                } else {
                    self.used.push_back(version);
                }
            }
        }
    }

    /// Checks every version that is used, and the ones those use in turn. Then puts the whole program
    /// together with full names, for the later stages.
    pub(super) fn finish_generics(&mut self, program: &Program, checked: Vec<FnDecl>) {
        let mut functions = checked;
        let mut ordinary = functions.len();
        let used_types = loop {
            let mut called = Vec::new();
            loop {
                self.check_reached(&mut called);
                let Some(mut v) = self.used.pop_front() else { break };
                if self.over_limit.is_some() {
                    self.used.clear();
                    break;
                }
                self.in_versions.append(&mut v.found);
                let key = v.decl.key();
                if self.is_left_out(&v.decl) {
                    self.registry.missed.get_or_insert(key.clone());
                }
                if self.two_names {
                    let env = v.env.clone();
                    let version = KnownVersion { declared: v.decl.name.span, env, origin: v.origin };
                    self.versions_by_number.insert(number(&key), version);
                }
                let decl = self.as_version(&v.env, &key, v.origin, |me| me.check_function(&v.decl, &v.env));
                functions.extend(decl);
            }
            let before = ordinary;
            ordinary += called.len();
            functions.splice(before..before, called);
            let used_types = self.used_types(program, &mut functions);
            let closing = used_types.iter().filter(|name| self.registry.closes_itself(name));
            let closes: Vec<Version> =
                closing.filter_map(|name| self.waiting.remove(&format!("{name}.close"))).collect();
            // One that is left out belongs to a type that only stands in a type that nobody uses, as its field.
            let (unused, closes): (Vec<_>, Vec<_>) = closes.into_iter().partition(|v| self.is_left_out(&v.decl));
            self.registry.left_out.extend(unused.iter().map(|version| version.decl.key()));
            if closes.is_empty() {
                break used_types;
            }
            self.used.extend(closes);
        };
        self.leave_out_the_rest();
        for name in &used_types {
            self.in_versions
                .extend(self.in_types.remove(name).unwrap_or_default());
        }
        let (mut given, versions) = given_by_traits(program, functions.drain(ordinary..));
        let mut functions: HashMap<String, FnDecl> = functions.into_iter().map(|f| (f.key(), f)).collect();
        let mut found = std::mem::take(&mut self.diagnostics);
        let mut in_versions = std::mem::take(&mut self.in_versions);
        let mut calls = std::mem::take(&mut self.calls);
        found.extend(self.check_private_in_json(program, &mut calls));
        self.check_own_names(&mut found, &mut in_versions, &calls);
        self.add_version_mistakes(&mut found, in_versions, calls);
        self.diagnostics = found;
        if !self.diagnostics.is_empty() || self.over_limit.is_some() {
            return;
        }
        // The later stages go through the groups in the order that this gives them.
        self.registry.analyze_recursive_types();
        let mut items = Vec::new();
        let mut test_idx = 0usize;
        for item in &program.items {
            let mut item = item.clone();
            let methods = match &mut item {
                // The later stages find the functions of an `impl` by their names, like any others.
                Item::Fn(_) | Item::Impl(_) => {
                    let own = item.functions().iter().filter_map(|f| functions.remove(&f.key()));
                    items.extend(own.map(Item::Fn));
                    let of_trait = start_of_given(&item).and_then(|start| given.remove(&start));
                    items.extend(of_trait.into_iter().flatten().map(Item::Fn));
                    continue;
                }
                Item::Const(_) => {
                    items.push(item);
                    continue;
                }
                Item::Test(t) => {
                    let key = TestDecl::fn_key(test_idx);
                    test_idx += 1;
                    if let Some(new) = functions.remove(&key) {
                        t.body = new.body;
                    }
                    items.push(item);
                    continue;
                }
                Item::Struct(s) if s.type_params.is_empty() => &mut s.methods,
                Item::Enum(e) if e.type_params.is_empty() => &mut e.methods,
                _ => continue,
            };
            *methods = methods
                .iter()
                .filter_map(|m| functions.remove(&m.key()))
                .collect();
            items.push(item);
        }
        let written_out = std::mem::take(&mut self.written_out).into_iter();
        items.extend(written_out.filter(|item| type_name(item).is_some_and(|n| used_types.contains(n))));
        items.extend(versions.into_iter().map(Item::Fn));
        self.registry.expanded = Some(Program {
            imports: Vec::new(),
            items,
            lengths: Vec::new(),
            file_starts: Vec::new(),
            renamed: HashSet::new(),
            text_goes_to: Default::default(),
            left_out: None,
        });
    }

    /// The versions of generic types that this body mentions.
    pub(super) fn types_in(&self, body: &mut Block) -> Vec<Type> {
        let mut found = TypesInUse { registry: &self.registry, names: BTreeSet::new() };
        walk_block(body, &mut found);
        found.names.into_iter().map(Type::Struct).collect()
    }

    /// The versions of generic types that the final program mentions, in a fixed order. While it works
    /// out a call, the checker also writes out versions that turn out to be wrong guesses.
    fn used_types(&self, program: &Program, functions: &mut [FnDecl]) -> BTreeSet<String> {
        let mut found = TypesInUse {
            registry: &self.registry,
            names: BTreeSet::new(),
        };
        for f in functions {
            let types = f.params.iter_mut().map(|p| &mut p.ty);
            for ty in types.chain(&mut f.return_type).chain(&mut f.error_type) {
                walk_type(ty, &mut found);
            }
            walk_block(&mut f.body, &mut found);
        }
        self.types_in_brackets.iter().for_each(|ty| found.add(ty));
        for item in &program.items {
            type_name(item).into_iter().for_each(|name| found.add_fields_of(name));
        }
        found.names
    }

    /// Checks each generic declaration by itself, with a stand-in for every type parameter. It does
    /// so twice, and both stand-ins can be copied:
    /// - One holds a borrow, like `&str`. That is the strictest case for `from`.
    /// - One holds nothing, like `int`. No type is easier to move or to borrow, so a mistake with it is
    ///   one for every type.
    ///
    /// Mistakes that depend on the actual type are left for the versions that are used.
    pub(super) fn check_generics_alone(&mut self) {
        let mut with_borrow = self.check_alone(true);
        if self.stopped_with(&mut with_borrow) {
            return;
        }
        self.registry.settled_sites = &with_borrow.settled_sites - &with_borrow.open_sites;
        self.registry.open_errors = std::mem::take(&mut with_borrow.registry.open_errors);
        self.registry.taken_out = with_borrow.registry.taken_out;
        // Calls have to know which `impl`s for generic types have a mistake.
        let is_actual = |name: &String| !with_borrow.registry.stand_ins.contains(name);
        self.registry.impls = with_borrow.registry.impls.into_iter().filter(|(name, _)| is_actual(name)).collect();
        self.two_names = self.has_two_with_one_name();
        let mut plain = self.check_alone(false);
        if self.stopped_with(&mut plain) {
            return;
        }
        self.registry.by_limit = std::mem::take(&mut plain.registry.by_limit);
        self.led_to = std::mem::take(&mut plain.led_to);
        let stand_ins = &plain.registry.stand_ins;
        self.diagnostics.append(&mut with_borrow.in_impls);
        let missing_from = with_borrow.diagnostics.into_iter().filter(lacks_from);
        let certain = plain.diagnostics.into_iter().filter(|d| is_certain(d, stand_ins));
        let mut others: Vec<Diagnostic> =
            with_borrow.by_limits.into_iter().chain(certain).chain(plain.by_limits).collect();
        others.sort_by_key(|d| d.span.start);
        for d in missing_from.chain(others) {
            let is_known = self.diagnostics.iter().any(|known| known.span == d.span && known.message == d.message);
            if d.span != Span::default() && !is_known {
                self.diagnostics.push(d);
            }
        }
    }

    /// True if a check with stand-ins got to a limit. Then only that is reported, because the rest of the
    /// generic code wasn't checked, and what was found before could be a mistake only for the stand-in.
    fn stopped_with(&mut self, alone: &mut Self) -> bool {
        if alone.diagnostics.is_empty() {
            self.without_data = self.without_data.take().or(alone.without_data.take());
        }
        let limit = alone.over_limit.take().and_then(|mut found| found.pop());
        let is_over = limit.is_some();
        if is_over {
            self.over_limit = Some(self.diagnostics.iter().cloned().chain(limit).collect());
        }
        is_over
    }

    fn check_alone(&self, holds_borrow: bool) -> Self {
        let mut alone = ProgramChecker {
            registry: self.registry.clone(),
            templates: self.templates.clone(),
            traits: self.traits.clone(),
            written: self.written,
            left_out: self.left_out,
            alone: true,
            impls_known: true,
            two_names: self.two_names,
            ..ProgramChecker::default()
        };
        let mut types: Vec<(&String, &'p [Ident])> = self
            .templates
            .types
            .iter()
            .map(|(name, item)| (name, type_params_of(item)))
            .collect();
        types.sort_by_key(|(name, _)| *name);
        // What a trait gives to its types is checked once, in the trait.
        let is_written = |(_, t): &(&String, &Template)| t.origin != TemplateOrigin::OfType;
        let mut functions: Vec<(&String, &Template)> = self.templates.functions.iter().filter(is_written).collect();
        functions.sort_by_key(|(_, t)| t.decl.span.start);

        // Type parameters with a name that was refused have no stand-in.
        let known = |p: &Ident| !self.registry.is_type_name(&p.name) && !is_builtin_type(&p.name);
        let all = types.iter().flat_map(|(_, params)| *params);
        let of_impls = traits::owners_of(&functions);
        let all = all.chain(of_impls.iter().flat_map(|(_, params)| *params));
        let of_functions = functions.iter().flat_map(|(_, t)| t.owner_params.iter().chain(&t.decl.type_params));
        for p in all.chain(of_functions) {
            if known(p) {
                alone.registry.add_stand_in(&p.name, holds_borrow);
            }
        }
        alone.registry.analyze_recursive_types();
        let stand_ins = |params: &[Ident]| -> Option<Vec<Type>> {
            let one = |p: &Ident| known(p).then(|| Type::Struct(p.name.clone()));
            params.iter().map(one).collect()
        };

        for (name, params) in types {
            if let Some(args) = stand_ins(params) {
                alone.write_out_type(name, args, Span::default());
            }
        }
        // An `impl` can have other names for the type parameters.
        for (name, params) in &of_impls {
            if let Some(args) = stand_ins(params) {
                alone.write_out_type(name, args, Span::default());
            }
        }
        alone.settle_new_types();
        alone.give_functions_to_stand_ins();
        alone.impossible = Impossible::RefuseIfCertain;
        for item in std::mem::take(&mut alone.written_out) {
            alone.check_fn_types_in(&item);
        }
        for (name, t) in functions {
            let (Some(of_owner), Some(own)) = (stand_ins(t.owner_params), stand_ins(&t.decl.type_params))
            else {
                continue;
            };
            let origin = Origin::mention(Span::default());
            alone.limit_as_in(name);
            let (owner, args) = match (t.origin, name.rsplit_once('.')) {
                (TemplateOrigin::Trait, Some((of_trait, _))) => {
                    (Some(of_trait.to_string()), of_owner.into_iter().chain(own).collect())
                }
                _ => (t.decl.owner.as_ref().map(|o| version_name(o, &of_owner)), own),
            };
            alone.write_out_function(name, owner, args, origin, Impossible::RefuseIfCertain);
        }
        alone.registry.limit(HashSet::new(), HashSet::new());
        alone.settle_new_types();
        let mut own: Vec<Version> = std::mem::take(&mut alone.waiting).into_values().collect();
        own.sort_by_key(|v| v.decl.span.start);
        if holds_borrow {
            for v in &own {
                let key = v.decl.key();
                if let (Some(sig), Some(template)) =
                    (alone.registry.functions.get(&key).cloned(), alone.registry.written_from.get(&key).cloned())
                {
                    alone.registry.find_taken_out(&template, &sig);
                }
            }
            // This needs what was just found. The other check gets the result.
            let before = alone.diagnostics.len();
            alone.check_impls();
            alone.in_impls = alone.diagnostics.split_off(before);
        }
        let mut with_calls = Vec::new();
        // Only a function with limits needs the others again.
        let is_limited = !holds_borrow && !alone.registry.limits.is_empty();
        let mut checked = Vec::new();
        for mut v in own {
            alone.in_versions.append(&mut v.found);
            if alone.is_left_out(&v.decl) {
                continue;
            }
            let before = alone.diagnostics.len();
            let template = alone.registry.written_from.get(&v.decl.key()).cloned().unwrap_or_default();
            alone.limit_as_in(&template);
            alone.check_function(&v.decl, &v.env);
            let found = match holds_borrow {
                true => alone.take_stored_by_limits(before),
                false => {
                    let params = v.env.values().filter_map(TypeRegistry::owner_name).map(str::to_string).collect();
                    alone.take_certain_by_limits(&template, &params, before)
                }
            };
            alone.by_limits.extend(found);
            let called = std::mem::take(&mut alone.called);
            if is_limited {
                with_calls.extend((!called.is_empty()).then_some((template, called)));
                checked.push(v);
            }
        }
        if !with_calls.is_empty() {
            alone.waiting.extend(checked.into_iter().map(|v| (v.decl.key(), v)));
            alone.check_what_is_called(with_calls);
        }
        let in_types = std::mem::take(&mut alone.in_types).into_values().flatten();
        let found = in_types.chain(std::mem::take(&mut alone.in_versions));
        alone.diagnostics.extend(found.map(|v| v.found));
        alone
            .diagnostics
            .sort_by(|a, b| (a.span.start, &a.message).cmp(&(b.span.start, &b.message)));
        alone
    }
}

/// Adds which version of generic code a mistake is in, and the place that needs that version.
fn in_version(d: Diagnostic, name: &str, env: &HashMap<String, Type>, origin: Origin) -> Diagnostic {
    let name = match (name.split_once('['), name.rsplit_once(']')) {
        (Some((start, _)), Some((_, end))) if name.chars().count() > 60 => format!("{start}[...]{end}"),
        _ => name.to_string(),
    };
    d.with_label(origin.span, origin.label)
        .with_note(format!("in `{name}` ({})", types_note(env)))
        .with_origin(origin.span)
}

/// `T` is `i64`, `U` is `str`, `E` is nothing
fn types_note(env: &HashMap<String, Type>) -> String {
    let show = |(param, ty): (&String, &Type)| {
        if *ty == Type::Void {
            return format!("`{param}` is nothing");
        }
        let ty = ty.to_string();
        if ty.chars().count() <= 60 {
            return format!("`{param}` is `{ty}`");
        }
        let start: String = ty.chars().take(40).collect();
        format!("`{param}` is a long type that starts with `{start}`")
    };
    let mut types: Vec<String> = env.iter().map(show).collect();
    types.sort();
    types.join(", ")
}

/// What the names of all functions start with that a trait gives to a type because of this `impl`.
fn start_of_given(item: &Item) -> Option<String> {
    let Item::Impl(i) = item else { return None };
    Some(format!("{}.{}", owner_of_impl(i)?, name_in_trait(i.trait_name()?, "")))
}

/// Takes the functions that a trait gives to a type out of all `versions`. They go next to the `impl`: a large program is
/// compiled in several parts, and a function can only be copied into another one if both are in the same part. The ones
/// of generic types stay where they are.
fn given_by_traits(
    program: &Program,
    versions: impl Iterator<Item = FnDecl>,
) -> (HashMap<String, Vec<FnDecl>>, Vec<FnDecl>) {
    let mut given: HashMap<String, Vec<FnDecl>> =
        program.items.iter().filter_map(start_of_given).map(|start| (start, Vec::new())).collect();
    let mut others = Vec::new();
    for f in versions {
        let key = f.key();
        // `Circle.shapes/Shape@shapes::` of `Circle.shapes/Shape@shapes::twice`
        let start = key.find(IN_MODULE).and_then(|at| key[at..].find("::").map(|len| &key[..at + len + 2]));
        match start.and_then(|start| given.get_mut(start)) {
            Some(all) => all.push(f),
            None => others.push(f),
        }
    }
    (given, others)
}

/// True for the mistakes that only the strictest type shows: a missing `from`.
fn lacks_from(d: &Diagnostic) -> bool {
    matches!(d.code, Some("missing-param-from" | "missing-result-from"))
}

/// The codes of the mistakes with the plain stand-in that are wrong whatever the types are.
///
/// Whether an operation or a member exists often depends on the actual type. What can be moved and
/// borrowed doesn't, because the stand-in allows more than any other type.
const CERTAIN: &[&str] = &[
    "ambiguous-method",
    "argument-count",
    "argument-form",
    "block-borrows-local",
    "borrow-conflict",
    "cannot-construct",
    "closing-order",
    CLOSURE_RETURN,
    "duplicate",
    "endless-equals",
    "endless-versions",
    "fail-borrows-local",
    "from-cannot-hold",
    "from-not-mutable",
    "from-own-borrow",
    "from-twice",
    "from-unknown-parameter",
    "iterate-over-pointer",
    "lacks-trait",
    "loop-item-change",
    "loop-names",
    "loop-too-complex",
    "missing-field",
    "missing-param-from",
    "missing-result-from",
    "missing-return",
    "missing-return-value",
    "missing-variants",
    "move-out-of-container",
    "move-through-pointer",
    "move-while-closing",
    "needs-type-arguments",
    "next-needs-mut",
    "next-signature",
    "not-generic",
    "not-mutable",
    "out-of-range",
    "points-into-moved",
    "private-field-in-constructor",
    "private-field",
    "private-method",
    "read-only-borrow",
    "receiver-borrow",
    "recursive-type",
    "return-local-borrow",
    "self-borrow",
    "short-lived-store",
    "take-from-fixed",
    "trait-not-imported",
    "try-borrows-local",
    "type-argument-count",
    "unknown-function",
    "unknown-type",
    "unknown-variable",
    "use-after-conditional-move",
    "use-after-move",
];

/// The same, but only if the diagnostic doesn't mention a type parameter.
const CERTAIN_WITHOUT_TYPE_PARAMETERS: &[&str] = &[
    "branch-types",
    "cannot-apply",
    "cannot-cast",
    "cannot-compare",
    "cannot-format",
    "cannot-index",
    "cannot-iterate",
    "condition-type",
    "field-count",
    "map-key-type",
    "missing-cases",
    "operand-type",
    "outside-loop",
    "pattern-type",
    "return-in-void",
    "type-mismatch",
    "type-parameter-name",
    "type-size",
    "unhandled-error",
    "variant-arguments",
    "wrong-else",
    "wrong-fail",
    "wrong-try",
];

/// True for a mistake with the plain stand-in that is one for every type.
pub(super) fn is_certain(d: &Diagnostic, stand_ins: &HashSet<String>) -> bool {
    let Some(code) = d.code.filter(|_| !d.mentions("`<error>`")) else {
        return false;
    };
    // `T` might have the field or method, but `Stack[T]` and `[T]` never will.
    let bare = |ty: &str| {
        let pointers = ["&", "mut ", "(", ")", "?"];
        let mut ty = ty.to_string();
        pointers.iter().for_each(|p| ty = ty.replace(p, ""));
        ty
    };
    match code {
        "no-such-member" | "no-next" => d.message.split('`').nth(1).is_some_and(|ty| !stand_ins.contains(&bare(ty))),
        _ if CERTAIN.contains(&code) => true,
        _ => CERTAIN_WITHOUT_TYPE_PARAMETERS.contains(&code) && !is_about(d, stand_ins),
    }
}

/// Fills in the results of the function type `wanted` that aren't known, with the ones that a closure has.
fn fill_in_results(wanted: &mut Type, given: &Type) {
    match (wanted, given) {
        (Type::Ref { inner: wanted, .. }, Type::Ref { inner: given, .. }) => fill_in_results(wanted, given),
        (Type::Fn(wanted), Type::Fn(given)) => {
            if wanted.return_type == Type::Unknown && is_known_result(&given.return_type) {
                wanted.return_type = given.return_type.clone();
            }
            if wanted.error_type == Some(Type::Unknown) {
                wanted.error_type.clone_from(&given.error_type);
            }
        }
        _ => {}
    }
}

/// True if one of these type parameters appears anywhere in the diagnostic.
pub(super) fn is_about(d: &Diagnostic, stand_ins: &HashSet<String>) -> bool {
    // With its module, a name is still one word: the `T` in `T::Client` isn't a type parameter.
    let in_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '/' | ':');
    let is_one = |word: &str| stand_ins.contains(word.trim_matches(':'));
    d.texts().any(|text| text.split(|c| !in_word(c)).any(is_one))
}

// =============================================================================
// Choosing the version a call uses
// =============================================================================

/// What a check changes in a function, before that.
struct State {
    vars: Vec<SharedVar>,
    settled: HashMap<usize, Vec<SharedVar>>,
    reported: usize,
    locks: Held,
    temps: usize,
    json: usize,
    /// How many states each loop around it has.
    frames: Vec<(usize, usize)>,
}

impl<'a> FnChecker<'a> {
    /// Checks an argument only to learn its type, and leaves everything else as it was. Also tells
    /// whether that type is only a guess, because of a literal in a generic call: `id(1)`.
    pub(super) fn type_of(&mut self, expr: &'a Expr) -> (Type, bool) {
        self.type_if(expr, None)
    }

    /// The same, where an `expected` is wanted.
    fn type_if(&mut self, expr: &'a Expr, expected: Option<&Type>) -> (Type, bool) {
        if let Some(known) = self.probed.get(&expr.span) {
            return known.clone();
        }
        let result = self.try_out(|me| me.check_expr(expr, expected).ty);
        self.probed.insert(expr.span, result.clone());
        result
    }

    /// Does `check` without any effect on the function, apart from what it gives. That can be a guess.
    pub(super) fn try_out<T>(&mut self, check: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        let before = self.state();
        let guessed = std::mem::take(&mut self.guessed);
        let found = check(self);
        self.go_back(before);
        (found, std::mem::replace(&mut self.guessed, guessed))
    }

    /// Does `check`. If that finds a mistake, everything is as before, and there is no result.
    pub(super) fn unless_wrong<T>(&mut self, check: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let before = self.state();
        let found = check(self);
        if self.diagnostics.len() == before.reported {
            return Some(found);
        }
        self.go_back(before);
        None
    }

    fn state(&self) -> State {
        State {
            vars: self.vars.clone(),
            settled: self.settled_loops.clone(),
            reported: self.diagnostics.len(),
            locks: self.held(),
            temps: self.temp_count,
            json: self.findings.json.len(),
            frames: self.loop_frames.iter().map(|f| (f.break_states.len(), f.continue_states.len())).collect(),
        }
    }

    fn go_back(&mut self, before: State) {
        self.vars = before.vars;
        self.settled_loops = before.settled;
        self.take_errors_after(before.reported);
        self.unlock_to(before.locks);
        self.findings.json.truncate(before.json);
        self.open_temps.retain(|t| t.id < before.temps);
        for (frame, (breaks, continues)) in self.loop_frames.iter_mut().zip(before.frames) {
            frame.break_states.truncate(breaks);
            frame.continue_states.truncate(continues);
        }
    }

    /// Fits a written type to an actual one, and records what each type parameter in it has to be.
    fn fit(&self, written: &TypeExpr, actual: &Type, params: &[String], found: &mut HashMap<String, Type>) {
        match (&written.kind, actual) {
            (TypeKind::Named(name), _) => {
                if params.contains(name) && !found.contains_key(name) && is_known(actual) {
                    found.insert(name.clone(), actual.clone());
                }
            }
            (TypeKind::Ref { inner, .. }, Type::Ref { inner: t, .. }) => self.fit(inner, t, params, found),
            // A `&` and a `?` don't fit there, and the message about that is better with the type.
            (TypeKind::CPtr { inner, .. }, Type::CPtr { inner: t, .. } | Type::Ref { inner: t, .. }) => {
                self.fit(inner, t, params, found);
            }
            (TypeKind::CPtr { .. }, Type::Optional(t)) if matches!(**t, Type::CPtr { .. }) => {
                self.fit(written, t, params, found);
            }
            (TypeKind::Ref { inner, .. }, Type::StrView) => self.fit(inner, &Type::Str, params, found),
            (TypeKind::Ref { inner, .. }, t) => self.fit(inner, t, params, found),
            (TypeKind::Optional(inner), Type::Optional(t)) => self.fit(inner, t, params, found),
            (TypeKind::Optional(inner), t) => self.fit(inner, t, params, found),
            // `[1, 2]` is a list until something expects an array.
            (TypeKind::List(inner) | TypeKind::Array { elem: inner, .. }, Type::List(t) | Type::Array(t, _)) => {
                self.fit(inner, t, params, found);
            }
            (TypeKind::Map(k, v), Type::Map(kt, vt))
            | (TypeKind::Fails { ok: k, err: v }, Type::Fallible { ok: kt, err: vt }) => {
                self.fit(k, kt, params, found);
                self.fit(v, vt, params, found);
            }
            (TypeKind::Fn(f), Type::Fn(t)) => {
                let results = f.return_type.iter().zip([&t.return_type]).chain(f.error_type.iter().zip(&t.error_type));
                for (part, ty) in f.params.iter().map(|p| &p.ty).zip(&t.params).chain(results) {
                    self.fit(part, ty, params, found);
                }
            }
            (TypeKind::Generic { name, args }, Type::Struct(n) | Type::Enum(n)) => {
                if let Some((template, types)) = self.registry.instances.get(n)
                    && *template == name.name
                {
                    for (a, t) in args.iter().zip(types) {
                        self.fit(a, t, params, found);
                    }
                }
            }
            _ => {}
        }
    }

    /// Works out type parameters from the arguments of a call, and from the type that is expected of
    /// its result. Literals fit several types, so they come last.
    fn solve(
        &mut self,
        params: &[String],
        found: &mut HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
        result: Option<&TypeExpr>,
        expected: Option<&Type>,
    ) {
        let known: Vec<&String> = params.iter().filter(|param| found.contains_key(*param)).collect();
        for literals in [false, true] {
            for (written, arg) in args {
                let open = |p: &str| params.iter().any(|q| q == p) && !found.contains_key(p);
                let is_closure = matches!(arg.kind, ExprKind::Closure(_));
                if !mentions(written, &open) || is_closure || !literals && fits_several_types(arg) {
                    continue;
                }
                let (ty, guess) = self.type_of(arg);
                if literals || !guess {
                    let before = found.len();
                    self.fit(written, &ty, params, found);
                    self.guessed |= literals && found.len() > before;
                }
            }
            if !literals
                && let (Some(result), Some(expected)) = (result, expected)
                && !calculates_with_number(result, expected, args)
            {
                self.fit(result, inside_optional(result, expected), params, found);
            }
        }
        self.numbers_are_values(params, &known, found, args);
        // What one closure gives can be what the next one takes.
        let mut before = usize::MAX;
        while before != found.len() && params.iter().any(|p| !found.contains_key(p)) {
            before = found.len();
            for (written, arg) in args {
                match &arg.kind {
                    ExprKind::Closure(closure) => self.solve_with_closure(params, found, written, arg, closure),
                    _ => self.solve_with_function(params, found, written, arg),
                }
            }
        }
    }

    /// In `first(n, 1)` with `n: &int`, `T` is `int`: one of the arguments is a number, and the pointer to one can be read. A list
    /// of pointers can't, so with `find(&pointers, 1)`, `T` stays what it is. So does a type that was `known` before.
    fn numbers_are_values(
        &mut self,
        params: &[String],
        known: &[&String],
        found: &mut HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
    ) {
        for (written, arg) in args {
            let TypeKind::Named(name) = &written.kind else { continue };
            let can_change = |name: &String| params.contains(name) && !known.contains(&name);
            let Some(number) = found.get(name).filter(|_| can_change(name)).and_then(number_behind).cloned() else {
                continue;
            };
            let is_part = |(written, _): &(&TypeExpr, &Expr)| {
                !matches!(written.kind, TypeKind::Named(_)) && mentions(written, &|other: &str| other == name)
            };
            if args.iter().any(is_part) {
                continue;
            }
            let ty = match fits_several_types(arg) {
                true => self.try_out(|me| me.check_expr(arg, Some(&number)).ty).0,
                false => self.type_of(arg).0,
            };
            if ty == number {
                found.insert(name.clone(), number);
            }
        }
    }

    /// Goes on with a closure. What is known of its parameters is enough to check it, and that tells what it gives.
    fn solve_with_closure(
        &mut self,
        params: &[String],
        found: &mut HashMap<String, Type>,
        written: &TypeExpr,
        arg: &'a Expr,
        closure: &Closure,
    ) {
        // `borrowed` says if the closure is only used during the call, and if it may change something then.
        let (borrowed, wanted) = match &written.kind {
            TypeKind::Ref { mutable, inner } if matches!(&inner.kind, TypeKind::Fn(f) if f.is_closure) => {
                (Some(*mutable), &**inner)
            }
            TypeKind::Optional(inner) => match &inner.kind {
                TypeKind::Ref { mutable, inner } if matches!(&inner.kind, TypeKind::Fn(f) if f.is_closure) => {
                    (Some(*mutable), &**inner)
                }
                _ => (None, &**inner),
            },
            TypeKind::Fn(_) => (None, written),
            _ => {
                if closure.params.iter().all(|param| param.ty.is_some()) {
                    let (ty, _) = self.type_of(arg);
                    self.fit(written, &ty, params, found);
                }
                self.closure_types.insert(arg.span, None);
                return;
            }
        };
        let TypeKind::Fn(wanted) = &wanted.kind else { return };
        for (param, wanted) in closure.params.iter().zip(&wanted.params) {
            if let Some(ty) = &param.ty {
                let ty = self.resolve_value_type(ty);
                self.fit(&wanted.ty, &ty, params, found);
            }
        }
        let known: Option<Vec<Type>> =
            wanted.params.iter().map(|p| self.filled_in_call(&p.ty, params, found)).collect();
        let Some(known) = known else { return };
        let to_json = wanted.return_type.as_ref().and_then(|ty| self.gives_json(ty, found));
        let result = wanted.return_type.as_ref().map_or(Type::Void, |_| Type::Unknown);
        if matches!(&wanted.return_type, Some(TypeExpr { kind: TypeKind::Named(name), .. }) if self.open_results.contains(name))
        {
            self.can_give_nothing.insert(closure.body.span);
        }
        let error =
            wanted.error_type.as_ref().map(|ty| self.filled_in_call(ty, params, found).unwrap_or(Type::Unknown));
        let of_result = |result: Type| {
            let f = Type::Fn(Box::new(FnType::from_written(wanted, known.clone(), result, error.clone())));
            match borrowed {
                Some(mutable) => Type::make_ref(mutable, f),
                None => f,
            }
        };
        let mut expected = of_result(result);
        if let Some(result) = to_json {
            let to_json = of_result(result);
            // `|u| ["id": u.id]` always makes a `Json`. In a closure that gives a `U?` or a `[U]`, it can be another type.
            let is_alone = matches!(&wanted.return_type, Some(TypeExpr { kind: TypeKind::Named(_), .. }));
            if is_alone || self.is_right_as(arg, Some(&to_json), true) || !self.is_right_as(arg, Some(&expected), false) {
                expected = to_json;
            }
        }
        let (ty, _) = self.type_if(arg, Some(&expected));
        self.closure_types.insert(arg.span, Some(expected));
        self.fit(written, &ty, params, found);
    }

    /// Goes on with an argument that is a generic function itself: `map(&xs, first)`. What is known of
    /// the function type `written` tells which version it is, and that version tells the rest.
    fn solve_with_function(
        &self,
        params: &[String],
        found: &mut HashMap<String, Type>,
        written: &TypeExpr,
        arg: &Expr,
    ) {
        if let Some(ty) = self.type_of_version(params, found, written, arg) {
            self.fit(written, &ty, params, found);
        }
    }

    /// The type of the version of the generic function `arg` that fits `written`. None if it isn't one, or if what is
    /// known of `written` doesn't tell which version.
    pub(super) fn type_of_version(
        &self,
        params: &[String],
        found: &HashMap<String, Type>,
        written: &TypeExpr,
        arg: &Expr,
    ) -> Option<Type> {
        // For a function that takes a `&fn(..)`, too.
        let written = match &written.kind {
            TypeKind::Ref { inner, .. } => inner,
            _ => written,
        };
        let (TypeKind::Fn(wanted), ExprKind::Ident(name)) = (&written.kind, &arg.kind) else {
            return None;
        };
        if self.lookup_var(name).is_some() {
            return None;
        }
        let t = self.templates.functions.get(name)?;
        let own: Vec<String> = t.decl.type_params.iter().map(|p| p.name.clone()).collect();
        let given = fn_type_of(t.decl);
        let TypeKind::Fn(f) = &given.kind else {
            return None;
        };
        let mut own_found = HashMap::new();
        for (part, wanted) in f.types().zip(wanted.types()) {
            if let Some(ty) = self.filled_in_call(wanted, params, found) {
                self.fit(part, &ty, &own, &mut own_found);
            }
        }
        own.iter().all(|p| own_found.contains_key(p)).then(|| self.filled_in(&given, &own_found))?
    }

    /// Like `solve`. If the result can't have the expected type that way, it also tries to start from
    /// the expected type. In `let b: Box[Node?] = Box(v: node)`, where the field is a `T?` and `node`
    /// is a `Node?`, that tells `T` is `Node?` and not `Node`.
    ///
    /// Before `try` or `else`, the expected type is only what is left after them, so the result can also be an
    /// optional of it. And it only counts if the arguments don't tell the types, or tell something that doesn't
    /// fit: in `let x: int? = same(5) else 0`, `T` is `int`. `Before::OnlyElse` leaves no optional, so in
    /// `let user: User? = json.parse(text) else { return none }`, `T` is `User`.
    fn solve_for_result(
        &mut self,
        params: &[String],
        found: &mut HashMap<String, Type>,
        args: &[(&TypeExpr, &'a Expr)],
        result: Option<&TypeExpr>,
        expected: Option<&Type>,
        before: Before,
    ) {
        let known = found.clone();
        let (Some(result), Some(expected)) = (result, expected) else {
            self.solve(params, found, args, result, expected);
            return;
        };
        // With `copied`, a `&str` fits a `str` too, and a `&int` an `int`.
        let fits = |me: &Self, found: &HashMap<String, Type>, copied: bool| {
            let ty = match me.filled_in_call(result, params, found) {
                Some(Type::Optional(inner)) if before != Before::Nothing => Some(*inner),
                ty => ty,
            };
            ty.is_none_or(|ty| {
                is_assignable(me.registry, expected, &ty) || copied && is_read_as(expected, &ty) || short_json::is_given(expected, &ty)
            })
        };
        if before != Before::Nothing {
            let guessed = self.guessed;
            self.solve(params, found, args, None, None);
            if params.iter().all(|p| found.contains_key(p)) && fits(self, found, false) {
                return;
            }
            self.guessed = guessed;
            *found = known.clone();
        }
        let mut expected = expected;
        if before == Before::OnlyElse
            && let Type::Optional(inner) = expected
            && !matches!(**inner, Type::Optional(_))
        {
            expected = inner;
        }
        self.solve(params, found, args, Some(result), Some(expected));
        if fits(self, found, false) {
            return;
        }
        let mut other = known;
        self.fit(result, inside_optional(result, expected), params, &mut other);
        self.solve(params, &mut other, args, None, None);
        if !fits(self, &other, false) || !params.iter().all(|p| other.contains_key(p)) {
            return;
        }
        let mut has_copies = false;
        let args_fit = args.iter().all(|(written, arg)| {
            fits_several_types(arg) || {
                let (actual, _) = self.type_of(arg);
                let wanted = self.filled_in_call(written, params, &other);
                wanted.is_none_or(|wanted| {
                    if is_assignable(self.registry, &wanted, &actual) || quoted_fits(arg, &wanted) || short_json::is_given(&wanted, &actual) {
                        return true;
                    }
                    has_copies = true;
                    is_read_as(&wanted, &actual)
                })
            }
        });
        // In `let one: str = first(&name, &other)`, only the text that comes back is copied, not both before.
        if args_fit && !(has_copies && fits(self, found, true)) {
            *found = other;
        }
    }

    /// What follows the call with this name.
    fn what_follows(&self, name: Span, can_fail: bool) -> Before {
        match self.call_before_else {
            Some((call, After::Else)) if call == name && can_fail => Before::OnlyElse,
            Some((call, _)) if call == name => Before::TryOrElse,
            _ => Before::Nothing,
        }
    }

    /// The type that `written` stands for with these type parameters, even if a version in it isn't
    /// written out yet.
    fn filled_in(&self, written: &TypeExpr, found: &HashMap<String, Type>) -> Option<Type> {
        let part = |ty: &TypeExpr| self.filled_in(ty, found).map(Box::new);
        Some(match &written.kind {
            TypeKind::Named(name) if found.contains_key(name) => found[name].clone(),
            TypeKind::Named(_) | TypeKind::Qualified { .. } | TypeKind::CPart { .. } => {
                let ty = resolve_type_with_registry(self.registry, written, true, &mut Vec::new());
                return (!ty.is_error()).then_some(ty);
            }
            TypeKind::List(t) => Type::List(part(t)?),
            TypeKind::Array { elem, len } => Type::Array(part(elem)?, len.get()?),
            TypeKind::Optional(t) => Type::Optional(part(t)?),
            TypeKind::Ref { mutable, inner } => Type::make_ref(*mutable, *part(inner)?),
            TypeKind::CPtr { mutable, inner } => Type::CPtr { mutable: *mutable, inner: part(inner)? },
            TypeKind::Map(k, v) => Type::Map(part(k)?, part(v)?),
            TypeKind::Fails { ok, err } => Type::Fallible { ok: part(ok)?, err: part(err)? },
            TypeKind::Fn(f) => {
                let params: Option<Vec<Type>> = f.params.iter().map(|p| self.filled_in(&p.ty, found)).collect();
                let result = |ty: &Option<TypeExpr>| match ty {
                    Some(ty) => self.filled_in(ty, found).map(Some),
                    None => Some(None),
                };
                let (return_type, error_type) = (result(&f.return_type)?, result(&f.error_type)?);
                Type::Fn(Box::new(FnType::from_written(f, params?, return_type.unwrap_or(Type::Void), error_type)))
            }
            TypeKind::Generic { name, args } => {
                let args: Option<Vec<Type>> = args.iter().map(|a| self.filled_in(a, found)).collect();
                let full = version_name(&name.name, &args?);
                match self.templates.types.get(&name.name)? {
                    Item::Enum(_) => Type::Enum(full),
                    _ => Type::Struct(full),
                }
            }
        })
    }

    /// The same in a call, for a type that can mention the type parameters `params` of the function that is called. Without
    /// a type for one of them, there is none. While a generic function is checked by itself, their names have a meaning.
    pub(super) fn filled_in_call(&self, written: &TypeExpr, params: &[String], found: &HashMap<String, Type>) -> Option<Type> {
        let is_open = |name: &str| !found.contains_key(name) && params.iter().any(|param| param == name);
        if mentions(written, &is_open) {
            return None;
        }
        self.filled_in(written, found)
    }

    /// The types that were found for `params`, in order. If one is missing, it reports the first one,
    /// checks the arguments and returns None.
    fn all_found(
        &mut self,
        what: &str,
        params: &[String],
        found: &HashMap<String, Type>,
        args: &'a [CallArg],
        site: Span,
        why: Option<Diagnostic>,
    ) -> Option<Vec<Type>> {
        let Some(missing) = params.iter().find(|p| !found.contains_key(*p)) else {
            return Some(params.iter().map(|p| found[p].clone()).collect());
        };
        // An argument that has a mistake in it, or that isn't ready, gets its own message.
        let (reported, needs) = (self.diagnostics.len(), self.needs.len());
        let wrong = self.check_args(args);
        if !wrong && self.needs.len() == needs && self.diagnostics.len() == reported {
            let blanks = vec!["..."; params.len()].join(", ");
            let what = short(what);
            let open = args.iter().find_map(|arg| match &arg.value.kind {
                ExprKind::Closure(closure) => closure.params.iter().find(|param| param.ty.is_none()),
                _ => None,
            });
            let help = match open {
                Some(param) => format!("write what type `{0}` has: `|{0}: int| ..`", param.name.name),
                None => format!("specify it in brackets: `{what}[{blanks}]`"),
            };
            let found = Diagnostic::error(format!("nothing says what `{missing}` is in this call of `{what}`"), site)
                .with_code("unknown-type-argument")
                .with_help(help);
            self.report(why.unwrap_or(found));
        }
        None
    }

    /// Checks the arguments of a call that can't be checked itself. True if one has a mistake that was
    /// reported.
    pub(super) fn check_args(&mut self, args: &'a [CallArg]) -> bool {
        let mut wrong = false;
        for arg in args {
            wrong |= self.check_alone(&arg.value);
        }
        wrong
    }

    /// Checks a value where nothing says which type it should have, because of a mistake elsewhere.
    /// That it's missing for a `none` or `[]` in it isn't reported. True if another mistake was.
    pub(super) fn check_alone(&mut self, value: &'a Expr) -> bool {
        let reported = self.diagnostics.len();
        // Without the types of its parameters, there is nothing to say about a closure.
        if matches!(value.kind, ExprKind::Closure(_)) {
            let Some(mut expected) = self.closure_types.get(&value.span).cloned() else {
                return false;
            };
            // What it gives by itself is no mistake.
            if let (Some(expected), Some((given, _))) = (&mut expected, self.probed.get(&value.span)) {
                fill_in_results(expected, given);
            }
            return self.check_expr(value, expected.as_ref()).ty.is_error() || self.diagnostics.len() > reported;
        }
        let outer = std::mem::replace(&mut self.in_open_call, true);
        let mut info = self.check_expr(value, None);
        self.needs_value(&mut info, value);
        let wrong = info.ty.is_error();
        let found = self.take_errors_after(reported);
        let known = |d: &Diagnostic| d.code != Some("cannot-infer") && !d.message.contains("found `_?`");
        let all_known = found.iter().all(known);
        self.diagnostics.extend(found.into_iter().filter(known));
        self.in_open_call = outer;
        wrong && all_known
    }

    /// True if a generic function is checked by itself, and only the actual types tell what the type
    /// of a list or map is, as in `T(items: [none, 1])`. Its items can't be compared with each other.
    /// A `T` with a limit is never a list or a map.
    pub(super) fn type_is_open(&self, expected: Option<&Type>) -> bool {
        self.kind == BodyKind::Alone
            && match expected {
                Some(ty) => ty.is_error() || self.registry.mentions_open(ty),
                None => self.in_open_call,
            }
    }

    /// Reads the types written in the brackets after a name.
    pub(super) fn written_types(&mut self, args: &[TypeExpr]) -> Option<Vec<Type>> {
        self.written_types_of(args, false)
    }

    /// The same. With `are_results`, they can also be what a function gives: `sync.spawn[void](work)`.
    pub(super) fn written_types_of(&mut self, args: &[TypeExpr], are_results: bool) -> Option<Vec<Type>> {
        let mut out = Vec::new();
        for arg in args {
            let mut arg = arg.clone();
            walk_type(&mut arg, &mut Substitute(self.env));
            let ty = self.written_result(&arg, are_results);
            out.push(ty);
        }
        if !out.iter().all(if are_results { is_known_result } else { is_known }) {
            return None;
        }
        let parts = out.iter().flat_map(|ty| match ty {
            Type::Fallible { ok, err } => vec![&**ok, &**err],
            ty => vec![ty],
        });
        self.findings.types_in_brackets.extend(parts.filter(|ty| **ty != Type::Void).cloned());
        Some(out)
    }

    /// Like `resolve_value_type`, for a type inside an expression, which may not be written out yet.
    fn written_type(&mut self, ty: &TypeExpr) -> Type {
        self.need_types_in(ty);
        self.resolve_value_type(ty)
    }

    /// Like `written_type`, and with `is_result` also for what a function gives.
    pub(super) fn written_result(&mut self, ty: &TypeExpr, is_result: bool) -> Type {
        match &ty.kind {
            TypeKind::Fails { ok, err } if is_result => Type::Fallible {
                ok: Box::new(self.written_result(ok, true)),
                err: Box::new(self.written_type(err)),
            },
            TypeKind::Named(name) if is_result && name == "void" => Type::Void,
            _ => self.written_type(ty),
        }
    }

    fn need_types_in(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            TypeKind::Named(_) | TypeKind::Qualified { .. } | TypeKind::CPart { .. } => {}
            TypeKind::List(t)
            | TypeKind::Array { elem: t, .. }
            | TypeKind::Ref { inner: t, .. }
            | TypeKind::CPtr { inner: t, .. }
            | TypeKind::Optional(t) => self.need_types_in(t),
            TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => {
                self.need_types_in(k);
                self.need_types_in(v);
            }
            TypeKind::Fn(f) => f.types().for_each(|t| self.need_types_in(t)),
            TypeKind::Generic { name, args } => {
                if self.registry.generic_types.get(&name.name).map(Vec::len) == Some(args.len()) {
                    let is_result = name.name == TASK;
                    let args: Vec<Type> = args.iter().map(|a| self.written_result(a, is_result)).collect();
                    if args.iter().all(if is_result { is_known_result } else { is_known }) {
                        self.type_version(&name.name, args, ty.span);
                    }
                }
            }
        }
    }

    /// The full name of one version of a generic type, if it is written out. Asks for it if not.
    pub(super) fn type_version(&mut self, template: &str, args: Vec<Type>, span: Span) -> Option<String> {
        let name = version_name(template, &args);
        if self.registry.is_type_name(&name) {
            return Some(name);
        }
        if !self.registry.refused.contains(&name) {
            self.needs.push(Need::Type {
                template: template.to_string(),
                args,
                span,
            });
        }
        None
    }

    /// What `object` stands for in `object.name` or `object(...)`, if it is a type.
    pub(super) fn named_type(&mut self, object: &Expr) -> Option<Named> {
        if let ExprKind::Ident(name) = &object.kind {
            if self.lookup_var(name).is_some() {
                return None;
            }
            if let Some(Type::Struct(full) | Type::Enum(full)) = self.env.get(name) {
                self.findings.names.insert(object.span, full.clone());
                return Some(Named::Type(full.clone()));
            }
            if self.registry.is_type_name(name) {
                return Some(Named::Type(name.clone()));
            }
            let generic = self.registry.generic_types.contains_key(name);
            return generic.then(|| Named::Generic(name.clone()));
        }
        let (inner, args) = bracket_types(object)?;
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        if self.lookup_var(name).is_some() {
            return None;
        }
        if self.registry.is_type_name(name) {
            self.report(Diagnostic::error(not_generic(name), object.span).with_code("not-generic"));
            return Some(Named::NotReady);
        }
        if !self.registry.generic_types.contains_key(name) {
            return None;
        }
        if let Some(problem) = wrong_count(name, self.registry.generic_types[name].len(), args.len()) {
            self.report(Diagnostic::error(problem, object.span).with_code("type-argument-count"));
            return Some(Named::NotReady);
        }
        let Some(args) = self.written_types(&args) else {
            return Some(Named::NotReady);
        };
        if !self.fits_limits(name, &args, 0, object.span) {
            return Some(Named::NotReady);
        }
        let Some(full) = self.type_version(name, args, object.span) else {
            return Some(Named::NotReady);
        };
        self.findings.names.insert(inner.span, full.clone());
        self.findings.type_args.insert(object.span);
        Some(Named::Type(full))
    }

    /// Picks the version of a generic struct or enum that a constructor or function makes, when its
    /// types aren't written: `Stack(items: xs)`, `Tree.Leaf(1)`, `Stack.new()`. Returns its full name.
    ///
    /// Returns None if that version isn't written out yet, or after reporting a mistake. The arguments
    /// are checked by then. Doing it twice would double the work for every call inside another one.
    pub(super) fn infer_type(
        &mut self,
        template: &str,
        member: Option<&Ident>,
        args: &'a [CallArg],
        expected: Option<&Type>,
        site: Span,
    ) -> Option<String> {
        let item = self.templates.types[template];
        let params = self.registry.generic_types[template].clone();
        let named = |name: &String| TypeExpr {
            kind: TypeKind::Named(name.clone()),
            span: site,
        };
        let itself = TypeExpr {
            kind: TypeKind::Generic {
                name: Ident::new(template, site),
                args: params.iter().map(named).collect(),
            },
            span: site,
        };
        let mut all = params.clone();
        let mut result = Some(&itself);
        let mut can_fail = false;
        let written: Vec<(&TypeExpr, &'a Expr)> = match (item, member) {
            (Item::Struct(s), None) => {
                let field = |(i, a): (usize, &'a CallArg)| {
                    let field = match &a.name {
                        Some(n) => s.fields.iter().find(|f| f.name.name == n.name),
                        None => s.fields.get(i),
                    };
                    field.map(|f| (&f.ty, &a.value))
                };
                args.iter().enumerate().filter_map(field).collect()
            }
            (_, Some(member)) => {
                let variant = match item {
                    Item::Enum(e) => e.variants.iter().find(|v| v.name.name == member.name),
                    _ => None,
                };
                if let Some(v) = variant {
                    v.fields
                        .iter()
                        .zip(args)
                        .map(|(f, a)| (&f.ty, &a.value))
                        .collect()
                } else if let Some(t) = self
                    .templates
                    .functions
                    .get(&format!("{template}.{}", member.name))
                {
                    if t.decl.has_self {
                        let name = &member.name;
                        self.report(takes_self(name, member.span));
                        self.check_args(args);
                        return None;
                    }
                    all.extend(t.decl.type_params.iter().map(|p| p.name.clone()));
                    result = t.decl.return_type.as_ref();
                    can_fail = t.decl.error_type.is_some();
                    t.decl
                        .params
                        .iter()
                        .zip(args)
                        .map(|(p, a)| (&p.ty, &a.value))
                        .collect()
                } else {
                    let found = match item {
                        Item::Enum(_) => self.no_variant(template, &member.name, member.span),
                        _ => self.no_function(template, member),
                    };
                    self.report(found);
                    self.check_args(args);
                    return None;
                }
            }
            _ => Vec::new(),
        };
        let mut found = HashMap::new();
        let before = member.map_or(Before::Nothing, |m| self.what_follows(m.span, can_fail));
        self.solve_for_result(&all, &mut found, &written, result, expected, before);
        let types = self.all_found(template, &params, &found, args, site, None)?;
        // If the type is written somewhere, such as after `let s:`, it was checked there.
        let is_written =
            matches!(expected, Some(Type::Struct(full) | Type::Enum(full)) if *full == version_name(template, &types));
        if !is_written && !self.fits_limits(template, &types, 0, site) {
            self.check_args(args);
            return None;
        }
        let full = self.type_version(template, types, site);
        match &full {
            Some(full) => {
                self.findings.names.insert(site, full.clone());
            }
            None => {
                self.check_args(args);
            }
        }
        full
    }

    /// Picks the version of a generic function or method to call, and returns its signature.
    ///
    /// `owner` is the type a method belongs to. `name` is where the function's own name is written,
    /// and `written` holds the types in brackets after it, if any. Returns None in the same cases as
    /// `infer_type`, and the arguments are checked then too.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn function_version(
        &mut self,
        template: &str,
        owner: Option<&str>,
        written: Option<&[TypeExpr]>,
        has_receiver: bool,
        args: &'a [CallArg],
        expected: Option<&Type>,
        name: &Ident,
        call: Span,
    ) -> Option<FnSig> {
        let t = self.templates.functions[template];
        let has_default = |p: &Param| self.registry.defaults.contains_key(&p.span);
        if !self.registry.defaults.is_empty() && t.decl.params.iter().any(has_default) {
            // Before the types: each argument has to stand at the place of its parameter for them.
            let params = t.decl.params[usize::from(has_receiver)..].iter();
            let params: Vec<(&str, Span)> = params.map(|p| (p.name.name.as_str(), p.span)).collect();
            if self.leaves_out_params(&name.name, &params, args, call) {
                return None;
            }
        }
        let own: Vec<String> = t.decl.type_params.iter().map(|p| p.name.clone()).collect();
        for (param, arg) in t.decl.params.iter().skip(usize::from(has_receiver)).zip(args) {
            let is_read = matches!(param.ty.kind, TypeKind::Ref { mutable: false, .. });
            if is_read && matches!(arg.value.kind, ExprKind::Unary { op: UnaryOp::Deref, .. }) {
                self.stars_for_reads.insert(arg.value.span);
            }
        }
        let mut in_brackets = Vec::new();
        if let Some(written) = written {
            if !nothing::can_end_after(t.decl, written.len())
                && let Some(problem) = wrong_count(&name.name, own.len(), written.len())
            {
                self.report(Diagnostic::error(problem, name.span).with_code("type-argument-count"));
                self.check_args(args);
                return None;
            }
            let are_results = starts_task(template) || template == WAIT_EACH;
            let Some(types) = self.written_types_for(t, written, are_results) else {
                self.check_args(args);
                return None;
            };
            in_brackets = types;
        }
        let types = if in_brackets.len() == own.len() {
            in_brackets
        } else {
            let owner_args = owner.and_then(|o| self.registry.instances.get(o));
            let owner_args = owner_args.map(|(_, args)| args.clone()).unwrap_or_default();
            let owner_params = t.owner_params.iter().map(|p| p.name.clone());
            let mut found: HashMap<String, Type> = owner_params.zip(owner_args).collect();
            if t.origin == TemplateOrigin::OfType
                && let Some(owner) = owner
            {
                found.insert(SELF.to_string(), type_named(self.registry, owner));
            }
            found.extend(own.iter().cloned().zip(in_brackets));
            let pairs: Vec<(&TypeExpr, &'a Expr)> = t
                .decl
                .params
                .iter()
                .skip(usize::from(has_receiver))
                .zip(args)
                .map(|(p, a)| (&p.ty, &a.value))
                .collect();
            let before = self.what_follows(name.span, t.decl.error_type.is_some());
            let open_results = self.results_that_can_be_nothing(t.decl);
            let around = std::mem::replace(&mut self.open_results, open_results);
            let json_results = self.results_that_become_json(t, expected);
            let around_json = std::mem::replace(&mut self.json_results, json_results);
            self.written_here_is_json(t, &mut found, &pairs);
            self.solve_for_result(&own, &mut found, &pairs, t.decl.return_type.as_ref(), expected, before);
            self.open_results = around;
            self.json_results = around_json;
            self.fill_with_nothing(t, &mut found, &pairs, name.span);
            self.own_the_error(template, &mut found, &pairs, name.span);
            if !self.add_defaults(t, &mut found) {
                self.check_args(args);
                return None;
            }
            let why = self.no_type_from_nothing(t, &found, &pairs, name.span);
            self.all_found(&name.name, &own, &found, args, name.span, why)?
        };
        if !self.fits_limits_of_call(template, owner, &types, name.span) {
            self.check_args(args);
            return None;
        }
        let needed = self.needs.len();
        let sig = self.version_sig(template, owner, types.clone(), name, Origin::call(name.span));
        if sig.is_none() && self.needs.len() > needed {
            self.check_args_early(t, owner, &types, has_receiver, args);
        } else if sig.is_none() {
            self.check_args(args);
        }
        sig
    }

    /// Checks the arguments of a call whose version isn't written out yet. What they have to be is known already, and a
    /// `xs.map(|x| 3)` in there has to know it: the loop for it is written after this round.
    fn check_args_early(
        &mut self,
        of: Template,
        owner: Option<&str>,
        types: &[Type],
        has_receiver: bool,
        args: &'a [CallArg],
    ) {
        let owner_args = owner.and_then(|owner| self.registry.instances.get(owner));
        let owner_args = owner_args.map(|(_, args)| args.clone()).unwrap_or_default();
        let all = of.owner_params.iter().zip(owner_args).chain(of.decl.type_params.iter().zip(types.iter().cloned()));
        let found: HashMap<String, Type> = all.map(|(param, ty)| (param.name.clone(), ty)).collect();
        let names: Vec<String> = found.keys().cloned().collect();
        let params = &of.decl.params[usize::from(has_receiver)..];
        for (i, arg) in args.iter().enumerate() {
            let param = match &arg.name {
                Some(name) => params.iter().find(|param| param.name.name == name.name),
                None => params.get(i),
            };
            let is_closure = matches!(arg.value.kind, ExprKind::Closure(_));
            match param.filter(|_| !is_closure).and_then(|param| self.filled_in_call(&param.ty, &names, &found)) {
                Some(ty) => {
                    self.check_expr(&arg.value, Some(&ty));
                }
                None => {
                    self.check_alone(&arg.value);
                }
            }
        }
    }

    /// Fills in the types that nothing else decides: the `Json` in `fn parse[T = Json](...)`. False if a default that
    /// is needed is wrong, which is reported where it is written.
    fn add_defaults(&mut self, of: Template, found: &mut HashMap<String, Type>) -> bool {
        for (i, ty) in &of.decl.type_defaults {
            let param = &of.decl.type_params[*i].name;
            if found.contains_key(param) {
                continue;
            }
            let is_param = |name: &str| of.decl.type_params.iter().chain(of.owner_params).any(|p| p.name == name);
            if mentions(ty, &is_param) {
                return false;
            }
            let Some(mut types) = self.written_types(std::slice::from_ref(ty)) else {
                return false;
            };
            let Some(ty) = types.pop() else { continue };
            let template = of.decl.key();
            let place = EarlyDefault { template, param: of.owner_params.len() + i, ty, at: Span::default() };
            if place.unmet_limit(self.registry).is_some() {
                return false;
            }
            found.insert(param.clone(), place.ty);
            // An expected type says more than this: in `let b: Box[User] = Box(item: try json.parse(text))`.
            self.guessed = true;
        }
        true
    }

    /// Picks the version of a generic function or method that is meant by its name alone, and returns
    /// its signature. The types that aren't written come from the function type that is `expected`.
    fn version_as_value(
        &mut self,
        template: &str,
        owner: Option<&str>,
        written: Option<&[TypeExpr]>,
        expected: Option<&Type>,
        name: &Ident,
    ) -> Option<FnSig> {
        let t = self.templates.functions[template];
        let own: Vec<String> = t.decl.type_params.iter().map(|p| p.name.clone()).collect();
        let mut in_brackets = Vec::new();
        if let Some(written) = written {
            if !nothing::can_end_after(t.decl, written.len())
                && let Some(problem) = wrong_count(&name.name, own.len(), written.len())
            {
                self.report(Diagnostic::error(problem, name.span).with_code("type-argument-count"));
                return None;
            }
            in_brackets = self.written_types_for(t, written, starts_task(template))?;
        }
        let types = if in_brackets.len() == own.len() {
            in_brackets
        } else {
            let mut found = self.solve_from_type(t.decl, &own, expected);
            found.extend(own.iter().cloned().zip(in_brackets));
            self.fill_from_type(t.decl, &mut found, expected);
            if !self.add_defaults(t, &mut found) {
                return None;
            }
            self.all_found(&name.name, &own, &found, &[], name.span, None)?
        };
        if !self.fits_limits_of_call(template, owner, &types, name.span) {
            return None;
        }
        self.version_sig(template, owner, types, name, Origin::mention(name.span))
    }

    /// Works out type parameters from the type that a function has to have as a value.
    fn solve_from_type(&self, decl: &FnDecl, params: &[String], expected: Option<&Type>) -> HashMap<String, Type> {
        let mut found = HashMap::new();
        let written = fn_type_of(decl);
        // A parameter `&mut fn(&mut T)` also takes a function with a name.
        let closure = expected.and_then(Type::as_closure);
        let function = closure.map(|(_, f)| Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() })));
        if let Some(expected) = function.as_ref().or(expected) {
            self.fit(&written, inside_optional(&written, expected), params, &mut found);
        }
        found
    }

    /// The signature of `sync.spawn`, or of another function of the library that takes a function and only depends on
    /// what that one gives.
    pub(super) fn version_for_result(&mut self, template: &str, result: Type, name: &Ident) -> Option<FnSig> {
        self.version_sig(template, None, vec![result], name, Origin::call(name.span))
    }

    /// Makes sure that the function is written out that turns an error of this type into its text for a `try` at `span`.
    pub(super) fn use_text_of(&mut self, error: &Type, span: Span) {
        let name = Ident::new(TEXT_OF, span);
        self.version_sig(TEXT_OF, None, vec![error.clone()], &name, Origin::mention(span));
    }

    /// The signature of one version of a generic function, if it is written out. Asks for it if not.
    fn version_sig(
        &mut self,
        template: &str,
        owner: Option<&str>,
        types: Vec<Type>,
        name: &Ident,
        origin: Origin,
    ) -> Option<FnSig> {
        let is_of_version = owner.is_some_and(|owner| self.registry.instances.contains_key(owner));
        let decl = self.templates.functions[template].decl;
        let full = nothing::name_of_version(&name.name, decl, &types, is_of_version);
        let key = match owner {
            Some(owner) => format!("{owner}.{full}"),
            None => full.clone(),
        };
        if let Some(sig) = self.registry.functions.get(&key) {
            let sig = sig.clone();
            let of_owner = owner.and_then(|owner| self.registry.instances.get(owner));
            let of_owner = of_owner.map(|(_, args)| args.clone()).unwrap_or_default();
            let all: Vec<Type> = of_owner.into_iter().chain(types.iter().cloned()).collect();
            self.check_what_leaves(template, &all, name.span);
            self.findings.calls.insert(name.span, key);
            if !types.is_empty() {
                self.findings.names.insert(name.span, full);
            }
            return Some(sig);
        }
        if !self.registry.refused.contains(&key) {
            self.needs.push(Need::Function {
                template: template.to_string(),
                owner: owner.map(str::to_string),
                args: types,
                origin,
            });
        }
        None
    }

    /// Rejects values with borrows that a call gives to another task, or takes out of a lock, and a `&mut` inside
    /// `catch_panic`. `args` are the types that this version is for.
    fn check_what_leaves(&mut self, template: &str, args: &[Type], call: Span) {
        if let Some(way) = Way::of(template) {
            self.check_json(way, &args[0], call);
        }
        match template {
            "std/sync::spawn1"
            | "std/sync::spawn2"
            | "std/sync::spawn3"
            | "std/sync::spawn_os1"
            | "std/sync::spawn_os2"
            | "std/sync::spawn_os3"
            | "std/net::TcpStream.park_with"
            | "std/net::park_to_try"
            | "std/net::TcpStream.park_writing_with"
            | "std/net::UnixStream.park_with"
            | "std/tls::TlsStream.park_with"
            | "std/tls::TlsStream.park_writing_with" => {
                let found = wrong_to_send(self.registry, args, call);
                found.into_iter().for_each(|d| self.report(d));
            }
            "std/c::read" => {
                if let Some(ty @ Type::CPtr { .. }) = args.first() {
                    let found = Diagnostic::error(format!("C could have null in place of this `{ty}`"), call)
                        .with_code("c-type")
                        .with_help(format!("write `*({ty}?)` where the pointer comes from, and null is `none`"));
                    self.report(found);
                }
            }
            // After a crash, the caller goes on, and it must not see something that is half changed.
            "std/sync::catch_panic" | CATCH_PANIC_ONLY => {
                if let Some(ty) = args.first()
                    && let Some(changed) = self.registry.mut_ref_inner_types(ty).first()
                {
                    let found = Diagnostic::error(format!("`{ty}` can't be changed inside `catch_panic`"), call)
                        .with_code("borrow-in-catch")
                        .with_note(format!("after a panic, the `{changed}` behind the `&mut` could be half changed"))
                        .with_help("move the value into the function, and return it together with the result");
                    self.report(found);
                }
            }
            template if RUNS_ONCE.contains(&template) => {
                // The last type is what the closure fails with. `update` has no result before it.
                let has_result = template.contains(".with_lock");
                let kinds = [(has_result, 2, "return"), (true, 1, "fail with")];
                for (_, from_end, does) in kinds.into_iter().filter(|(is_there, ..)| *is_there) {
                    let Some(ty) = args.len().checked_sub(from_end).map(|at| &args[at]) else { continue };
                    if ty.is_error() || self.registry.mentions_stand_in(ty) || !self.registry.contains_borrow(ty) {
                        continue;
                    }
                    let found = Diagnostic::error(format!("cannot {does} `{ty}` from a mutex lock"), call)
                        .with_code("borrow-out-of-lock")
                        .with_note(format!("`{ty}` contains a borrow that would outlive the lock"))
                        .with_help(format!("{does} owned data without borrows instead"));
                    self.report(found);
                }
            }
            _ => {}
        }
    }

    /// Rejects a type that JSON has nothing for, and one with a field that is private here.
    fn check_json(&mut self, way: Way, ty: &Type, call: Span) {
        let before = self.needs.len();
        json::unknown_types(self.registry, ty, way).iter().for_each(|ty| self.need_types_in(ty));
        if self.needs.len() > before {
            // This function is checked again when they are known.
            return;
        }
        if let Some(problem) = json::problem(self.registry, ty, way, self.limits) {
            self.report(problem.error(call));
            return;
        }
        for (owner, field) in json::private_fields(self.registry, ty, way) {
            if self.registry.is_private(&self.fn_name, &owner, &field, false) {
                let private = PrivateInJson { way, owner, field, call };
                match self.kind {
                    BodyKind::Ordinary => {
                        // The next ones are often only parts of this one.
                        self.report(private.error(self.registry, call));
                        return;
                    }
                    BodyKind::Version => self.findings.private_in_json.push(private),
                    BodyKind::Alone => {}
                }
            }
        }
    }

    /// Handles a loop over a type with its own `next`, or over the receiver of a channel. True if there is nothing more to
    /// check in it now, because it gets written out as a `while` loop first, or because of a mistake.
    pub(super) fn has_own_loop(&mut self, iter: &ExprInfo, names: &[&Ident], span: Span) -> bool {
        let (pointer, ty) = match &iter.ty {
            Type::Ref { mutable, inner } => (Some(*mutable), &**inner),
            ty => (None, ty),
        };
        let (Type::Struct(owner) | Type::Enum(owner)) = ty else {
            return false;
        };
        if let Some((RECEIVER, args)) = self.registry.instances.get(owner).map(|(of, args)| (of.as_str(), args)) {
            let item = args.first().filter(|item| names.len() > 1 && self.is_pair(item));
            if let Some(item) = item {
                self.wants_one_name(names, &item.to_string(), span);
            }
            // Nobody else has the value in `for x in work().lines`, so the loop keeps that part of it. Nothing can be
            // taken out of a list or a value that closes itself. There, the error for a pointer says what to write.
            let can_take = |place: &PlaceInfo| {
                let is_part = place.kind == PlaceKind::ThroughField && place.root.is_none();
                is_part && !place.through_ref && place.closer.is_none()
            };
            let stays = iter.place.as_ref().is_some_and(|place| !can_take(place));
            let hold = match (stays, pointer.is_some()) {
                (false, _) => Hold::Receiver,
                (true, false) => Hold::ReceiverAt,
                (true, true) => Hold::ReceiverThrough,
            };
            if item.is_none() {
                self.write_out(names, span, hold);
            }
            return true;
        }
        let Some(fits) = self.has_next(owner) else {
            return false;
        };
        if !fits {
            let sig = self.registry.functions.get(&format!("{owner}.next")).map(|sig| sig.places.name);
            let template = self.method_template(owner, "next");
            let next = sig.or_else(|| template.map(|key| self.templates.functions[&key].decl.name.span));
            let message = format!("cannot iterate over `{owner}` because its `next` has the wrong signature");
            let found = Diagnostic::error(message, span)
                .with_code("next-signature")
                .with_label(next.unwrap_or_default(), "defined here")
                .with_help("change `next` to `fn next(&mut self) -> T?`");
            self.report(found);
        } else if pointer == Some(false) {
            let found = Diagnostic::error(format!("cannot iterate over read-only `{}`", iter.ty), span)
                .with_code("next-needs-mut")
                .with_help("borrow it mutably with `&mut` because `next` modifies the iterator");
            self.report(found);
        } else if let (true, Some(item)) = (names.len() > 1, self.pair_of_next(owner)) {
            self.wants_one_name(names, &item, span);
        } else {
            let hold = match pointer.is_some() && iter.place.is_some() {
                true => Hold::Through,
                false => Hold::AsWritten,
            };
            self.write_out(names, span, hold);
        }
        true
    }

    /// Notes that the loop over what is at `span` has to be written out, see `OwnLoops`.
    fn write_out(&mut self, names: &[&Ident], span: Span, hold: Hold) {
        // Written out, the second one would just hide the first.
        if !self.has_name_twice(names) {
            self.findings.own_loops.insert(span, hold);
        }
    }

    /// Reports `for a, b in` over values that have a `key` and a `value`.
    fn wants_one_name(&mut self, names: &[&Ident], item: &str, span: Span) {
        let message = format!("each round gives one `{item}`, with a `key` and a `value`");
        let found = Diagnostic::error(message, span)
            .with_code("loop-names")
            .with_label(names[0].span.merge(names[1].span), "so there is one variable here")
            .with_help("write `for entry in`, and then `entry.key` and `entry.value`");
        self.report(found);
    }

    /// Whether the struct `item` has a `key` and a `value`, see `pair_of_next`.
    fn is_pair(&self, item: &Type) -> bool {
        let Type::Struct(name) = item.behind_pointers() else { return false };
        let has = |field: &str| self.registry.structs.get(name).is_some_and(|def| def.fields.iter().any(|(name, ..)| name == field));
        has("key") && has("value")
    }

    /// Whether a `for` loop can use the `next` of the type `owner`, if it has one.
    fn has_next(&self, owner: &str) -> Option<bool> {
        self.is_next(owner, "next")
    }

    /// The type that the `next` of the type `owner` gives, if it has a `key` and a `value`. In `for a, b in tree.entries()`,
    /// `a` would be a number, and everybody who knows the loop over a map expects the key.
    fn pair_of_next(&self, owner: &str) -> Option<String> {
        let is_pair = |names: &mut dyn Iterator<Item = &str>| names.filter(|name| ["key", "value"].contains(name)).count() == 2;
        if let Some(sig) = self.registry.functions.get(&format!("{owner}.next")) {
            let Type::Optional(item) = &sig.return_type else { return None };
            let Type::Struct(name) = item.behind_pointers() else { return None };
            let def = self.registry.structs.get(name)?;
            return is_pair(&mut def.fields.iter().map(|(name, ..)| name.as_str())).then(|| item.to_string());
        }
        let decl = self.templates.functions.get(&self.method_template(owner, "next")?)?.decl;
        let TypeKind::Optional(item) = &decl.return_type.as_ref()?.kind else { return None };
        let name = item.item_name()?;
        let fields = match self.templates.types.get(name) {
            Some(Item::Struct(of)) => is_pair(&mut of.fields.iter().map(|field| field.name.name.as_str())),
            _ => is_pair(&mut self.registry.structs.get(name)?.fields.iter().map(|(name, ..)| name.as_str())),
        };
        fields.then(|| name.to_string())
    }

    /// The trait whose `impl` gives the type `owner` a `next` that would fit a `for` loop. A loop doesn't use it yet.
    pub(super) fn trait_with_next(&self, owner: &str) -> Option<&'a str> {
        let has_it = |i: &&'a ImplDef| i.functions.get("next").and_then(|name| self.is_next(owner, name)) == Some(true);
        self.impls_of(owner).find(has_it).map(|i| i.of_trait.as_str())
    }

    /// Whether the function that the type `owner` has under `name` fits a `for` loop.
    fn is_next(&self, owner: &str, name: &str) -> Option<bool> {
        if let Some(sig) = self.registry.functions.get(&format!("{owner}.{name}")) {
            let by_pointer = matches!(sig.params.as_slice(), [(_, Type::Ref { mutable: true, .. }, _)]);
            let gives_item = matches!(sig.return_type, Type::Optional(_)) && sig.error_type.is_none();
            return Some(sig.has_self && by_pointer && gives_item);
        }
        let template = self.templates.functions.get(&self.method_template(owner, name)?)?;
        let decl = template.decl;
        let by_pointer = |ty: &TypeExpr| matches!(ty.kind, TypeKind::Ref { mutable: true, .. });
        let gives_item = decl.return_type.as_ref().is_some_and(|ty| matches!(ty.kind, TypeKind::Optional(_)));
        let plain = decl.type_params.is_empty() && decl.error_type.is_none();
        Some(decl.has_self && decl.params.len() == 1 && by_pointer(&decl.params[0].ty) && gives_item && plain)
    }

    /// Makes sure that the functions are written out that showing a value of type `ty` at `span` calls.
    pub(super) fn use_strings(&mut self, ty: &Type, span: Span) {
        let registry = self.registry;
        for owner in registry.shown(ty) {
            if let Some(name) = registry.own_string(&owner) {
                self.use_by_itself(&owner, name, span);
            }
        }
    }

    /// Makes sure that the function `name` of the type `owner` is written out, because something at `span` uses it
    /// without a call: `==` uses `equals`, and `print` uses `string`.
    pub(super) fn use_by_itself(&mut self, owner: &str, name: &str, span: Span) {
        let Some((template, _)) = self.registry.instances.get(owner) else {
            return;
        };
        let key = format!("{owner}.{name}");
        if self.counts_in_limits(&Type::Struct(owner.to_string())) {
            self.findings.without_a_call.entry(key.clone()).or_insert(span);
        }
        if self.registry.functions.contains_key(&key) {
            self.findings.by_itself.insert(key);
        } else if !self.registry.refused.contains(&key) {
            let template = format!("{template}.{name}");
            // It isn't there if the `impl` lacks it. That is an error of its own.
            if !self.templates.functions.contains_key(&template) {
                return;
            }
            self.needs.push(Need::Function {
                template,
                owner: Some(owner.to_string()),
                args: Vec::new(),
                origin: Origin::mention(span),
            });
        }
    }

    /// Checks a function that is used as a value: `double`, `first[int]` or `first`, with the types
    /// written after it, if any. None if no function has this name. `whole` is the place of all of it.
    pub(super) fn check_function_value(
        &mut self,
        name: &Ident,
        written: Option<&[TypeExpr]>,
        expected: Option<&Type>,
        whole: Span,
    ) -> Option<ExprInfo> {
        if self.templates.functions.contains_key(&name.name) {
            if starts_task(&name.name) && written.is_none() {
                let gives_task = expected.and_then(|ty| ty.in_sum().as_fn()).filter(|f| f.return_type != Type::Void);
                let sig = match gives_task.and_then(|f| f.params.first()?.as_fn()) {
                    Some(f) => self.version_sig(&name.name, None, vec![results(f)], name, Origin::mention(name.span)),
                    // Nobody expects a task from it, so it starts a function without a result.
                    None => Some(self.hidden_form(&format!("{}_only", name.name), name.span)),
                };
                return Some(self.function_value(sig.as_ref(), expected, (name.span, whole)));
            }
            let sig = self.version_as_value(&name.name, None, written, expected, name);
            return Some(self.function_value(sig.as_ref(), expected, (name.span, whole)));
        }
        let built_in = |name: &str| format!("`{name}` is built in, so it can only be called");
        let is_built_in = is_builtin_function(&name.name) || [BUILTIN_ASSERT, REPLACE, SAME_PLACE].contains(&&*name.name);
        let (problem, code) = if is_built_in {
            (built_in(&name.name), "not-a-value")
        } else if let Some(sig) = self.registry.functions.get(&name.name).cloned() {
            if main_number(&name.name).is_some() {
                ("`main` cannot be used as a value".to_string(), "not-a-value")
            } else if written.is_some() {
                (not_generic(&name.name), "not-generic")
            } else {
                return Some(self.function_value(Some(&sig), expected, (name.span, whole)));
            }
        } else if matches!(name.name.as_str(), "assert" | "replace" | "same_place") {
            (built_in(&name.name), "not-a-value")
        } else {
            return None;
        };
        self.report(Diagnostic::error(problem, name.span).with_code(code));
        Some(ExprInfo::error())
    }

    /// Checks `User.new` or `User.is_empty` as a value, where `owner` is a struct or enum. None if it
    /// has no function called `member`. `whole` is the place of all of it.
    pub(super) fn check_member_value(
        &mut self,
        owner: &str,
        member: &Ident,
        written: Option<&[TypeExpr]>,
        expected: Option<&Type>,
        whole: Span,
    ) -> Option<ExprInfo> {
        let by_trait = match self.by_trait(owner, member) {
            Ok(found) => found,
            Err(problem) => {
                problem.into_iter().for_each(|found| self.report(*found));
                return Some(ExprInfo::error());
            }
        };
        self.use_function(owner, member, &by_trait);
        let member = match &by_trait {
            Some(found) => &found.name,
            None => member,
        };
        let template = self.method_template(owner, &member.name);
        let sig = self.registry.functions.get(&format!("{owner}.{}", member.name));
        if template.is_none() && sig.is_none() {
            return None;
        }
        let sig = sig.cloned();
        if by_trait.is_none()
            && let Some(problem) = self.private_function(owner, member)
        {
            self.report(problem);
        }
        let sig = match &template {
            Some(template) => self.version_as_value(template, Some(owner), written, expected, member),
            None if written.is_some() => {
                self.report(Diagnostic::error(not_generic(&member.name), member.span).with_code("not-generic"));
                None
            }
            None => sig,
        };
        Some(self.function_value(sig.as_ref(), expected, (member.span, whole)))
    }

    /// A function as a value. It gets the type that is expected of it, if it fits that one.
    /// `span` is the place of its name, and `whole` all of the expression.
    fn function_value(&mut self, sig: Option<&FnSig>, expected: Option<&Type>, (span, whole): (Span, Span)) -> ExprInfo {
        let Some(sig) = sig else {
            return ExprInfo::error();
        };
        self.findings.reached.push(sig.places.name);
        if self.registry.c_functions.contains(&sig.name) {
            let found = Diagnostic::error(format!("the C function `{}` can only be called", sig.name), span)
                .with_code("not-a-value")
                .with_help("write a function of Kraken that calls it, and use that one as the value");
            self.report(found);
            return ExprInfo::error();
        }
        if !self.registry.type_says_all(sig) {
            let name = &sig.name;
            let note = format!(
                "function types cannot express that `{name}` returns or stores a borrow into its `&mut` parameter"
            );
            let found = Diagnostic::error(format!("cannot use `{name}` as a function value"), span)
                .with_code("not-a-value")
                .with_note(note);
            self.report(found);
            return ExprInfo::error();
        }
        let own = Type::Fn(Box::new(FnType::new(sig)));
        let mut wanted = expected;
        while let Some(Type::Optional(inner)) = wanted {
            wanted = Some(inner);
        }
        if let Some(found) = wanted.and_then(|wanted| self.takes_fewer(sig, wanted, &own, (span, whole))) {
            self.report(found);
            return ExprInfo::error();
        }
        let wanted = wanted.filter(|ty| matches!(ty, Type::Fn(_)) && is_assignable(self.registry, ty, &own));
        ExprInfo::primitive(wanted.cloned().unwrap_or(own))
    }

    /// Picks the version of a generic struct or enum in `Stack.new`, where a function type is expected.
    /// None if it has no function called `member`.
    pub(super) fn owner_from_type(
        &mut self,
        template: &str,
        member: &Ident,
        expected: Option<&Type>,
        site: Span,
    ) -> Option<Option<String>> {
        let t = self.templates.functions.get(&format!("{template}.{}", member.name))?;
        let params = self.registry.generic_types[template].clone();
        let all: Vec<String> = params.iter().cloned().chain(t.decl.type_params.iter().map(|p| p.name.clone())).collect();
        let found = self.solve_from_type(t.decl, &all, expected);
        let types = self.all_found(template, &params, &found, &[], site, None);
        let full = types.and_then(|types| self.type_version(template, types, site));
        if let Some(full) = &full {
            self.findings.names.insert(site, full.clone());
        }
        Some(full)
    }

    /// Splits `first[int]` or `Stack[int].map[str]` into the function and the types after it, where it
    /// is a value and not a call.
    pub(super) fn split_value(&mut self, expr: &'a Expr) -> Option<(&'a Expr, Vec<TypeExpr>)> {
        let (inner, args) = bracket_types(expr)?;
        let function = match &inner.kind {
            ExprKind::Ident(name) if self.lookup_var(name).is_none() => name.clone(),
            ExprKind::Field { object, field } => format!("{}.{}", self.type_named_by(object)?, field.name),
            _ => return None,
        };
        if !self.registry.functions.contains_key(&function) && !self.templates.functions.contains_key(&function) {
            return None;
        }
        self.findings.type_args.insert(expr.span);
        Some((inner, args))
    }

    /// The name that a type was declared with, for `User`, `Stack` and `Stack[int]`.
    fn type_named_by(&self, expr: &Expr) -> Option<String> {
        let brackets = bracket_types(expr);
        let inner = brackets.as_ref().map_or(expr, |(inner, _)| inner);
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        if self.lookup_var(name).is_some() {
            return None;
        }
        if let Some(ty) = self.env.get(name) {
            return Some(self.registry.declared_name(&ty.to_string()).to_string());
        }
        let is_type = self.registry.is_type_name(name) || self.registry.generic_types.contains_key(name);
        is_type.then(|| name.clone())
    }

    /// True for `r.handlers`, where `handlers` is a field and there is no method with that name.
    pub(super) fn is_plain_field(&mut self, object: &'a Expr, name: &str) -> bool {
        if self.type_named_by(object).is_some() {
            return false;
        }
        let (ty, _) = self.type_of(object);
        let Some(owner) = TypeRegistry::named(&ty) else {
            return false;
        };
        self.is_only_a_field(owner, name)
    }

    /// The struct or enum that `object` is a value of, if it has no method called `name`.
    pub(super) fn type_without(&mut self, object: &'a Expr, name: &str) -> Option<String> {
        if self.type_named_by(object).is_some() {
            return None;
        }
        let (ty, _) = self.type_of(object);
        let owner = TypeRegistry::named(&ty)?;
        let is_method = name == "copy"
            || self.registry.functions.contains_key(&format!("{owner}.{name}"))
            || self.by_old_name(owner, name).is_some();
        (!is_method).then(|| owner.to_string())
    }

    /// True if the struct `owner` has a field called `name`, and no method.
    pub(super) fn is_only_a_field(&self, owner: &str, name: &str) -> bool {
        let is_method =
            self.registry.functions.contains_key(&format!("{owner}.{name}")) || self.method_template(owner, name).is_some();
        let def = self.registry.structs.get(owner);
        // Every type has a method `copy`.
        !is_method && name != "copy" && def.is_some_and(|def| def.fields.iter().any(|(n, _, _)| n == name))
    }

    /// The name that a method of `owner` is stored under in the generic declarations.
    pub(super) fn method_template(&self, owner: &str, method: &str) -> Option<String> {
        let template = self.registry.instances.get(owner).map_or(owner, |(t, _)| t);
        let key = format!("{template}.{method}");
        self.templates.functions.contains_key(&key).then_some(key)
    }

    /// Splits `first[int]` or `stack.map[str]` into the name being called and the types after it.
    pub(super) fn split_callee(&mut self, callee: &'a Expr) -> (&'a Expr, Option<Vec<TypeExpr>>) {
        let Some((inner, args)) = bracket_types(callee) else {
            return (callee, None);
        };
        let generic = match &inner.kind {
            ExprKind::Ident(name) => {
                self.lookup_var(name).is_none() && self.templates.functions.contains_key(name)
            }
            ExprKind::Field { object, field } => {
                let mut generic = self.templates.functions.values();
                let exists = generic.any(|t| {
                    t.decl.owner.is_some() && !t.decl.type_params.is_empty() && t.decl.name.name == field.name
                });
                // `r.handlers[i](x)` calls an item of a list.
                exists && !self.is_plain_field(object, &field.name)
            }
            _ => false,
        };
        if !generic {
            return (callee, None);
        }
        self.findings.type_args.insert(callee.span);
        (inner, Some(args))
    }

    /// True if copying is how the loop, `when` or `else` at `site` hands over a borrowed item. See
    /// `TypeRegistry::copies_item`.
    pub(super) fn copies_item(&mut self, ty: &Type, site: Span) -> bool {
        let open = match self.kind {
            BodyKind::Ordinary => false,
            BodyKind::Version => !self.registry.settled_sites.contains(&site),
            BodyKind::Alone => self.registry.copying_is_open(ty),
        };
        if open {
            self.findings.open_sites.insert(site);
        } else if self.kind == BodyKind::Alone {
            self.findings.settled_sites.insert(site);
        }
        !open && self.registry.is_auto_copy(ty)
    }
}
