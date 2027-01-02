use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write};
use std::sync::{Arc, OnceLock};

use crate::span::{Diagnostic, Span};
use crate::token::{FloatSuffix, IntSuffix};

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// Only in effect for the file they are written in.
    pub imports: Vec<Import>,
    pub items: Vec<Item>,
    /// Every length in the items that is made of constants, for the checker.
    pub lengths: Vec<Arc<ConstLen>>,
    /// Where each file starts, for a program that is put together from all its files.
    pub file_starts: Vec<usize>,
    /// Where a name ends that is another one because of an `as`: `Settings` with `import { Opts as Settings }`, and
    /// `web.Opts` with `import "net" as web`.
    pub renamed: HashSet<usize>,
    /// Functions of the library that take a `Json` now, and took its text before. For the place of the name of each one,
    /// this is the function that takes the text. See `names::goes_to`.
    pub text_goes_to: HashMap<usize, String>,
    /// The functions of the standard library that nothing in the program leads to (see `names::left_out`). `None` if all of
    /// them have to be checked.
    pub left_out: Option<HashSet<Span>>,
}

/// `import "net/http" as web`, `import Client from "http"` or
/// `import { Client as HttpClient, Headers } from "http"`.
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// The path without its quotes.
    pub path: Ident,
    pub kind: ImportKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ImportKind {
    /// The whole module, under its own name or another one.
    Module { alias: Option<Ident> },
    /// Some of its items. `braces` is true if they are written in `{ }`.
    Names { names: Vec<ImportName>, braces: bool },
}

/// `Client`, or `Client as HttpClient`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportName {
    pub name: Ident,
    pub alias: Option<Ident>,
}

impl ImportName {
    /// The name that the file uses for it.
    #[allow(dead_code)]
    pub fn local(&self) -> &Ident {
        self.alias.as_ref().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

impl Ident {
    pub fn new(name: impl Into<String>, span: Span) -> Self {
        Self {
            name: name.into(),
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
// A program has few items, so their size matters less than keeping them simple to match on.
#[allow(clippy::large_enum_variant)]
pub enum Item {
    Struct(StructDecl),
    Enum(EnumDecl),
    Fn(FnDecl),
    Const(ConstDecl),
    Test(TestDecl),
    Extern(ExternDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
}

/// The name of the type that a trait is written for, inside the trait.
pub const SELF: &str = "Self";

/// `trait Shape { fn area(&self) -> float }`.
#[derive(Debug, Clone, PartialEq)]
pub struct TraitDecl {
    pub is_pub: bool,
    pub name: Ident,
    /// The `X` in `trait From[X]`. Only a trait of the language can have one (see `names::open_traits`).
    pub type_params: Vec<Ident>,
    /// The type of `self` is `Self`. Only some have a body (see `FnDecl::has_body`).
    pub functions: Vec<FnDecl>,
    /// The files that can call its functions on a value: those of its module, and those that import it.
    /// None if the program is a single file.
    pub seen_in: Option<Vec<Span>>,
    pub span: Span,
}

/// The traits that types must have, each with the place of its type parameter in `type_params`. For
/// `[T: Shape + Debug]` these are two, both with 0.
pub type TypeLimits = Vec<(usize, TypeExpr)>;

/// `impl Shape for Circle { ... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImplDecl {
    /// `Shape` or `shapes.Shape`.
    pub of_trait: TypeExpr,
    /// `Circle`, `geo.Circle`, `int`, or `Pair[T]`.
    pub ty: TypeExpr,
    /// The `T` in `Pair[T]`.
    pub type_params: Vec<Ident>,
    /// The `Shape` in `Pair[T: Shape]`.
    pub type_limits: TypeLimits,
    pub functions: Vec<FnDecl>,
    /// Whether there is a `Self` in them.
    pub has_self_type: bool,
    /// The path of the module that it is written in. Empty for the one of the opened file.
    pub module: String,
    pub span: Span,
}

impl ImplDecl {
    /// The name of the type, without its type parameters. None if only something else can stand there.
    pub fn type_name(&self) -> Option<&str> {
        self.ty.item_name()
    }

    pub fn trait_name(&self) -> Option<&str> {
        self.of_trait.item_name()
    }

    /// `impl Shape for Circle`.
    pub fn head(&self) -> Span {
        Span::new(self.span.start, self.ty.span.end)
    }

    /// Gives every `self` the type that is written after `for`, also if that is `geo.Circle` or `int`.
    pub fn set_self_type(&mut self) {
        self.functions.iter_mut().for_each(|f| f.set_self_type(&self.ty.kind));
    }

    /// Writes this type in place of every `Self`.
    pub fn replace_self(&mut self) {
        if std::mem::take(&mut self.has_self_type) {
            crate::checker::replace_self(&mut self.functions, &self.ty);
        }
    }
}

/// `extern "C" from "sqlite3.h" { ... }`. What is `pub` in it can be used
/// in other files too, and the rest only in the same file.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternDecl {
    pub header: Ident,
    /// `Item::Fn` and `Item::Struct`, both without a body.
    pub items: Vec<Item>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestDecl {
    pub name: Ident,
    pub body: Block,
    pub span: Span,
}

impl TestDecl {
    /// Synthetic function name for checking and lowering this test (`test#0`, `test#1`, ...).
    /// `#` cannot appear in user identifiers, so it never collides with user functions.
    pub fn fn_key(index: usize) -> String {
        format!("test#{index}")
    }

    pub fn as_fn(&self, index: usize) -> FnDecl {
        FnDecl {
            is_pub: false,
            is_auto: false,
            name: Ident::new(Self::fn_key(index), self.name.span),
            type_params: Vec::new(),
            type_limits: Vec::new(),
            type_defaults: Vec::new(),
            owner: None,
            has_self: false,
            params: Vec::new(),
            return_type: None,
            return_from: Vec::new(),
            error_type: None,
            error_from: Vec::new(),
            body: self.body.clone(),
            is_c: false,
            span: self.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDecl {
    pub is_pub: bool,
    pub name: Ident,
    pub ty: Option<TypeExpr>,
    /// Nothing for a constant of C: only its header knows the value.
    pub value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDecl {
    pub is_pub: bool,
    pub name: Ident,
    /// The `T` in `struct Stack[T]`.
    pub type_params: Vec<Ident>,
    /// The `Shape` in `struct Stack[T: Shape]`.
    pub type_limits: TypeLimits,
    pub fields: Vec<Field>,
    /// Functions written inside the declaration, after the fields.
    pub methods: Vec<FnDecl>,
    pub span: Span,
    /// Set for a struct inside `extern "C"`.
    pub c: Option<CStruct>,
}

/// What only a struct of C has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CStruct {
    /// It is written with `{ .. }`. Without that, only C knows what is in it.
    pub has_fields: bool,
    /// `union`: all fields are in the same place.
    pub is_union: bool,
    /// The `..` at the end: C has more fields than these.
    pub more: Option<Span>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub is_pub: bool,
    pub name: Ident,
    pub ty: TypeExpr,
    /// `port: int = 8080`: what this is if nobody says it where the struct is made.
    pub default: Option<Box<Expr>>,
    /// Without the default value.
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub is_pub: bool,
    pub name: Ident,
    /// The `K` and `V` in `enum Tree[K, V]`.
    pub type_params: Vec<Ident>,
    /// The `Shape` in `enum Tree[K: Shape, V]`.
    pub type_limits: TypeLimits,
    pub variants: Vec<EnumVariant>,
    /// Functions written inside the declaration, after the variants.
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: Ident,
    pub fields: Vec<VariantField>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantField {
    pub name: Option<Ident>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub is_pub: bool,
    /// `auto fn close(self)`: it runs by itself when its value goes away.
    pub is_auto: bool,
    pub name: Ident,
    /// The `T` in `fn first[T](...)`. A method can also use the ones of its type.
    pub type_params: Vec<Ident>,
    /// The `Shape` in `fn total[T: Shape](...)`.
    pub type_limits: TypeLimits,
    /// The `Json` in `fn parse[T = Json](...)`, with the place of its parameter in `type_params`. It counts if
    /// nothing else decides the type.
    pub type_defaults: Vec<(usize, TypeExpr)>,
    /// The struct or enum this function is written inside, if any.
    pub owner: Option<String>,
    /// True if the first parameter is `self`, `&self` or `&mut self`.
    pub has_self: bool,
    pub params: Vec<Param>,
    pub return_type: Option<TypeExpr>,
    /// `-> &str from a, b`: the parameters the result may borrow from.
    pub return_from: Vec<FromPath>,
    pub error_type: Option<TypeExpr>,
    /// `fails &str from a`: the parameters the error may borrow from.
    pub error_from: Vec<FromPath>,
    pub body: Block,
    /// It is written in C, and has no body here.
    pub is_c: bool,
    pub span: Span,
}

/// One source after `from`: a parameter, or a field of one (`p.text`).
#[derive(Debug, Clone, PartialEq)]
pub struct FromPath {
    pub param: Ident,
    pub fields: Vec<Ident>,
    pub span: Span,
}

impl fmt::Display for FromPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.param.name)?;
        for field in &self.fields {
            write!(f, ".{}", field.name)?;
        }
        Ok(())
    }
}

impl FnDecl {
    /// The name this function is stored under: `rename`, or `User.rename` inside `struct User`.
    /// The `.` can't appear in a name, so the two never clash.
    pub fn key(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{owner}.{}", self.name.name),
            None => self.name.name.clone(),
        }
    }
}

impl Item {
    /// Every function that is written in this item, also the ones in a trait. Those don't all have a body, and no type
    /// has them under their name.
    pub fn written_functions(&self) -> &[FnDecl] {
        match self {
            Item::Trait(t) => &t.functions,
            _ => self.functions(),
        }
    }

    /// Every function with code in this item: the function itself, or the methods of a type or an `impl`.
    pub fn functions(&self) -> &[FnDecl] {
        match self {
            Item::Struct(s) => &s.methods,
            Item::Enum(e) => &e.methods,
            Item::Fn(f) => std::slice::from_ref(f),
            Item::Impl(i) => &i.functions,
            // The functions of a trait have no code.
            Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) => &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeExpr,
    /// `out: &mut [&str] from a`: the parameters whose borrows this function may store in `out`.
    pub from: Vec<FromPath>,
    /// `port: int = 8080`: what this is in a call that leaves it out.
    pub default: Option<Box<Expr>>,
    /// Without the default value.
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    Named(String),
    /// `Stack[int]` or `Pair[int, str]`.
    Generic {
        name: Ident,
        args: Vec<TypeExpr>,
    },
    /// `http.Client` or `http.Stack[int]`. `item` is a `Named` or a `Generic`.
    Qualified {
        module: Ident,
        item: Box<TypeExpr>,
    },
    List(Box<TypeExpr>),
    Array {
        elem: Box<TypeExpr>,
        len: ArrayLen,
    },
    Map(Box<TypeExpr>, Box<TypeExpr>),
    Ref {
        mutable: bool,
        inner: Box<TypeExpr>,
    },
    /// `*T` or `*mut T`, a pointer that C uses.
    CPtr {
        mutable: bool,
        inner: Box<TypeExpr>,
    },
    Optional(Box<TypeExpr>),
    /// `int fails str`, what a function gives that can fail. Only the type of a task has it: `sync.Task[int fails str]`.
    Fails {
        ok: Box<TypeExpr>,
        err: Box<TypeExpr>,
    },
    Fn(Box<FnTypeExpr>),
    /// `clicked.data` in the declaration of a C function: the `void *` that belongs to its parameter `clicked`, a function.
    /// It stands for a parameter of its own, and for the one that `clicked` gets. And `clicked.free` is the function with
    /// which C frees it. It is rare, so it has boxes: without them, every expression in a program would be larger.
    CPart {
        of: Box<Ident>,
        part: Box<Ident>,
    },
}

/// The length of an array, in a type or in `[0; 16]`.
#[derive(Debug, Clone, PartialEq)]
pub enum ArrayLen {
    Number(usize),
    /// All copies of generic code share it, so it is worked out once, and a mistake in it is reported once.
    Constant(Arc<ConstLen>),
}

/// A length made of constants, as in `[0; SIZE * 2]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ConstLen {
    pub expr: Expr,
    /// Written by the checker. None inside if it has a mistake.
    value: OnceLock<Option<usize>>,
}

/// The most items that an array can have.
pub const MAX_ARRAY_LEN: usize = 16_777_216;

pub fn array_too_long(len: u128, span: Span) -> Diagnostic {
    Diagnostic::error(format!("array length `{len}` exceeds the maximum size of {MAX_ARRAY_LEN}"), span)
}

impl ArrayLen {
    /// None if it has a mistake, or if the checker didn't work it out yet.
    pub fn get(&self) -> Option<usize> {
        match self {
            Self::Number(len) => Some(*len),
            Self::Constant(len) => len.value()?,
        }
    }

    /// The length in a program without mistakes.
    pub fn checked(&self) -> usize {
        self.get().expect("the checker works out every length")
    }
}

impl ConstLen {
    pub fn new(expr: Expr) -> Self {
        Self { expr, value: OnceLock::new() }
    }

    /// Forgets what it is in another program, where the constants can be different.
    pub fn reset(&mut self) {
        self.value = OnceLock::new();
    }

    /// None if the checker didn't work it out yet.
    pub fn value(&self) -> Option<Option<usize>> {
        self.value.get().copied()
    }

    pub fn set(&self, len: Option<usize>) {
        // Already there if the length needs itself, and that was reported.
        let _ = self.value.set(len);
    }
}

impl fmt::Display for ArrayLen {
    /// The number, or the constants if the checker didn't work it out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self, self.get()) {
            (Self::Constant(len), None) => write!(f, "{}", fmt_len(&len.expr)),
            (_, len) => write!(f, "{}", len.unwrap_or(0)),
        }
    }
}

/// `SIZE * 2`, with `...` for what is rare in a length.
pub fn fmt_len(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Literal(Literal::Int { value, .. }) => value.to_string(),
        ExprKind::Ident(name) => name.clone(),
        ExprKind::Field { object, field } => format!("{}.{}", fmt_len(object), field.name),
        ExprKind::Index { object, index } => format!("{}[{}]", fmt_len(object), fmt_len(index)),
        ExprKind::Binary { op, left, right } => fmt_binary(*op, left, right, fmt_len),
        _ => "...".to_string(),
    }
}

/// `left op right`, with brackets around a part unless it is clear that it comes first.
fn fmt_binary(op: BinaryOp, left: &Expr, right: &Expr, show: fn(&Expr) -> String) -> String {
    let strength = |op: BinaryOp| match op {
        BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => 2,
        BinaryOp::Add | BinaryOp::Sub => 1,
        _ => 0,
    };
    let part = |part: &Expr, least: i32| match part.kind {
        ExprKind::Binary { op, .. } if strength(op) < least.max(1) => format!("({})", show(part)),
        _ => show(part),
    };
    let own = strength(op);
    format!("{} {} {}", part(left, own), op.as_str(), part(right, own + 1))
}

/// `fn(names: &[str], key: &str) -> &str from names`. What follows the `)` always belongs to the
/// nearest function type, so an optional one is `(fn(int) -> int)?`.
#[derive(Debug, Clone, PartialEq)]
pub struct FnTypeExpr {
    pub params: Vec<FnTypeParam>,
    pub return_type: Option<TypeExpr>,
    pub return_from: Vec<FromPath>,
    pub error_type: Option<TypeExpr>,
    pub error_from: Vec<FromPath>,
    /// Whether it is written right behind a `&`, as in `&fn(int) -> bool`. That is what a closure with variables fits. In
    /// `&(fn(int) -> bool)`, it is an ordinary function in a variable.
    pub is_closure: bool,
}

impl TypeExpr {
    /// Whether it is `clicked.data`, which C gets and the program doesn't write.
    pub fn is_c_part(&self) -> bool {
        matches!(self.kind, TypeKind::CPart { .. })
    }

    /// The name of a struct, enum or trait: `Stack` for `Stack[int]`, and `Client` for `http.Client`.
    pub fn item_name(&self) -> Option<&str> {
        match &self.kind {
            TypeKind::Named(name) => Some(name),
            TypeKind::Generic { name, .. } => Some(&name.name),
            TypeKind::Qualified { item, .. } => item.item_name(),
            _ => None,
        }
    }

    /// The `Pair[T]` in `geo.Pair[T]`.
    pub fn behind_module(&self) -> &TypeExpr {
        match &self.kind {
            TypeKind::Qualified { item, .. } => item,
            _ => self,
        }
    }

    /// The types directly inside it.
    pub fn parts(&self) -> Vec<&TypeExpr> {
        match &self.kind {
            TypeKind::Named(_) | TypeKind::CPart { .. } => Vec::new(),
            TypeKind::Generic { args, .. } => args.iter().collect(),
            TypeKind::Qualified { item, .. } => item.parts(),
            TypeKind::List(inner)
            | TypeKind::Array { elem: inner, .. }
            | TypeKind::Ref { inner, .. }
            | TypeKind::CPtr { inner, .. }
            | TypeKind::Optional(inner) => vec![&**inner],
            TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => vec![&**k, &**v],
            TypeKind::Fn(f) => f.types().collect(),
        }
    }

    /// Writes `new` in place of every `Self` in it.
    pub fn replace_self(&mut self, new: &TypeKind) {
        if let TypeKind::Named(name) = &self.kind {
            if name == SELF {
                self.kind = new.clone();
            }
            return;
        }
        self.parts_mut().into_iter().for_each(|part| part.replace_self(new));
    }

    /// Writes `new` in place of every type `param`.
    pub fn replace(&mut self, param: &str, new: &TypeExpr) {
        if let TypeKind::Named(name) = &self.kind {
            if name == param {
                *self = new.clone();
            }
            return;
        }
        self.parts_mut().into_iter().for_each(|part| part.replace(param, new));
    }

    /// The types that it is made of.
    fn parts_mut(&mut self) -> Vec<&mut TypeExpr> {
        match &mut self.kind {
            TypeKind::Named(_) | TypeKind::CPart { .. } => Vec::new(),
            TypeKind::Generic { args, .. } => args.iter_mut().collect(),
            TypeKind::Qualified { item, .. } => vec![item],
            TypeKind::List(inner)
            | TypeKind::Array { elem: inner, .. }
            | TypeKind::Ref { inner, .. }
            | TypeKind::CPtr { inner, .. }
            | TypeKind::Optional(inner) => vec![inner],
            TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => vec![k, v],
            TypeKind::Fn(f) => f.types_mut().collect(),
        }
    }

    /// True if there is a `Self` in it.
    pub fn mentions_self(&self) -> bool {
        self.mentions(SELF)
    }

    /// True if the name `param` stands somewhere in it.
    pub fn mentions(&self, param: &str) -> bool {
        matches!(&self.kind, TypeKind::Named(name) if name == param) || self.parts().iter().any(|p| p.mentions(param))
    }

    /// True if there is a `Self` in it that isn't behind a pointer.
    pub fn holds_self(&self) -> bool {
        match &self.kind {
            TypeKind::Named(name) => name == SELF,
            TypeKind::Ref { .. } | TypeKind::CPtr { .. } | TypeKind::Fn(_) => false,
            _ => self.parts().iter().any(|p| p.holds_self()),
        }
    }
}

impl FnTypeExpr {
    /// The types it is made of.
    pub fn types(&self) -> impl Iterator<Item = &TypeExpr> {
        let results = self.return_type.iter().chain(&self.error_type);
        self.params.iter().map(|p| &p.ty).chain(results)
    }

    pub fn types_mut(&mut self) -> impl Iterator<Item = &mut TypeExpr> {
        let results = self.return_type.iter_mut().chain(&mut self.error_type);
        self.params.iter_mut().map(|p| &mut p.ty).chain(results)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnTypeParam {
    /// Only there for `from`. Either all parameters have a name, or none.
    pub name: Option<Ident>,
    pub ty: TypeExpr,
    pub from: Vec<FromPath>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

impl Block {
    /// The two parts of a block that is written as `if let x = f(); x < 50 { .. }`.
    pub fn if_let(&self) -> Option<(&Stmt, &Expr)> {
        if_let(&self.stmts)
    }
}

/// The `let` and the `if` of `if let x = f(); x < 50 { .. }`. For the parser, this is a block with both of
/// them: `{ let x = f(); if x < 50 { .. } }`. Only in the short form, the `if` starts with its condition.
pub fn if_let(stmts: &[Stmt]) -> Option<(&Stmt, &Expr)> {
    let [first, Stmt { kind: StmtKind::Expr { expr, .. }, .. }] = stmts else {
        return None;
    };
    let ExprKind::If { cond, .. } = &expr.kind else {
        return None;
    };
    (expr.span.start == cond.span.start).then_some((first, expr))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let {
        mutable: bool,
        name: Ident,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Return(Option<Expr>),
    Fail(Expr),
    Break,
    Continue,
    While {
        cond: Expr,
        body: Block,
    },
    For {
        binding: Ident,
        /// The second name in `for key, value in &map`.
        value: Option<Ident>,
        iter: Expr,
        body: Block,
    },
    Expr {
        expr: Expr,
        has_semi: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    RemAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    ShlAssign,
    ShrAssign,
}

impl AssignOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assign => "=",
            Self::AddAssign => "+=",
            Self::SubAssign => "-=",
            Self::MulAssign => "*=",
            Self::DivAssign => "/=",
            Self::RemAssign => "%=",
            Self::BitAndAssign => "&=",
            Self::BitOrAssign => "|=",
            Self::BitXorAssign => "^=",
            Self::ShlAssign => "<<=",
            Self::ShrAssign => ">>=",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    /// True for the word `true` itself, as in `while true`.
    pub fn is_true(&self) -> bool {
        matches!(self.kind, ExprKind::Literal(Literal::Bool(true)))
    }

    /// True for a part of a list or a text, like `xs[a..b]`.
    pub fn is_part(&self) -> bool {
        matches!(&self.kind, ExprKind::Index { index, .. } if matches!(index.kind, ExprKind::Range { .. }))
    }

    /// The type that `self as ty` gives `self` from the start: a decimal literal becomes an `f32` in one step,
    /// not by way of `f64`.
    pub fn cast_expects<T>(&self, ty: T) -> Option<T> {
        match &self.kind {
            ExprKind::Literal(Literal::Float { suffix: None, .. }) => Some(ty),
            ExprKind::Unary { op: UnaryOp::Neg, expr } => expr.cast_expects(ty),
            _ => None,
        }
    }

    /// The `b` of `a else b`.
    pub fn name_after_else(&self) -> Option<&str> {
        match &self.kind {
            ExprKind::ElseValue { fallback, .. } => match &fallback.kind {
                ExprKind::Ident(name) => Some(name),
                _ => None,
            },
            _ => None,
        }
    }

    /// The block of `let x = value else { .. }`, if this is what comes after the `=`. New values made for `value` are
    /// closed before it. With `else e { .. }`, `e` can point into them, so they stay until the block is done.
    pub fn let_else_block(&self) -> Option<&Block> {
        match &self.kind {
            ExprKind::ElseBlock { binding: None, block, .. } => Some(block),
            _ => None,
        }
    }

    /// The `x` of `&x`.
    pub fn behind_ref(&self) -> Option<&Expr> {
        match &self.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr } => Some(expr),
            _ => None,
        }
    }

    /// How a short expression without calls is written, for a message that repeats it.
    pub fn short_text(&self) -> Option<String> {
        match &self.kind {
            ExprKind::Ident(name) => Some(name.clone()),
            ExprKind::Field { object, field } => Some(format!("{}.{}", object.short_text()?, field.name)),
            ExprKind::Index { object, index } => Some(format!("{}[{}]", object.short_text()?, index.short_text()?)),
            ExprKind::Literal(Literal::Int { value, suffix: None }) => Some(value.to_string()),
            ExprKind::Literal(Literal::Str(text)) => plain_text(text).map(|text| format!("\"{text}\"")),
            _ => None,
        }
    }
}

/// How a default value is written: `8080` or `Retry(times: 3)`. `...` for a part that can't be in one, which is reported.
pub fn value_text(value: &Expr) -> String {
    let all = |items: &[Expr]| items.iter().map(value_text).collect::<Vec<_>>().join(", ");
    match &value.kind {
        ExprKind::Literal(literal) => fmt_literal(literal),
        ExprKind::Format(parts) => match &parts[..] {
            [] => "\"\"".to_string(),
            [FormatPart::Text(text)] => format!("{text:?}"),
            _ => "...".to_string(),
        },
        ExprKind::Ident(name) => name.rsplit("::").next().unwrap_or(name).to_string(),
        ExprKind::List(items) => format!("[{}]", all(items)),
        ExprKind::ArrayRepeat { value, len } => {
            let len = match len {
                ArrayLen::Number(len) => len.to_string(),
                ArrayLen::Constant(len) => fmt_len(&len.expr),
            };
            format!("[{}; {len}]", value_text(value))
        }
        ExprKind::Map(entries) if entries.is_empty() => "[:]".to_string(),
        ExprKind::Map(entries) => {
            let entry = |(key, value): &(Expr, Expr)| format!("{}: {}", value_text(key), value_text(value));
            format!("[{}]", entries.iter().map(entry).collect::<Vec<_>>().join(", "))
        }
        ExprKind::Unary { op, expr } => match expr.kind {
            ExprKind::Binary { .. } => format!("{}({})", op.as_str(), value_text(expr)),
            _ => format!("{}{}", op.as_str(), value_text(expr)),
        },
        ExprKind::Binary { left, op, right } => fmt_binary(*op, left, right, value_text),
        ExprKind::Field { object, field } => format!("{}.{}", value_text(object), field.name),
        ExprKind::Index { object, index } => format!("{}[{}]", value_text(object), value_text(index)),
        ExprKind::TypeArgs { object, args } => {
            format!("{}[{}]", value_text(object), args.iter().map(fmt_type).collect::<Vec<_>>().join(", "))
        }
        ExprKind::Call { callee, args } => {
            let arg = |arg: &CallArg| match &arg.name {
                Some(name) => format!("{}: {}", name.name, value_text(&arg.value)),
                None => value_text(&arg.value),
            };
            format!("{}({})", value_text(callee), args.iter().map(arg).collect::<Vec<_>>().join(", "))
        }
        _ => "...".to_string(),
    }
}

/// A short text that looks the same in quotes, also in formatted text.
pub fn plain_text(text: &str) -> Option<&str> {
    let is_special = |c: char| c.is_control() || "\\\"{}`".contains(c);
    (text.len() <= 40 && !text.contains(is_special)).then_some(text)
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Literal(Literal),
    /// `f"{name} is {age}"`
    Format(Vec<FormatPart>),
    Ident(String),
    List(Vec<Expr>),
    ArrayRepeat {
        value: Box<Expr>,
        len: ArrayLen,
    },
    Map(Vec<(Expr, Expr)>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        left: Box<Expr>,
        op: BinaryOp,
        right: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    /// `a..b`, or `a..=b` with the last value. Only an index can leave out an end, as in `xs[1..]`.
    Range {
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        with_last: bool,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    /// The `let x = value` of `if let x = value { .. }`, which is true if there is a value. It is only ever the
    /// condition of an `if`, and `x` is only there in the first block.
    Let {
        mutable: bool,
        name: Ident,
        ty: Option<Box<TypeExpr>>,
        value: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_branch: Block,
        else_branch: Option<Box<ElseBranch>>,
    },
    When {
        scrutinee: Box<Expr>,
        arms: Vec<WhenArm>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<CallArg>,
    },
    Field {
        object: Box<Expr>,
        field: Ident,
    },
    /// `rows[i]`. It can also give one type to something generic, as in `Stack[int].new()`: only the
    /// checker can tell the two apart.
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    /// `Pair[int, str]` or `Stack[int?]`: types that can't be read as an index.
    TypeArgs {
        object: Box<Expr>,
        args: Vec<TypeExpr>,
    },
    Try(Box<Expr>),
    ElseValue {
        expr: Box<Expr>,
        fallback: Box<Expr>,
    },
    ElseBlock {
        expr: Box<Expr>,
        binding: Option<Ident>,
        block: Block,
    },
    Block(Block),
    Closure(Box<Closure>),
}

/// `|x| x * 2`: a function without a name, which can use the variables around it. A body without `{ }` is a block with
/// that one statement.
#[derive(Debug, Clone, PartialEq)]
pub struct Closure {
    pub params: Vec<ClosureParam>,
    pub body: Block,
    /// Whether the body stands in `{ }`.
    pub is_block: bool,
    /// What it takes along, if it owns what it uses from outside. The checker writes this. After that, the names in here
    /// stand for these places in the body.
    pub taken: Vec<Taken>,
}

/// A place outside of a closure that moves into it, or is copied into it: `user.name`.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    /// `user.name`, too. No variable that somebody writes has a name with a dot.
    pub name: String,
    pub place: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosureParam {
    pub name: Ident,
    /// Without one, the type comes from the function that the closure is given to.
    pub ty: Option<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FormatPart {
    Text(String),
    Value {
        expr: Expr,
        spec: Option<(FormatSpec, Span)>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatSpec {
    /// `:.N` — fixed-point float precision (`0..=15`).
    FloatPrecision(u8),
    /// `:0W` — zero-padded decimal integer (`width` in `1..=64`).
    ZeroPadDec(u8),
    /// `:x`, `:X`, `:0Wx`, `:0WX` — hexadecimal integer (optional zero-pad width `1..=64`).
    Hex { upper: bool, zero_width: u8 },
}

impl FormatSpec {
    /// Parses the text after `:` in `{expr:spec}`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.is_empty() {
            return Err("empty format specifier".to_string());
        }
        if let Some(rest) = raw.strip_prefix('.') {
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!(
                    "invalid format specifier `{raw}` (expected `:.N`, `:x`, `:X`, `:0W`, `:0Wx`, or `:0WX`)"
                ));
            }
            let prec = rest
                .parse::<u32>()
                .ok()
                .filter(|&n| n <= 15)
                .ok_or_else(|| format!("float precision `{rest}` is too large (maximum is 15)"))?;
            return Ok(Self::FloatPrecision(prec as u8));
        }
        if raw == "x" {
            return Ok(Self::Hex {
                upper: false,
                zero_width: 0,
            });
        }
        if raw == "X" {
            return Ok(Self::Hex {
                upper: true,
                zero_width: 0,
            });
        }
        if let Some(rest) = raw.strip_prefix('0') {
            if rest.is_empty() {
                return Err(
                    "invalid format specifier `0` (expected a width after `0`, such as `:04`)"
                        .to_string(),
                );
            }
            let (digits, hex_upper) = if let Some(d) = rest.strip_suffix('x') {
                (d, Some(false))
            } else if let Some(d) = rest.strip_suffix('X') {
                (d, Some(true))
            } else {
                (rest, None)
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!(
                    "invalid format specifier `{raw}` (expected `:.N`, `:x`, `:X`, `:0W`, `:0Wx`, or `:0WX`)"
                ));
            }
            let width = digits
                .parse::<u32>()
                .ok()
                .filter(|&w| (1..=64).contains(&w))
                .ok_or_else(|| "zero-pad width must be between 1 and 64".to_string())?;
            return Ok(match hex_upper {
                Some(upper) => Self::Hex {
                    upper,
                    zero_width: width as u8,
                },
                None => Self::ZeroPadDec(width as u8),
            });
        }
        Err(format!(
            "invalid format specifier `{raw}` (expected `:.N`, `:x`, `:X`, `:0W`, `:0Wx`, or `:0WX`)"
        ))
    }
}

impl fmt::Display for FormatSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::FloatPrecision(n) => write!(f, ":.{n}"),
            Self::ZeroPadDec(w) => write!(f, ":0{w}"),
            Self::Hex {
                upper,
                zero_width: 0,
            } => write!(f, ":{}", if upper { 'X' } else { 'x' }),
            Self::Hex { upper, zero_width } => {
                write!(f, ":0{zero_width}{}", if upper { 'X' } else { 'x' })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ElseBranch {
    If(Expr),
    Block(Block),
    /// `else err { .. }` after `if let x = f() { .. }`. With `else _ { .. }`, the error doesn't matter.
    Named(Ident, Block),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallArg {
    pub name: Option<Ident>,
    pub value: Expr,
    pub span: Span,
}

impl CallArg {
    /// The `..` at the end of `SDL_Event(..)`: all other fields are zero. Only a struct of C can have it.
    pub fn is_rest(&self) -> bool {
        self.name.is_none() && matches!(self.value.kind, ExprKind::Range { start: None, end: None, .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WhenArm {
    pub pattern: Pattern,
    /// The `2` and the `3` in `1 | 2 | 3 { ... }`. None of them is `_`.
    pub others: Vec<Pattern>,
    pub body: Block,
    pub span: Span,
}

impl WhenArm {
    pub fn patterns(&self) -> impl Iterator<Item = &Pattern> {
        std::iter::once(&self.pattern).chain(&self.others)
    }

    /// True if the arm takes something out of an enum that is matched by value. The other arms leave the value where it
    /// is. `field_moves` says if the field of a variant with this number moves when it gets a name.
    pub fn takes(&self, field_moves: impl Fn(&str, usize) -> bool) -> bool {
        self.patterns().any(|pattern| match pattern {
            Pattern::Variant { name, bindings, .. } => {
                bindings.iter().enumerate().any(|(i, b)| b.name != "_" && field_moves(&name.name, i))
            }
            _ => false,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    Literal {
        neg: bool,
        lit: Literal,
        span: Span,
    },
    /// `'0'..='9'`, or `200..300` without the last value. Each end is a literal or the name of a constant.
    Range {
        start: Box<Pattern>,
        end: Box<Pattern>,
        with_last: bool,
        span: Span,
    },
    Variant {
        /// The `http` in `http.Status.Ok`.
        module: Option<Box<Ident>>,
        /// The `Status` in `Status.Ok`.
        qualifier: Option<Ident>,
        name: Ident,
        bindings: Vec<Ident>,
        /// The full name of a constant with this name, if that isn't just `name`. See `Pattern::constant`.
        constant: Option<Box<str>>,
        span: Span,
    },
}

impl Pattern {
    pub fn span(&self) -> Span {
        match self {
            Pattern::Wildcard(span)
            | Pattern::Literal { span, .. }
            | Pattern::Range { span, .. }
            | Pattern::Variant { span, .. } => *span,
        }
    }

    /// The full name of the constant that this is, unless the `when` is about an enum. There may be no such constant.
    pub fn constant(&self) -> Option<&str> {
        match self {
            Pattern::Variant { constant: Some(name), .. } => Some(name),
            Pattern::Variant { qualifier: None, name, bindings, .. } if bindings.is_empty() => Some(&name.name),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Int {
        value: u128,
        suffix: Option<IntSuffix>,
    },
    Float {
        value: f64,
        /// The nearest `f32` to the number in the source. It isn't always `value as f32`, which rounds twice.
        single: f32,
        suffix: Option<FloatSuffix>,
    },
    Char(char),
    Str(String),
    Bool(bool),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,    // -x
    Not,    // !x
    BitNot, // ~x
    Deref,  // *p
    Ref,    // &x
    RefMut, // &mut x
}

impl UnaryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Neg => "-",
            Self::Not => "!",
            Self::BitNot => "~",
            Self::Deref => "*",
            Self::Ref => "&",
            Self::RefMut => "&mut ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
}

impl BinaryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Eq => "==",
            Self::NotEq => "!=",
            Self::Lt => "<",
            Self::LtEq => "<=",
            Self::Gt => ">",
            Self::GtEq => ">=",
            Self::And => "&&",
            Self::Or => "||",
        }
    }
}

impl Program {
    /// Renders a readable indented tree view of the AST for `kraken ast`.
    pub fn format_tree(&self) -> String {
        let mut out = String::new();
        writeln!(out, "Program ({} items)", self.items.len()).unwrap();
        for import in &self.imports {
            let alias = |a: &Option<Ident>| a.as_ref().map_or(String::new(), |a| format!(" as {}", a.name));
            let what = match &import.kind {
                ImportKind::Module { alias: a } => alias(a),
                ImportKind::Names { names, .. } => {
                    let names = names.iter().map(|n| format!("{}{}", n.name.name, alias(&n.alias)));
                    format!(": {}", names.collect::<Vec<_>>().join(", "))
                }
            };
            writeln!(out, "  Import {:?}{what}", import.path.name).unwrap();
        }
        for item in &self.items {
            fmt_item(&mut out, item, 1);
        }
        out
    }
}

/// The items of a file, and in place of each `extern "C"` block the ones in it.
pub fn with_c_items(items: &[Item]) -> impl Iterator<Item = &Item> {
    items.iter().flat_map(|item| match item {
        Item::Extern(block) => &block.items[..],
        other => std::slice::from_ref(other),
    })
}

fn pad(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
}

pub fn fmt_type(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeKind::Named(name) => name.clone(),
        TypeKind::Generic { name, args } => {
            let args: Vec<String> = args.iter().map(fmt_type).collect();
            format!("{}[{}]", name.name, args.join(", "))
        }
        TypeKind::Qualified { module, item } => format!("{}.{}", module.name, fmt_type(item)),
        TypeKind::CPart { of, part } => format!("{}.{}", of.name, part.name),
        TypeKind::List(inner) => format!("[{}]", fmt_type(inner)),
        TypeKind::Array { elem, len } => format!("[{}; {len}]", fmt_type(elem)),
        TypeKind::Map(k, v) => format!("[{}: {}]", fmt_type(k), fmt_type(v)),
        TypeKind::Fails { ok, err } => format!("{} fails {}", fmt_type(ok), fmt_type(err)),
        TypeKind::Ref { mutable, inner } => {
            let prefix = if *mutable { "&mut " } else { "&" };
            match inner.kind {
                TypeKind::Optional(_) => format!("{prefix}({})", fmt_type(inner)),
                TypeKind::Fn(ref f) if !f.is_closure => format!("{prefix}({})", fmt_type(inner)),
                _ => format!("{prefix}{}", fmt_type(inner)),
            }
        }
        TypeKind::CPtr { mutable, inner } => {
            let prefix = if *mutable { "*mut " } else { "*" };
            match inner.kind {
                TypeKind::Optional(_) => format!("{prefix}({})", fmt_type(inner)),
                _ => format!("{prefix}{}", fmt_type(inner)),
            }
        }
        TypeKind::Optional(inner) => {
            let mut last = inner;
            while let TypeKind::Ref { inner, .. } = &last.kind {
                last = inner;
            }
            match last.kind {
                TypeKind::Fn(_) => format!("({})?", fmt_type(inner)),
                _ => format!("{}?", fmt_type(inner)),
            }
        }
        TypeKind::Fn(f) => {
            let param = |p: &FnTypeParam| {
                let name = p.name.as_ref().map_or(String::new(), |n| format!("{}: ", n.name));
                format!("{name}{}{}", fmt_type(&p.ty), fmt_from(&p.from))
            };
            let params: Vec<String> = f.params.iter().map(param).collect();
            let results = fmt_results(&f.return_type, &f.return_from, &f.error_type, &f.error_from);
            format!("fn({}){results}", params.join(", "))
        }
    }
}

/// ` -> &str from a fails str`
fn fmt_results(ty: &Option<TypeExpr>, from: &[FromPath], err: &Option<TypeExpr>, err_from: &[FromPath]) -> String {
    let part = |word, ty: &Option<TypeExpr>, from| match ty {
        Some(ty) => format!(" {word} {}{}", fmt_type(ty), fmt_from(from)),
        None => String::new(),
    };
    part("->", ty, from) + &part("fails", err, err_from)
}

fn fmt_literal(lit: &Literal) -> String {
    match lit {
        Literal::Int { value, suffix } => match suffix {
            Some(s) => format!("{value}{}", s.as_str()),
            None => value.to_string(),
        },
        Literal::Float { value, suffix, .. } => match suffix {
            Some(s) => format!("{value}{}", s.as_str()),
            None => format!("{value:?}"),
        },
        Literal::Char(c) => format!("{c:?}"),
        Literal::Str(s) => format!("{s:?}"),
        Literal::Bool(b) => b.to_string(),
        Literal::None => "none".to_string(),
    }
}

fn fmt_item(out: &mut String, item: &Item, indent: usize) {
    pad(out, indent);
    match item {
        Item::Struct(s) => {
            let types = fmt_type_params(&s.type_params, &s.type_limits, &[]);
            writeln!(out, "{}Struct {}{types}", fmt_pub(s.is_pub), s.name.name).unwrap();
            for f in &s.fields {
                pad(out, indent + 1);
                writeln!(out, "{}{}: {}", fmt_pub(f.is_pub), f.name.name, fmt_type(&f.ty)).unwrap();
            }
            fmt_methods(out, &s.methods, indent + 1);
        }
        Item::Enum(e) => {
            let types = fmt_type_params(&e.type_params, &e.type_limits, &[]);
            writeln!(out, "{}Enum {}{types}", fmt_pub(e.is_pub), e.name.name).unwrap();
            for v in &e.variants {
                pad(out, indent + 1);
                if v.fields.is_empty() {
                    writeln!(out, "{}", v.name.name).unwrap();
                } else {
                    let fields: Vec<String> = v
                        .fields
                        .iter()
                        .map(|vf| match &vf.name {
                            Some(n) => format!("{}: {}", n.name, fmt_type(&vf.ty)),
                            None => fmt_type(&vf.ty),
                        })
                        .collect();
                    writeln!(out, "{}({})", v.name.name, fields.join(", ")).unwrap();
                }
            }
            fmt_methods(out, &e.methods, indent + 1);
        }
        Item::Fn(f) => fmt_fn(out, f, indent),
        Item::Const(c) => fmt_const(out, c, indent),
        Item::Test(t) => fmt_test(out, t, indent),
        Item::Extern(block) => {
            writeln!(out, "Extern {:?}", block.header.name).unwrap();
            for item in &block.items {
                fmt_item(out, item, indent + 1);
            }
        }
        Item::Trait(t) => {
            let types = fmt_type_params(&t.type_params, &Vec::new(), &[]);
            writeln!(out, "{}Trait {}{types}", fmt_pub(t.is_pub), t.name.name).unwrap();
            fmt_methods(out, &t.functions, indent + 1);
        }
        Item::Impl(i) => {
            writeln!(out, "Impl {} for {}", fmt_type(&i.of_trait), fmt_type(&i.ty)).unwrap();
            fmt_methods(out, &i.functions, indent + 1);
        }
    }
}

fn fmt_test(out: &mut String, t: &TestDecl, indent: usize) {
    writeln!(out, "Test {:?}", t.name.name).unwrap();
    fmt_block(out, &t.body, indent + 1);
}

fn fmt_const(out: &mut String, c: &ConstDecl, indent: usize) {
    let ty = match &c.ty {
        Some(t) => format!(": {}", fmt_type(t)),
        None => String::new(),
    };
    writeln!(out, "{}Const {}{ty}", fmt_pub(c.is_pub), c.name.name).unwrap();
    if let Some(value) = &c.value {
        fmt_expr(out, value, indent + 1);
    }
}

fn fmt_pub(is_pub: bool) -> &'static str {
    if is_pub { "Pub " } else { "" }
}

fn fmt_methods(out: &mut String, methods: &[FnDecl], indent: usize) {
    for m in methods {
        pad(out, indent);
        fmt_fn(out, m, indent);
    }
}

/// `[T, U: Shape + Debug = Circle]`, or nothing.
pub fn fmt_type_params(params: &[Ident], limits: &TypeLimits, defaults: &[(usize, String)]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let with_limits = |(i, p): (usize, &Ident)| {
        let own = limits.iter().filter(|(param, _)| *param == i);
        let own: Vec<String> = own.map(|(_, ty)| fmt_type(ty)).collect();
        let sign = if own.is_empty() { "" } else { ": " };
        let default = defaults.iter().find(|(of, _)| *of == i);
        let default = default.map_or(String::new(), |(_, ty)| format!(" = {ty}"));
        format!("{}{sign}{}{default}", p.name, own.join(" + "))
    };
    let all: Vec<String> = params.iter().enumerate().map(with_limits).collect();
    format!("[{}]", all.join(", "))
}

fn fmt_from(from: &[FromPath]) -> String {
    if from.is_empty() {
        return String::new();
    }
    let paths: Vec<String> = from.iter().map(|p| p.to_string()).collect();
    format!(" from {}", paths.join(", "))
}

impl FnDecl {
    /// Gives `self` another type, if there is one. A `&` or `&mut` before it stays.
    pub fn set_self_type(&mut self, new: &TypeKind) {
        if self.has_self {
            match &mut self.params[0].ty.kind {
                TypeKind::Ref { inner, .. } => inner.kind = new.clone(),
                kind => *kind = new.clone(),
            }
        }
    }

    /// The signature of a function of a trait, for the type `new`.
    pub fn with_self_type(&self, new: &TypeKind) -> FnDecl {
        let mut f = FnDecl { body: Block { stmts: Vec::new(), span: self.body.span }, ..self.clone() };
        let types = f.params.iter_mut().map(|p| &mut p.ty);
        types.chain(&mut f.return_type).chain(&mut f.error_type).for_each(|ty| ty.replace_self(new));
        f
    }

    /// False for a function of a trait that only says what each `impl` has to write.
    pub fn has_body(&self) -> bool {
        self.body.span.start < self.body.span.end
    }

    /// `fn area(&self) -> float`, for a function of a trait.
    pub fn signature_text(&self) -> String {
        let param = |(i, p): (usize, &Param)| {
            let from = fmt_from(&p.from);
            match &p.ty.kind {
                TypeKind::Ref { mutable, .. } if i == 0 && self.has_self => {
                    format!("&{}self{from}", if *mutable { "mut " } else { "" })
                }
                _ if i == 0 && self.has_self => "self".to_string(),
                _ => format!("{}: {}{from}", p.name.name, fmt_type(&p.ty)),
            }
        };
        let params: Vec<String> = self.params.iter().enumerate().map(param).collect();
        let results = fmt_results(&self.return_type, &self.return_from, &self.error_type, &self.error_from);
        format!("fn {}({}){results}", self.name.name, params.join(", "))
    }
}

fn fmt_fn(out: &mut String, f: &FnDecl, indent: usize) {
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| format!("{}: {}{}", p.name.name, fmt_type(&p.ty), fmt_from(&p.from)))
        .collect();
    let results = fmt_results(&f.return_type, &f.return_from, &f.error_type, &f.error_from);
    let auto = if f.is_auto { "Auto " } else { "" };
    let defaults: Vec<(usize, String)> = f.type_defaults.iter().map(|(i, ty)| (*i, fmt_type(ty))).collect();
    let types = fmt_type_params(&f.type_params, &f.type_limits, &defaults);
    let params = params.join(", ");
    writeln!(out, "{}{auto}Fn {}{types}({params}){results}", fmt_pub(f.is_pub), f.name.name).unwrap();
    fmt_block(out, &f.body, indent + 1);
}

fn fmt_block(out: &mut String, block: &Block, indent: usize) {
    for stmt in &block.stmts {
        fmt_stmt(out, stmt, indent);
    }
}

fn fmt_let(out: &mut String, mutable: bool, name: &Ident, ty: Option<&TypeExpr>, value: &Expr, indent: usize) {
    let kw = if mutable { "LetMut" } else { "Let" };
    let ty_str = ty.map(|t| format!(": {}", fmt_type(t))).unwrap_or_default();
    writeln!(out, "{kw} {}{ty_str} =", name.name).unwrap();
    fmt_expr(out, value, indent + 1);
}

fn fmt_stmt(out: &mut String, stmt: &Stmt, indent: usize) {
    pad(out, indent);
    match &stmt.kind {
        StmtKind::Let {
            mutable,
            name,
            ty,
            value,
        } => fmt_let(out, *mutable, name, ty.as_ref(), value, indent),
        StmtKind::Assign { target, op, value } => {
            writeln!(out, "Assign ({})", op.as_str()).unwrap();
            fmt_expr(out, target, indent + 1);
            fmt_expr(out, value, indent + 1);
        }
        StmtKind::Return(None) => writeln!(out, "Return").unwrap(),
        StmtKind::Return(Some(expr)) => {
            writeln!(out, "Return").unwrap();
            fmt_expr(out, expr, indent + 1);
        }
        StmtKind::Fail(expr) => {
            writeln!(out, "Fail").unwrap();
            fmt_expr(out, expr, indent + 1);
        }
        StmtKind::Break => writeln!(out, "Break").unwrap(),
        StmtKind::Continue => writeln!(out, "Continue").unwrap(),
        StmtKind::While { cond, body } => {
            writeln!(out, "While").unwrap();
            pad(out, indent + 1);
            writeln!(out, "Cond:").unwrap();
            fmt_expr(out, cond, indent + 2);
            pad(out, indent + 1);
            writeln!(out, "Body:").unwrap();
            fmt_block(out, body, indent + 2);
        }
        StmtKind::For {
            binding,
            value,
            iter,
            body,
        } => {
            let value = value.as_ref().map_or(String::new(), |v| format!(", {}", v.name));
            writeln!(out, "For {}{value}", binding.name).unwrap();
            pad(out, indent + 1);
            writeln!(out, "Iter:").unwrap();
            fmt_expr(out, iter, indent + 2);
            pad(out, indent + 1);
            writeln!(out, "Body:").unwrap();
            fmt_block(out, body, indent + 2);
        }
        StmtKind::Expr { expr, has_semi } => {
            if *has_semi {
                writeln!(out, "ExprStmt (;)").unwrap();
            } else {
                writeln!(out, "ExprStmt").unwrap();
            }
            fmt_expr(out, expr, indent + 1);
        }
    }
}

fn fmt_expr(out: &mut String, expr: &Expr, indent: usize) {
    pad(out, indent);
    match &expr.kind {
        ExprKind::Literal(lit) => writeln!(out, "Lit({})", fmt_literal(lit)).unwrap(),
        ExprKind::Format(parts) => {
            writeln!(out, "Format ({})", parts.len()).unwrap();
            for part in parts {
                match part {
                    FormatPart::Text(text) => {
                        pad(out, indent + 1);
                        writeln!(out, "Text({text:?})").unwrap();
                    }
                    FormatPart::Value { expr: value, spec } => {
                        fmt_expr(out, value, indent + 1);
                        if let Some((spec, _)) = spec {
                            pad(out, indent + 1);
                            writeln!(out, "Spec({spec})").unwrap();
                        }
                    }
                }
            }
        }
        ExprKind::Ident(name) => writeln!(out, "Ident({name})").unwrap(),
        ExprKind::List(elems) => {
            writeln!(out, "List ({})", elems.len()).unwrap();
            for e in elems {
                fmt_expr(out, e, indent + 1);
            }
        }
        ExprKind::ArrayRepeat { value, len } => {
            writeln!(out, "ArrayRepeat (; {len})").unwrap();
            fmt_expr(out, value, indent + 1);
        }
        ExprKind::Map(entries) => {
            writeln!(out, "Map ({})", entries.len()).unwrap();
            for (k, v) in entries {
                pad(out, indent + 1);
                writeln!(out, "Entry:").unwrap();
                fmt_expr(out, k, indent + 2);
                fmt_expr(out, v, indent + 2);
            }
        }
        ExprKind::Unary { op, expr } => {
            writeln!(out, "Unary({})", op.as_str().trim()).unwrap();
            fmt_expr(out, expr, indent + 1);
        }
        ExprKind::Binary { left, op, right } => {
            writeln!(out, "Binary({})", op.as_str()).unwrap();
            fmt_expr(out, left, indent + 1);
            fmt_expr(out, right, indent + 1);
        }
        ExprKind::Cast { expr, ty } => {
            writeln!(out, "Cast as {}", fmt_type(ty)).unwrap();
            fmt_expr(out, expr, indent + 1);
        }
        ExprKind::Range { start, end, with_last } => {
            let dots = if *with_last { "..=" } else { ".." };
            let (from, to) = (start.is_none(), end.is_none());
            let open = ["", " to the end", " from the start", " of everything"][2 * from as usize + to as usize];
            writeln!(out, "Range({dots}){open}").unwrap();
            start.iter().chain(end).for_each(|e| fmt_expr(out, e, indent + 1));
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            writeln!(out, "Ternary(?:)").unwrap();
            fmt_expr(out, cond, indent + 1);
            fmt_expr(out, then_expr, indent + 1);
            fmt_expr(out, else_expr, indent + 1);
        }
        ExprKind::Let { mutable, name, ty, value } => {
            fmt_let(out, *mutable, name, ty.as_deref(), value, indent);
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            writeln!(out, "If").unwrap();
            pad(out, indent + 1);
            writeln!(out, "Cond:").unwrap();
            fmt_expr(out, cond, indent + 2);
            pad(out, indent + 1);
            writeln!(out, "Then:").unwrap();
            fmt_block(out, then_branch, indent + 2);
            if let Some(eb) = else_branch {
                pad(out, indent + 1);
                writeln!(out, "Else:").unwrap();
                match eb.as_ref() {
                    ElseBranch::If(e) => fmt_expr(out, e, indent + 2),
                    ElseBranch::Block(b) => fmt_block(out, b, indent + 2),
                    ElseBranch::Named(name, b) => {
                        pad(out, indent + 2);
                        writeln!(out, "Error: {}", name.name).unwrap();
                        fmt_block(out, b, indent + 2);
                    }
                }
            }
        }
        ExprKind::When { scrutinee, arms } => {
            writeln!(out, "When").unwrap();
            fmt_expr(out, scrutinee, indent + 1);
            for arm in arms {
                pad(out, indent + 1);
                let patterns: Vec<String> = arm.patterns().map(fmt_pattern).collect();
                writeln!(out, "Arm {}", patterns.join(" | ")).unwrap();
                fmt_block(out, &arm.body, indent + 2);
            }
        }
        ExprKind::Call { callee, args } => {
            writeln!(out, "Call ({} args)", args.len()).unwrap();
            fmt_expr(out, callee, indent + 1);
            for arg in args {
                if let Some(name) = &arg.name {
                    pad(out, indent + 1);
                    writeln!(out, "Arg {}:", name.name).unwrap();
                    fmt_expr(out, &arg.value, indent + 2);
                } else {
                    fmt_expr(out, &arg.value, indent + 1);
                }
            }
        }
        ExprKind::Field { object, field } => {
            writeln!(out, "Field(.{})", field.name).unwrap();
            fmt_expr(out, object, indent + 1);
        }
        ExprKind::Index { object, index } => {
            writeln!(out, "Index([])").unwrap();
            fmt_expr(out, object, indent + 1);
            fmt_expr(out, index, indent + 1);
        }
        ExprKind::TypeArgs { object, args } => {
            let args: Vec<String> = args.iter().map(fmt_type).collect();
            writeln!(out, "TypeArgs([{}])", args.join(", ")).unwrap();
            fmt_expr(out, object, indent + 1);
        }
        ExprKind::Try(inner) => {
            writeln!(out, "Try").unwrap();
            fmt_expr(out, inner, indent + 1);
        }
        ExprKind::ElseValue { expr, fallback } => {
            writeln!(out, "ElseValue").unwrap();
            fmt_expr(out, expr, indent + 1);
            fmt_expr(out, fallback, indent + 1);
        }
        ExprKind::ElseBlock {
            expr,
            binding,
            block,
        } => {
            match binding {
                Some(b) => writeln!(out, "ElseBlock({})", b.name).unwrap(),
                None => writeln!(out, "ElseBlock").unwrap(),
            }
            fmt_expr(out, expr, indent + 1);
            fmt_block(out, block, indent + 1);
        }
        ExprKind::Block(block) => {
            writeln!(out, "Block").unwrap();
            fmt_block(out, block, indent + 1);
        }
        ExprKind::Closure(closure) => {
            let param = |p: &ClosureParam| match &p.ty {
                Some(ty) => format!("{}: {}", p.name.name, fmt_type(ty)),
                None => p.name.name.clone(),
            };
            let params: Vec<String> = closure.params.iter().map(param).collect();
            writeln!(out, "Closure(|{}|)", params.join(", ")).unwrap();
            fmt_block(out, &closure.body, indent + 1);
        }
    }
}

pub fn fmt_pattern(pat: &Pattern) -> String {
    match pat {
        Pattern::Wildcard(_) => "_".to_string(),
        Pattern::Literal { neg, lit, .. } => {
            if *neg {
                format!("-{}", fmt_literal(lit))
            } else {
                fmt_literal(lit)
            }
        }
        Pattern::Range { start, end, with_last, .. } => {
            let dots = if *with_last { "..=" } else { ".." };
            format!("{}{dots}{}", fmt_pattern(start), fmt_pattern(end))
        }
        Pattern::Variant {
            module,
            qualifier,
            name,
            bindings,
            ..
        } => {
            let parts = [module.as_deref(), qualifier.as_ref(), Some(name)];
            let parts: Vec<&str> = parts.into_iter().flatten().map(|p| p.name.as_str()).collect();
            let head = parts.join(".");
            if bindings.is_empty() {
                head
            } else {
                let bs: Vec<&str> = bindings.iter().map(|b| b.name.as_str()).collect();
                format!("{head}({})", bs.join(", "))
            }
        }
    }
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_tree())
    }
}

/// A statement or an expression in a function.
#[derive(Clone, Copy)]
pub enum Node<'a> {
    Stmt(&'a Stmt),
    Expr(&'a Expr),
}

pub fn in_block<'a>(block: &'a Block, look: &mut dyn FnMut(Node<'a>)) {
    block.stmts.iter().for_each(|stmt| in_stmt(stmt, look));
}

/// Looks at a statement and then at everything in it.
pub fn in_stmt<'a>(stmt: &'a Stmt, look: &mut dyn FnMut(Node<'a>)) {
    look(Node::Stmt(stmt));
    match &stmt.kind {
        StmtKind::Let { value, .. } | StmtKind::Fail(value) => in_expr(value, look),
        StmtKind::Expr { expr, .. } => in_expr(expr, look),
        StmtKind::Return(value) => value.iter().for_each(|value| in_expr(value, look)),
        StmtKind::Assign { target, value, .. } => {
            in_expr(target, look);
            in_expr(value, look);
        }
        StmtKind::While { cond: first, body } | StmtKind::For { iter: first, body, .. } => {
            in_expr(first, look);
            in_block(body, look);
        }
        StmtKind::Break | StmtKind::Continue => {}
    }
}

/// Looks at an expression and then at everything in it.
pub fn in_expr<'a>(expr: &'a Expr, look: &mut dyn FnMut(Node<'a>)) {
    look(Node::Expr(expr));
    let mut all = |parts: &[&'a Expr]| parts.iter().for_each(|part| in_expr(part, look));
    match &expr.kind {
        ExprKind::Literal(_) | ExprKind::Ident(_) => {}
        ExprKind::Format(parts) => {
            for part in parts {
                if let FormatPart::Value { expr, .. } = part {
                    all(&[expr]);
                }
            }
        }
        ExprKind::List(items) => items.iter().for_each(|item| all(&[item])),
        ExprKind::Map(entries) => entries.iter().for_each(|(key, value)| all(&[key, value])),
        // Only constants can be in the length.
        ExprKind::ArrayRepeat { value: inner, .. }
        | ExprKind::Unary { expr: inner, .. }
        | ExprKind::Cast { expr: inner, .. }
        | ExprKind::TypeArgs { object: inner, .. }
        | ExprKind::Field { object: inner, .. }
        | ExprKind::Let { value: inner, .. }
        | ExprKind::Try(inner) => all(&[inner]),
        ExprKind::Binary { left, right, .. } => all(&[left, right]),
        ExprKind::Index { object, index } => all(&[object, index]),
        ExprKind::ElseValue { expr, fallback } => all(&[expr, fallback]),
        ExprKind::Range { start, end, .. } => {
            let ends = [start, end].into_iter().flatten();
            ends.for_each(|end| all(&[end]));
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => all(&[cond, then_expr, else_expr]),
        ExprKind::Call { callee, args } => {
            all(&[callee]);
            args.iter().for_each(|arg| all(&[&arg.value]));
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            all(&[cond]);
            in_block(then_branch, look);
            match else_branch.as_deref() {
                Some(ElseBranch::If(other)) => in_expr(other, look),
                Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => in_block(block, look),
                None => {}
            }
        }
        ExprKind::When { scrutinee, arms } => {
            all(&[scrutinee]);
            arms.iter().for_each(|arm| in_block(&arm.body, look));
        }
        ExprKind::ElseBlock { expr, block, .. } => {
            all(&[expr]);
            in_block(block, look);
        }
        ExprKind::Block(block) => in_block(block, look),
        ExprKind::Closure(closure) => in_block(&closure.body, look),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program has very many of these. If one of them gets larger, `kraken check` needs more memory for every program:
    /// 8 bytes more in an expression were 12 MB for 0.9 MB of code. What is rare belongs in a `Box`.
    #[test]
    fn what_a_program_has_many_of_stays_small() {
        let sizes = [
            ("TypeExpr", size_of::<TypeExpr>(), 80),
            ("Expr", size_of::<Expr>(), 112),
            // Four of them have room in 1024 bytes, which is what a block with up to four statements needs.
            ("Stmt", size_of::<Stmt>(), 256),
            ("Pattern", size_of::<Pattern>(), 144),
            ("WhenArm", size_of::<WhenArm>(), 224),
        ];
        for (name, size, most) in sizes {
            assert!(size <= most, "`{name}` has {size} bytes now, and {most} are the most. Put what is rare in a `Box`");
        }
    }
}
