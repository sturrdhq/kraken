use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::arm_numbers::Ends;
use crate::ast::{Expr, ExprKind, FnDecl, FnTypeExpr, FromPath, Ident, Literal, Program, TypeExpr, UnaryOp};
use crate::names::module_of;
use crate::span::{Diagnostic, Span};
use crate::token::{FloatSuffix, IntSuffix};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntType {
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
}

/// What is written after the name of a built-in type itself: `max` for `int`, and `from` for `char`. An `impl` can't
/// take the place of one of these.
pub fn built_in_members(ty: &str) -> Vec<String> {
    let constants = match (IntType::from_name(ty), FloatType::from_name(ty)) {
        (Some(_), _) => &IntType::CONSTANTS[..],
        (_, Some(_)) => &FloatType::CONSTANTS[..],
        _ => &[],
    };
    let function = TextOp::of_type(ty).and_then(|op| Some(op.sig().name.split_once('.')?.1.to_string()));
    constants.iter().map(|name| name.to_string()).chain(function).collect()
}

impl IntType {
    /// `int.min` and `int.max`
    pub const CONSTANTS: [&str; 2] = ["min", "max"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "i8" => Some(Self::I8),
            "i16" => Some(Self::I16),
            "i32" => Some(Self::I32),
            "i64" | "int" => Some(Self::I64),
            "i128" => Some(Self::I128),
            "isize" => Some(Self::Isize),
            "u8" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "u32" => Some(Self::U32),
            "u64" => Some(Self::U64),
            "u128" => Some(Self::U128),
            "usize" => Some(Self::Usize),
            _ => None,
        }
    }

    pub fn from_suffix(suf: IntSuffix) -> Self {
        match suf {
            IntSuffix::I8 => Self::I8,
            IntSuffix::I16 => Self::I16,
            IntSuffix::I32 => Self::I32,
            IntSuffix::I64 | IntSuffix::Int => Self::I64,
            IntSuffix::I128 => Self::I128,
            IntSuffix::Isize => Self::Isize,
            IntSuffix::U8 => Self::U8,
            IntSuffix::U16 => Self::U16,
            IntSuffix::U32 => Self::U32,
            IntSuffix::U64 => Self::U64,
            IntSuffix::U128 => Self::U128,
            IntSuffix::Usize => Self::Usize,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Usize => "usize",
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::I128 | Self::Isize
        )
    }

    /// Bit width of this integer type (64-bit target for `isize` and `usize`).
    pub fn bits(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::I64 | Self::U64 | Self::Isize | Self::Usize => 64,
            Self::I128 | Self::U128 => 128,
        }
    }

    /// Maximum positive magnitude that fits in this integer type (64-bit target for isize/usize).
    pub fn max_unsigned(self) -> u128 {
        match self {
            Self::I8 => i8::MAX as u128,
            Self::I16 => i16::MAX as u128,
            Self::I32 => i32::MAX as u128,
            Self::I64 | Self::Isize => i64::MAX as u128,
            Self::I128 => i128::MAX as u128,
            Self::U8 => u8::MAX as u128,
            Self::U16 => u16::MAX as u128,
            Self::U32 => u32::MAX as u128,
            Self::U64 | Self::Usize => u64::MAX as u128,
            Self::U128 => u128::MAX,
        }
    }

    /// Maximum negative magnitude `|min|` that fits in this signed integer type (`0` for unsigned).
    pub fn max_neg_magnitude(self) -> u128 {
        match self {
            Self::I8 => (i8::MAX as u128) + 1,
            Self::I16 => (i16::MAX as u128) + 1,
            Self::I32 => (i32::MAX as u128) + 1,
            Self::I64 | Self::Isize => (i64::MAX as u128) + 1,
            Self::I128 => (i128::MAX as u128) + 1,
            Self::U8 | Self::U16 | Self::U32 | Self::U64 | Self::U128 | Self::Usize => 0,
        }
    }

    pub fn fits_positive(self, value: u128) -> bool {
        value <= self.max_unsigned()
    }

    pub fn fits_negative(self, magnitude: u128) -> bool {
        self.is_signed() && magnitude <= self.max_neg_magnitude()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FloatType {
    F32,
    F64,
}

impl FloatType {
    /// `float.min` and so on
    pub const CONSTANTS: [&str; 4] = ["min", "max", "inf", "nan"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "f32" => Some(Self::F32),
            "f64" | "float" => Some(Self::F64),
            _ => None,
        }
    }

    pub fn from_suffix(suf: FloatSuffix) -> Self {
        match suf {
            FloatSuffix::F32 => Self::F32,
            FloatSuffix::F64 | FloatSuffix::Float => Self::F64,
        }
    }

    /// The value of a literal with this type, from the two values that `Literal::Float` has.
    pub fn of_literal(self, value: f64, single: f32, neg: bool) -> f64 {
        let size = match self {
            Self::F32 => f64::from(single),
            Self::F64 => value,
        };
        if neg { -size } else { size }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int(IntType),
    Float(FloatType),
    Char,
    Bool,
    /// Owned UTF-8 string (tracks allocator header).
    Str,
    /// Read-only zero-copy string view (`&str`).
    StrView,
    Void,
    /// Diverging type (`return`, `fail`, `break`, `continue`).
    Never,
    Struct(String),
    Enum(String),
    List(Box<Type>),
    Array(Box<Type>, usize),
    Map(Box<Type>, Box<Type>),
    Optional(Box<Type>),
    Ref {
        mutable: bool,
        inner: Box<Type>,
    },
    /// `*T` or `*mut T`, a pointer that C uses. Kraken can only pass it on.
    CPtr {
        mutable: bool,
        inner: Box<Type>,
    },
    Range(Box<Type>),
    /// Unhandled result of calling a `fails` function; must be unwrapped with `else` or `try`.
    Fallible {
        ok: Box<Type>,
        err: Box<Type>,
    },
    Fn(Box<FnType>),
    /// Unresolved empty literal (`[]`, `[:]`, `none`) awaiting contextual type.
    Unknown,
    /// Poison sentinel after an error to prevent cascading diagnostics.
    Error,
}

/// The type of a started task. It is the only one that can stand for `void`, and for something that fails.
pub const TASK: &str = "std/sync::Task";
/// A channel, and its two ends.
pub const CHANNEL: &str = "std/sync::Channel";
pub const SENDER: &str = "std/sync::Sender";
pub const RECEIVER: &str = "std/sync::Receiver";

/// True for `&[T]`: in C it is a pointer to the first item and the length, so that it can also be a part
/// of a list. A `&mut [T]` is a pointer to the list, because the list can grow.
pub fn is_view(ty: &Type) -> bool {
    matches!(ty, Type::Ref { mutable: false, inner } if matches!(**inner, Type::List(_)))
}

/// True for an optional that is a single pointer in C, which is `NULL` for `none`. A `&[T]` has two parts, so a
/// `(&[T])?` is a struct like other optionals.
pub fn is_nullable_pointer(ty: &Type) -> bool {
    matches!(ty, Type::Optional(inner) if matches!(**inner, Type::Ref { .. } | Type::CPtr { .. }) && !is_view(inner))
}

/// True if showing a value of this type takes more than one step, so that the program needs a function for it.
pub fn is_shown_in_steps(ty: &Type) -> bool {
    use Type::{Array, Enum, List, Map, Optional, Struct};
    matches!(ty, Struct(_) | Enum(_) | List(_) | Array(..) | Map(..) | Optional(_))
}

/// True for the data of a `&[u8]` or a `&u8`. Because of `text.bytes()`, such a pointer can also lead into
/// a text.
fn can_be_text(mutable: bool, data: &Type) -> bool {
    let is_byte = |ty: &Type| *ty == Type::Int(IntType::U8);
    !mutable && (is_byte(data) || matches!(data, Type::List(item) if is_byte(item)))
}

/// Adds what a pointer to a place of the type `ty` can point at. A `&[T]` can also point into a `[T; N]`.
fn add_slot(ty: &Type, slots: &mut HashSet<Type>) {
    if let Type::Array(item, _) = ty {
        slots.insert(Type::List(item.clone()));
    }
    slots.insert(ty.clone());
}

fn byte_list() -> Type {
    Type::List(Box::new(Type::Int(IntType::U8)))
}

/// Adds the text that the bytes among `pointees` can be, and the bytes that the text can be.
fn add_text(pointees: &mut Vec<(bool, Type)>) {
    let text = (false, Type::Str);
    let bytes = (false, byte_list());
    if pointees.contains(&text) && !pointees.contains(&bytes) {
        pointees.push(bytes);
    }
    if pointees.iter().any(|(mutable, data)| can_be_text(*mutable, data)) && !pointees.contains(&text) {
        pointees.push(text);
    }
}

impl Type {
    pub fn is_int(&self) -> bool {
        matches!(self, Self::Int(_))
    }

    #[allow(dead_code)]
    pub fn is_float(&self) -> bool {
        matches!(self, Self::Float(_))
    }

    /// True for `*T`, `*mut T`, and for both with a `?`, where null is `none`.
    pub fn is_c_pointer(&self) -> bool {
        match self {
            Type::Optional(inner) => matches!(**inner, Type::CPtr { .. }),
            ty => matches!(ty, Type::CPtr { .. }),
        }
    }

    /// True for `str` and `&str`.
    pub fn is_text(&self) -> bool {
        matches!(self, Type::Str | Type::StrView)
    }

    /// The type behind every pointer around this one: `T` for `&&mut T`.
    pub fn behind_pointers(&self) -> &Type {
        let mut ty = self;
        while let Type::Ref { inner, .. } = ty {
            ty = inner;
        }
        ty
    }

    /// The type of the items in arrays, also in arrays of arrays: `T` for `[[T; 2]; 3]`, and `T` for `T`.
    pub fn in_arrays(&self) -> &Type {
        let mut ty = self;
        while let Type::Array(inner, _) = ty {
            ty = inner;
        }
        ty
    }

    /// The values that something with this result gives: `int` and `str` for `int fails str`, and nothing for `void`.
    pub fn results(&self) -> impl Iterator<Item = &Type> {
        let (ok, err) = match self {
            Type::Fallible { ok, err } => (&**ok, Some(&**err)),
            ty => (ty, None),
        };
        std::iter::once(ok).chain(err).filter(|ty| **ty != Type::Void)
    }

    /// True for `&(T?)`, also through several pointers.
    pub fn points_at_optional(&self) -> bool {
        match self {
            Type::Ref { inner, .. } => matches!(**inner, Type::Optional(_)) || inner.points_at_optional(),
            _ => false,
        }
    }

    /// The type of the numbers in a sum, where the sum itself has to give this type: `int` for
    /// `int?`, because a sum is never `none`.
    pub fn in_sum(&self) -> &Type {
        let mut ty = self;
        while let Type::Optional(inner) = ty {
            ty = inner;
        }
        ty
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Int(_) | Self::Float(_))
    }

    /// What the arms of a `when` over a value of this type are compared with, unless it is an enum: the `int` in
    /// `int?`, `&int` and `&int?`.
    pub fn compared_in_when(&self) -> &Type {
        match self.behind_pointers() {
            Type::Optional(inner) => inner.behind_pointers(),
            ty => ty,
        }
    }

    /// True if the type, or a type inside it, couldn't be worked out. That was reported.
    pub fn is_error(&self) -> bool {
        match self {
            Self::Error => true,
            Self::List(t) | Self::Array(t, _) | Self::Optional(t) | Self::Range(t) => t.is_error(),
            Self::Ref { inner, .. } | Self::CPtr { inner, .. } => inner.is_error(),
            Self::Map(a, b) | Self::Fallible { ok: a, err: b } => a.is_error() || b.is_error(),
            Self::Fn(f) => f.types().any(Self::is_error),
            _ => false,
        }
    }

    pub fn is_never(&self) -> bool {
        matches!(self, Self::Never)
    }

    /// The type of a copy made with `.copy()`. For a `&T` that is `T`, and for a `&T?` it is `T?`, because the
    /// pointer itself never needs a `.copy()`. Any other value keeps its type, with the pointers in it.
    pub fn copied(&self) -> Type {
        match self {
            Type::Optional(inner) => Type::Optional(Box::new(inner.behind_shared().unwrap_or_else(|| (**inner).clone()))),
            _ => self.behind_shared().unwrap_or_else(|| self.clone()),
        }
    }

    /// The `T` of a `&T`.
    fn behind_shared(&self) -> Option<Type> {
        match self {
            Type::StrView => Some(Type::Str),
            Type::Ref { mutable: false, inner } => Some((**inner).clone()),
            _ => None,
        }
    }

    /// Canonical constructor for reference types: immutable `&str` is always `Type::StrView`.
    pub fn make_ref(mutable: bool, inner: Type) -> Self {
        if !mutable && inner == Self::Str {
            Self::StrView
        } else {
            Self::Ref {
                mutable,
                inner: Box::new(inner),
            }
        }
    }

    /// True for a key that is made of others: a map gets a pointer to it, to look for it. See `TypeRegistry::no_key`.
    pub fn is_made_of_keys(&self) -> bool {
        matches!(self, Self::Struct(_) | Self::Enum(_) | Self::Optional(_) | Self::Array(..))
    }

    /// The type of a function value, also if it is behind a pointer.
    pub fn as_fn(&self) -> Option<&FnType> {
        match self {
            Self::Fn(f) => Some(f),
            Self::Ref { inner, .. } => inner.as_fn(),
            _ => None,
        }
    }

    /// What a closure for this type has to look like, and if it can change what is outside: `&fn(int) -> bool` or
    /// `&mut fn(int)`.
    pub fn as_closure(&self) -> Option<(bool, &FnType)> {
        match self {
            Self::Ref { mutable, inner } => match &**inner {
                Self::Fn(f) if f.is_closure => Some((*mutable, f)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The same, also if there are more pointers in front of it.
    pub fn behind_pointers_to_closure(&self) -> Option<(bool, &FnType)> {
        match self {
            Self::Ref { inner, .. } => self.as_closure().or_else(|| inner.behind_pointers_to_closure()),
            _ => None,
        }
    }

    /// Whether values of this type can hold a borrow, going by how the type looks. It says yes for
    /// every struct and enum, so the answer is the same before their fields are known.
    pub fn may_hold_borrow(&self) -> bool {
        match self {
            Self::StrView | Self::Ref { .. } | Self::Struct(_) | Self::Enum(_) => true,
            Self::Unknown | Self::Error => true,
            Self::List(t) | Self::Array(t, _) | Self::Optional(t) | Self::Range(t) => t.may_hold_borrow(),
            Self::Map(a, b) | Self::Fallible { ok: a, err: b } => a.may_hold_borrow() || b.may_hold_borrow(),
            _ => false,
        }
    }

    /// Whether a function can store something in an argument of this type, in the same way.
    fn may_be_stored_in(&self) -> bool {
        match self {
            Self::Ref { mutable, .. } => *mutable,
            Self::Struct(_) | Self::Enum(_) | Self::Unknown | Self::Error => true,
            Self::List(t) | Self::Array(t, _) | Self::Optional(t) | Self::Range(t) => t.may_be_stored_in(),
            Self::Map(a, b) | Self::Fallible { ok: a, err: b } => a.may_be_stored_in() || b.may_be_stored_in(),
            _ => false,
        }
    }

    /// The type as it is written in front of a `?`, `from` or `fails`. Those would belong to a
    /// function type at the end of it: `(fn(int) -> int)?`.
    fn before_more(&self) -> String {
        match self.as_fn() {
            Some(_) => format!("({self})"),
            None => self.to_string(),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(it) => write!(f, "{}", it.as_str()),
            Self::Float(ft) => write!(f, "{}", ft.as_str()),
            Self::Char => write!(f, "char"),
            Self::Bool => write!(f, "bool"),
            Self::Str => write!(f, "str"),
            Self::StrView => write!(f, "&str"),
            Self::Void => write!(f, "void"),
            Self::Never => write!(f, "never"),
            Self::Struct(name) | Self::Enum(name) => write!(f, "{name}"),
            Self::List(inner) => write!(f, "[{inner}]"),
            Self::Array(inner, len) => write!(f, "[{inner}; {len}]"),
            Self::Map(k, v) => write!(f, "[{k}: {v}]"),
            Self::Optional(inner) => write!(f, "{}?", inner.before_more()),
            Self::Ref { mutable, inner } => {
                let prefix = if *mutable { "&mut " } else { "&" };
                match inner.as_ref() {
                    Self::Optional(_) => write!(f, "{prefix}({inner})"),
                    Self::Fn(function) if !function.is_closure => write!(f, "{prefix}({inner})"),
                    _ => write!(f, "{prefix}{inner}"),
                }
            }
            Self::CPtr { mutable, inner } => {
                let prefix = if *mutable { "*mut " } else { "*" };
                match inner.as_ref() {
                    Self::Optional(_) => write!(f, "{prefix}({inner})"),
                    _ => write!(f, "{prefix}{inner}"),
                }
            }
            Self::Range(inner) => write!(f, "Range[{inner}]"),
            Self::Fallible { ok, err } => write!(f, "{} fails {err}", ok.before_more()),
            Self::Fn(t) => write!(f, "{t}"),
            Self::Unknown => write!(f, "_"),
            Self::Error => write!(f, "<error>"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Type, Span)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<(Option<String>, Type, Span)>,
    #[allow(dead_code)]
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<VariantDef>,
    pub span: Span,
}

/// A step through a pointer, in the path of a parameter's data (see `TypeRegistry::types_at`).
pub const HOP: &str = "*";

/// Something a function gives its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gives {
    Result,
    Error,
    /// What it stores in this parameter.
    Stored(usize),
}

/// One resolved source after `from`: a parameter, or a field of one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FromSource {
    /// Index into `FnSig::params`.
    pub param: usize,
    /// Fields inside it (`from p.text` is `["text"]`).
    pub fields: Vec<String>,
}

impl FromSource {
    /// True if this lists the data at `path` inside `param`.
    pub fn covers(&self, param: usize, path: &[String]) -> bool {
        self.param == param && path.starts_with(&self.fields)
    }
}

/// A `&[u8]`, which a text in quotes can be.
pub fn bytes_view() -> Type {
    Type::make_ref(false, Type::List(Box::new(Type::Int(IntType::U8))))
}

/// True for `[u8]` and `[u8; N]`.
pub fn is_bytes(ty: &Type) -> bool {
    matches!(ty, Type::List(item) | Type::Array(item, _) if **item == Type::Int(IntType::U8))
}

/// The functions of text that are written in C. They are checked and called like declared ones, with
/// the signature that `sig` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOp {
    Push,
    PushStr,
    Contains,
    StartsWith,
    EndsWith,
    /// What is after a text at the start, or before one at the end, without copying it.
    StripPrefix,
    StripSuffix,
    Find,
    Split,
    Replace,
    ToLower,
    ToUpper,
    ParseInt,
    ParseFloat,
    /// The bytes of a text, without copying them.
    Bytes,
    /// `bytes.text()`, the other way round: `none` if they aren't valid UTF-8.
    OfBytes,
    /// `char.from(n)`
    CharFrom,
    /// `str.from_utf8(&bytes)`, which copies the bytes.
    FromUtf8,
    /// `str.from_utf8(bytes)` with a list that is given away. Its memory becomes the text.
    TakeUtf8,
    /// `trim` for bytes. The one for text also knows the white space that isn't ASCII.
    TrimBytes,
    /// `lines` for bytes.
    LinesOfBytes,
    /// The opposite of `Bytes`, for what the IR does with bytes as with text. The result can have bytes that aren't text, so
    /// no program gets it.
    AsText,
}

impl TextOp {
    /// The method `name` of a `str` or `&str`.
    pub fn method(name: &str) -> Option<Self> {
        Some(match name {
            "push" => Self::Push,
            "push_str" => Self::PushStr,
            "contains" => Self::Contains,
            "starts_with" => Self::StartsWith,
            "ends_with" => Self::EndsWith,
            "strip_prefix" => Self::StripPrefix,
            "strip_suffix" => Self::StripSuffix,
            "find" => Self::Find,
            "split" => Self::Split,
            "replace" => Self::Replace,
            "to_lower" => Self::ToLower,
            "to_upper" => Self::ToUpper,
            "parse_int" => Self::ParseInt,
            "parse_float" => Self::ParseFloat,
            "bytes" => Self::Bytes,
            _ => return None,
        })
    }

    /// The method `name` of a `[u8]`, `[u8; N]` or `&[u8]`.
    pub fn of_bytes(name: &str) -> Option<Self> {
        Some(match name {
            "contains" => Self::Contains,
            "index_of" => Self::Find,
            "starts_with" => Self::StartsWith,
            "ends_with" => Self::EndsWith,
            "split" => Self::Split,
            "trim" => Self::TrimBytes,
            "lines" => Self::LinesOfBytes,
            "text" => Self::OfBytes,
            _ => return None,
        })
    }

    /// Whether a list has a method with this name too, which takes one item: `bytes.contains(0)`.
    pub fn can_take_item(self) -> bool {
        matches!(self, Self::Contains | Self::Find)
    }

    /// `sig` for bytes: every text in it is a `&[u8]`.
    pub fn sig_of_bytes(self) -> FnSig {
        fn of_bytes(ty: Type) -> Type {
            match ty {
                Type::StrView => bytes_view(),
                Type::Ref { mutable: false, inner } if *inner == Type::Str => bytes_view(),
                Type::List(item) => Type::List(Box::new(of_bytes(*item))),
                Type::Optional(inner) => Type::Optional(Box::new(of_bytes(*inner))),
                ty => ty,
            }
        }
        if self == Self::OfBytes {
            return self.sig();
        }
        let sig = self.sig();
        let name = match self {
            Self::Find => "[u8].index_of".to_string(),
            _ => sig.name.replace("str.", "[u8]."),
        };
        let renamed = |name: String| if name == "text" { "bytes".to_string() } else { name };
        let params = sig.params.into_iter().map(|(name, ty, default)| (renamed(name), of_bytes(ty), default)).collect();
        FnSig { name, params, return_type: of_bytes(sig.return_type), ..self.sig() }
    }

    /// The one function that is written after the name of the type itself, like `char.from`.
    pub fn of_type(name: &str) -> Option<Self> {
        match name {
            "char" => Some(Self::CharFrom),
            "str" => Some(Self::FromUtf8),
            _ => None,
        }
    }

    /// The form of this function for an argument of the type `given`: a list of its own is taken over.
    pub fn for_argument(self, given: &Type) -> Self {
        match (self, given) {
            (Self::FromUtf8, Type::List(_)) => Self::TakeUtf8,
            _ => self,
        }
    }

    /// True if it changes the text, so it needs a `&mut str`.
    pub fn changes(self) -> bool {
        matches!(self, Self::Push | Self::PushStr)
    }

    /// What it looks like as a declared function. Without a `from`, a result can only borrow from
    /// `self`: the parts that `split` gives never point into the separator.
    pub fn sig(self) -> FnSig {
        let opt = |ty| Type::Optional(Box::new(ty));
        let list = |ty| Type::List(Box::new(ty));
        let own_bytes = list(Type::Int(IntType::U8));
        let bytes = Type::make_ref(false, own_bytes.clone());
        let (name, params, return_type) = match self {
            Self::Push => ("str.push", vec![("c", Type::Char)], Type::Void),
            Self::PushStr => ("str.push_str", vec![("text", Type::StrView)], Type::Void),
            Self::Contains => ("str.contains", vec![("text", Type::StrView)], Type::Bool),
            Self::StartsWith => ("str.starts_with", vec![("text", Type::StrView)], Type::Bool),
            Self::EndsWith => ("str.ends_with", vec![("text", Type::StrView)], Type::Bool),
            Self::StripPrefix => ("str.strip_prefix", vec![("text", Type::StrView)], opt(Type::StrView)),
            Self::StripSuffix => ("str.strip_suffix", vec![("text", Type::StrView)], opt(Type::StrView)),
            Self::Find => ("str.find", vec![("text", Type::StrView)], opt(Type::Int(IntType::Usize))),
            Self::Split => ("str.split", vec![("separator", Type::StrView)], list(Type::StrView)),
            Self::Replace => ("str.replace", vec![("from", Type::StrView), ("to", Type::StrView)], Type::Str),
            Self::ToLower => ("str.to_lower", vec![], Type::Str),
            Self::ToUpper => ("str.to_upper", vec![], Type::Str),
            Self::ParseInt => ("str.parse_int", vec![], opt(Type::Int(IntType::I64))),
            Self::ParseFloat => ("str.parse_float", vec![], opt(Type::Float(FloatType::F64))),
            Self::Bytes => ("str.bytes", vec![], bytes),
            Self::OfBytes => ("[u8].text", vec![], opt(Type::StrView)),
            Self::TrimBytes => ("str.trim", vec![], Type::StrView),
            Self::LinesOfBytes => ("str.lines", vec![], list(Type::StrView)),
            Self::AsText => ("text_of_bytes", vec![("bytes", bytes)], Type::StrView),
            Self::CharFrom => ("char.from", vec![("n", Type::Int(IntType::U32))], opt(Type::Char)),
            Self::FromUtf8 => ("str.from_utf8", vec![("bytes", bytes)], opt(Type::Str)),
            Self::TakeUtf8 => ("str.from_utf8", vec![("bytes", own_bytes.clone())], Type::Str),
        };
        let has_self = !matches!(self, Self::AsText | Self::CharFrom | Self::FromUtf8 | Self::TakeUtf8);
        let data = if self == Self::OfBytes { own_bytes.clone() } else { Type::Str };
        let itself = has_self.then(|| ("self", Type::make_ref(self.changes(), data)));
        let mut sig = FnSig::built_in(name, itself.into_iter().chain(params), return_type);
        // Bytes that aren't text come back.
        sig.error_type = (self == Self::TakeUtf8).then_some(own_bytes);
        sig
    }
}

/// The methods of a letter that ask what kind it is. A `char` and a `u8` have them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetterOp {
    /// 0 to 9
    Digit,
    /// What Unicode calls alphabetic. For a `u8`, a to z and A to Z.
    Letter,
    /// The white space that `trim` takes away. For a `u8` only the one of ASCII.
    Space,
}

impl LetterOp {
    pub fn method(name: &str) -> Option<Self> {
        match name {
            "is_digit" => Some(Self::Digit),
            "is_letter" => Some(Self::Letter),
            "is_space" => Some(Self::Space),
            _ => None,
        }
    }

    /// Whether a value of this type has these methods.
    pub fn is_for(ty: &Type) -> bool {
        matches!(ty, Type::Char | Type::Int(IntType::U8))
    }

    /// What to write for a method of another language, such as `isalpha`.
    pub fn instead_of(name: &str) -> Option<&'static str> {
        let short = name.to_lowercase().replace('_', "");
        let kind = short.strip_prefix("is")?;
        Some(match kind.strip_prefix("ascii").unwrap_or(kind) {
            "digit" | "numeric" | "number" => "`is_digit()`",
            "alpha" | "alphabetic" | "letter" => "`is_letter()`",
            "whitespace" | "space" | "blank" => "`is_space()`",
            "alnum" | "alphanumeric" => "`is_letter() || is_digit()`",
            _ => return None,
        })
    }
}

/// The methods that go through a list or an array and give one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TotalOp {
    /// `xs.sum()`, for numbers. 0 without items.
    Sum,
    /// `xs.min()`, for everything with `<`. `none` without items.
    Min,
    Max,
}

impl TotalOp {
    pub fn method(name: &str) -> Option<Self> {
        match name {
            "sum" => Some(Self::Sum),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Min => "min",
            Self::Max => "max",
        }
    }

    /// The type of the result for items of the type `item`, which this place copies if `copies`. The smallest number is the
    /// number itself, and not a pointer into the list as for `first()`: to find its place too takes 4 to 20 times as long.
    pub fn result(self, item: &Type, copies: bool) -> Type {
        match (self, item) {
            (Self::Sum, _) => item.clone(),
            (_, Type::Int(_) | Type::Float(_) | Type::Char | Type::StrView) if copies => Type::Optional(Box::new(item.clone())),
            _ => Type::Optional(Box::new(Type::make_ref(false, item.clone()))),
        }
    }
}

/// The methods that change a whole list, and ask a closure about its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemsOp {
    /// `xs.retain(|x| x > 0)` keeps the items that the closure says yes to.
    Retain,
    /// `xs.sort_by(|a, b| a > b)` puts `a` before `b` if the closure says yes.
    SortBy,
}

impl ItemsOp {
    pub fn method(name: &str) -> Option<Self> {
        match name {
            "retain" => Some(Self::Retain),
            "sort_by" => Some(Self::SortBy),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Retain => "retain",
            Self::SortBy => "sort_by",
        }
    }

    /// How many items the closure gets.
    pub fn items(self) -> usize {
        match self {
            Self::Retain => 1,
            Self::SortBy => 2,
        }
    }
}

/// `data.read_u32_le(at)` and `data.write_u32_be(at, n)`: several bytes of a `[u8]` or `[u8; N]` as one number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberOp {
    pub writes: bool,
    pub number: IntType,
    /// Whether the byte with the largest part comes first.
    pub big_first: bool,
}

impl NumberOp {
    pub fn method(name: &str) -> Option<Self> {
        let (writes, rest) = match name.strip_prefix("read_") {
            Some(rest) => (false, rest),
            None => (true, name.strip_prefix("write_")?),
        };
        let (number, big_first) = match rest {
            "u16_le" => (IntType::U16, false),
            "u16_be" => (IntType::U16, true),
            "u32_le" => (IntType::U32, false),
            "u32_be" => (IntType::U32, true),
            "u64_le" => (IntType::U64, false),
            "u64_be" => (IntType::U64, true),
            _ => return None,
        };
        Some(NumberOp { writes, number, big_first })
    }

    pub fn name(self) -> String {
        let does = if self.writes { "write" } else { "read" };
        let order = if self.big_first { "be" } else { "le" };
        format!("{does}_{}_{order}", self.number.as_str())
    }

    pub fn bytes(self) -> usize {
        self.number.bits() as usize / 8
    }
}

/// The methods that change a whole list, and the one that takes an item out of the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListOp {
    Insert,
    Remove,
    Append,
    /// Adds a copy of each item of a `&[T]`.
    Extend,
    Truncate,
    RemoveRange,
    Clear,
    Reverse,
}

impl ListOp {
    pub fn method(name: &str) -> Option<Self> {
        Some(match name {
            "insert" => Self::Insert,
            "remove" => Self::Remove,
            "append" => Self::Append,
            "extend" => Self::Extend,
            "truncate" => Self::Truncate,
            "remove_range" => Self::RemoveRange,
            "clear" => Self::Clear,
            "reverse" => Self::Reverse,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Insert => "insert",
            Self::Remove => "remove",
            Self::Append => "append",
            Self::Extend => "extend",
            Self::Truncate => "truncate",
            Self::RemoveRange => "remove_range",
            Self::Clear => "clear",
            Self::Reverse => "reverse",
        }
    }

    /// The names of the arguments, and for each one its type if it goes into the list. The others are
    /// positions, which can be any integer.
    pub fn params(self, item: &Type) -> Vec<(&'static str, Option<Type>)> {
        let list = || Type::List(Box::new(item.clone()));
        match self {
            Self::Insert => vec![("index", None), ("item", Some(item.clone()))],
            Self::Remove => vec![("index", None)],
            Self::Append => vec![("list", Some(list()))],
            Self::Extend => vec![("items", Some(Type::make_ref(false, list())))],
            Self::Truncate => vec![("len", None)],
            Self::RemoveRange => vec![("start", None), ("end", None)],
            Self::Clear | Self::Reverse => Vec::new(),
        }
    }
}

// The checker relies on what these built-in functions do. No declared function can have such a name, also not a method of
// a type that is called `map`.
pub const REPLACE: &str = "::replace";
/// The same for the built-in `same_place`.
pub const SAME_PLACE: &str = "::same_place";
const EXTEND: &str = "::list.extend";
pub const GET_OR_INSERT: &str = "::map.get_or_insert";

#[derive(Debug, Clone)]
pub struct FnSig {
    /// `rename`, or `User.rename` for a function written inside `User`.
    pub name: String,
    /// True if the first parameter is `self`, `&self` or `&mut self`.
    pub has_self: bool,
    pub params: Vec<(String, Type, Span)>,
    /// For each parameter, the other parameters whose borrows may be stored in it.
    pub param_from: Vec<Vec<FromSource>>,
    pub return_type: Type,
    /// Sources written after the return type (`None` when there is no `from`). In one version of a
    /// generic function the list can be empty, because none of the written ones can lend a borrow.
    pub return_from: Option<Vec<FromSource>>,
    pub error_type: Option<Type>,
    /// Sources written after the error type, in the same way.
    pub error_from: Option<Vec<FromSource>>,
    /// The results that hold only what the values of the type `Self` that went in already held. For a function of a
    /// trait that gives a `Self` without a `from` (see `ProgramChecker::settle_self`).
    pub gives_held: Vec<Gives>,
    /// True for the call of a closure that uses something from outside.
    pub is_closure: bool,
    pub span: Span,
    pub places: SigPlaces,
}

/// Where the parts of a signature are written, for messages that point at them. They are empty for
/// something built in, and for a part that isn't there.
#[derive(Debug, Clone, Copy, Default)]
pub struct SigPlaces {
    pub name: Span,
    /// The type after `->`.
    pub result: Span,
    /// The type after `fails`.
    pub error: Span,
}

impl FnSig {
    /// The type of a call: with an error type, what it gives is a `T fails E`.
    pub fn result(&self) -> Type {
        match &self.error_type {
            Some(err) => Type::Fallible { ok: Box::new(self.return_type.clone()), err: Box::new(err.clone()) },
            None => self.return_type.clone(),
        }
    }

    /// True for `os.exit`: the program ends there, so nothing after it runs.
    pub fn never_returns(&self) -> bool {
        self.name == "std/os::exit"
    }

    /// The `string` of a type without an `impl Debug`.
    pub fn string_of(ty: &Type) -> Self {
        Self::built_in("string", [("self", Type::make_ref(false, ty.clone()))], Type::Str)
    }

    /// The `equals` of a type that has none itself, with the parameters `names`.
    pub fn equals_of(ty: &Type, names: &[&str]) -> Self {
        let params = names.iter().map(|name| (*name, Type::make_ref(false, ty.clone())));
        Self::built_in(EQUALS, params, Type::Bool)
    }

    /// Something built in that is called like a declared function. A method has a first parameter `self`.
    fn built_in<'n>(name: &str, params: impl IntoIterator<Item = (&'n str, Type)>, return_type: Type) -> Self {
        let params = params.into_iter().map(|(name, ty)| (name.to_string(), ty, Span::default()));
        let params: Vec<_> = params.collect();
        Self {
            name: name.to_string(),
            has_self: params.first().is_some_and(|(name, ..)| name == "self"),
            param_from: vec![Vec::new(); params.len()],
            params,
            return_type,
            return_from: None,
            error_type: None,
            error_from: None,
            gives_held: Vec::new(),
            is_closure: false,
            span: Span::default(),
            places: SigPlaces::default(),
        }
    }

    /// `fn extend(&mut self from items, items: &[T])` of a list. Without pointers in a `T`, there is nothing
    /// that `self` could keep.
    pub fn extend(list: Type, keeps_pointers: bool) -> Self {
        let params = [("self", Type::make_ref(true, list.clone())), ("items", Type::make_ref(false, list))];
        let mut sig = Self::built_in(EXTEND, params, Type::Void);
        if keeps_pointers {
            sig.param_from[0].push(FromSource { param: 1, fields: Vec::new() });
        }
        sig
    }

    /// `fn retain(&mut self, f: &mut fn(&T) -> bool)` or `sort_by` of a list. The closure gets each item as `gets`.
    pub fn on_list(op: ItemsOp, list: Type, gets: Type) -> Self {
        let f = FnType::of_closure(vec![gets; op.items()], Type::Bool);
        let params = [("self", Type::make_ref(true, list)), ("f", Type::make_ref(true, Type::Fn(Box::new(f))))];
        Self::built_in(op.name(), params, Type::Void)
    }

    /// `fn next_key(&self, at: &mut usize) -> &K?` of a map.
    pub fn next_key(key: Type, value: Type) -> Self {
        let result = Type::Optional(Box::new(Type::make_ref(false, key.clone())));
        let map = Type::make_ref(false, Type::Map(Box::new(key), Box::new(value)));
        let at = Type::make_ref(true, Type::Int(IntType::Usize));
        Self::built_in("map.next_key", [("self", map), ("at", at)], result)
    }

    /// `fn get_or_insert(&mut self from key, value, key: K, value: V) -> &mut V` of a map. With `str` keys, this is the one for
    /// a key that the map only reads: `key` is a `&str`, and the map copies the text if it doesn't have the key yet.
    pub fn get_or_insert(key: Type, value: Type, keeps: [bool; 2]) -> Self {
        let map = Type::make_ref(true, Type::Map(Box::new(key.clone()), Box::new(value.clone())));
        let is_copied = key == Type::Str;
        let key = if is_copied { Type::StrView } else { key };
        let params = [("self", map), ("key", key), ("value", value.clone())];
        let mut sig = Self::built_in(GET_OR_INSERT, params, Type::make_ref(true, value));
        let kept = [keeps[0] && !is_copied, keeps[1]].into_iter().zip(1..).filter(|(keeps, _)| *keeps);
        sig.param_from[0].extend(kept.map(|(_, param)| FromSource { param, fields: Vec::new() }));
        sig
    }

    /// `fn replace(place: &mut T from value, value: T) -> T from place`. Its result was in the place
    /// before, so it doesn't point at the place itself.
    pub fn replace(ty: Type) -> Self {
        let whole = |param| vec![FromSource { param, fields: Vec::new() }];
        let place = Type::make_ref(true, ty.clone());
        let mut sig = Self::built_in(REPLACE, [("place", place), ("value", ty.clone())], ty);
        sig.param_from[0] = whole(1);
        sig.return_from = Some(whole(0));
        sig
    }

    /// `fn same_place(a: &T, b: &T) -> bool`
    pub fn same_place(ty: Type) -> Self {
        let pointer = Type::make_ref(false, ty);
        Self::built_in(SAME_PLACE, [("a", pointer.clone()), ("b", pointer)], Type::Bool)
    }

    /// Every parameter a result can borrow from: the ones in its `from`, `self` for a method that has
    /// none, or all of them, and whatever the function can store in those.
    pub fn result_sources(&self, written: Option<&[FromSource]>) -> Vec<FromSource> {
        let whole = |param| FromSource {
            param,
            fields: Vec::new(),
        };
        self.with_stored(if let Some(written) = written {
            written.to_vec()
        } else if self.has_self {
            vec![whole(0)]
        } else {
            (0..self.params.len()).map(whole).collect()
        })
    }

    /// Everything that `what` can borrow from.
    pub fn sources_of(&self, what: Gives) -> Vec<FromSource> {
        match what {
            Gives::Result => self.result_sources(self.return_from.as_deref()),
            Gives::Error => self.result_sources(self.error_from.as_deref()),
            Gives::Stored(param) => self.store_sources(param),
        }
    }

    /// The type of `what`. For a parameter that is the data its pointer leads to.
    pub fn type_of(&self, what: Gives) -> Option<&Type> {
        match what {
            Gives::Result => Some(&self.return_type),
            Gives::Error => self.error_type.as_ref(),
            Gives::Stored(param) => match &self.params[param].1 {
                Type::Ref { mutable: true, inner } => Some(inner),
                _ => None,
            },
        }
    }

    /// Everything the function can give.
    pub fn gives(&self) -> impl Iterator<Item = Gives> + use<> {
        let error = self.error_type.is_some().then_some(Gives::Error);
        [Gives::Result].into_iter().chain(error).chain((0..self.params.len()).map(Gives::Stored))
    }

    /// Every other parameter whose borrows can end up in `param`. With `a from k` and `b from a`, the
    /// function can store `k` in `a` first, and then in `b`.
    pub fn store_sources(&self, param: usize) -> Vec<FromSource> {
        let mut out = self.with_stored(self.param_from[param].clone());
        out.retain(|source| source.param != param);
        out
    }

    /// How `path` inside a parameter is written, up to the first pointer in it: `p.text`.
    pub fn source_name(&self, param: usize, path: &[String]) -> String {
        let mut name = self.params[param].0.clone();
        for step in path.iter().take_while(|step| *step != HOP) {
            name = format!("{name}.{step}");
        }
        name
    }

    fn with_stored(&self, mut out: Vec<FromSource>) -> Vec<FromSource> {
        if self.name == REPLACE {
            // Its result was in the place before the new value.
            return out;
        }
        let mut next = 0;
        while next < out.len() {
            for stored in &self.param_from[out[next].param] {
                if !out.contains(stored) {
                    out.push(stored.clone());
                }
            }
            next += 1;
        }
        out
    }
}

/// The type of a function value, such as `fn(&[str], &str) -> &str`.
///
/// `FnType::new` brings every `from` into one form, so two of these are equal if they were written
/// differently but mean the same. That form only goes by how the types look, and not by what the
/// fields of a struct are, because a type has to mean the same before those are known.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FnType {
    pub params: Vec<Type>,
    /// For each parameter, everything that can be stored in it.
    pub param_from: Vec<Vec<FromSource>>,
    pub return_type: Type,
    /// What the result can borrow from. None if that is every parameter.
    pub return_from: Option<Vec<FromSource>>,
    pub error_type: Option<Type>,
    pub error_from: Option<Vec<FromSource>>,
    /// The `fn(int) -> bool` of a `&fn(int) -> bool`. It can be a closure with variables of its own, so nobody knows how
    /// large it is, and it is only ever behind a pointer. In a `&(fn(int) -> bool)` it is a variable with a function.
    pub is_closure: bool,
}

impl FnType {
    /// The type of a closure whose `data` is the parameter `data` in C.
    pub fn without_data(&self, data: usize) -> Self {
        let mut own = self.clone();
        own.params.remove(data);
        own.param_from.remove(data);
        own
    }

    /// The type of a closure whose result can point at anything.
    pub fn of_closure(params: Vec<Type>, return_type: Type) -> Self {
        Self {
            param_from: vec![Vec::new(); params.len()],
            params,
            return_type,
            return_from: None,
            error_type: None,
            error_from: None,
            is_closure: true,
        }
    }

    /// The type that a function with this signature has as a value.
    pub fn new(sig: &FnSig) -> Self {
        let params: Vec<Type> = sig.params.iter().map(|(_, ty, _)| ty.clone()).collect();
        let in_one_form = |mut sources: Vec<FromSource>| {
            sources.retain(|s| params[s.param].may_hold_borrow());
            // A shorter path comes first, and covers the longer ones. But with a `&mut`, a longer one can
            // say that a result points into that field (see `TypeRegistry::is_taken_out`).
            sources.sort();
            sources.dedup();
            let mut out: Vec<FromSource> = Vec::new();
            for source in sources {
                let by_mut = matches!(params[source.param], Type::Ref { mutable: true, .. });
                if by_mut || !out.iter().any(|s| s.covers(source.param, &source.fields)) {
                    out.push(source);
                }
            }
            out
        };
        let result = |ty: &Type, written: Option<&[FromSource]>| {
            if !ty.may_hold_borrow() {
                return None;
            }
            let sources = in_one_form(sig.result_sources(written));
            let mut can_lend = (0..params.len()).filter(|i| params[*i].may_hold_borrow());
            let is_all = can_lend.all(|i| sources.iter().any(|s| s.covers(i, &[])))
                && sources.iter().all(|s| s.fields.is_empty());
            (!is_all).then_some(sources)
        };
        let stored = |i: usize| match params[i].may_be_stored_in() {
            true => in_one_form(sig.store_sources(i)),
            false => Vec::new(),
        };
        Self {
            param_from: (0..params.len()).map(stored).collect(),
            return_from: result(&sig.return_type, sig.return_from.as_deref()),
            error_from: sig.error_type.as_ref().and_then(|ty| result(ty, sig.error_from.as_deref())),
            return_type: sig.return_type.clone(),
            error_type: sig.error_type.clone(),
            params,
            is_closure: false,
        }
    }

    /// The type written as `f`, given what the types in it are. A wrong name after a `from` is left out:
    /// `FromCheck` reports it.
    pub fn from_written(f: &FnTypeExpr, params: Vec<Type>, return_type: Type, error_type: Option<Type>) -> Self {
        let source = |path: &FromPath| {
            let mut names = f.params.iter().map(|p| p.name.as_ref().map(|n| &n.name));
            Some(FromSource {
                param: names.position(|n| n == Some(&path.param.name))?,
                fields: path.fields.iter().map(|f| f.name.clone()).collect(),
            })
        };
        let sources = |paths: &[FromPath]| paths.iter().filter_map(source).collect::<Vec<_>>();
        let of_result = |paths: &[FromPath]| {
            let found = sources(paths);
            let is_nothing = paths.iter().any(|p| p.param.name == NOTHING);
            (is_nothing || !found.is_empty()).then_some(found)
        };
        let ty = Self::new(&FnSig {
            name: String::new(),
            has_self: false,
            param_from: f.params.iter().map(|p| sources(&p.from)).collect(),
            params: params.into_iter().map(|ty| (String::new(), ty, Span::default())).collect(),
            return_type,
            return_from: of_result(&f.return_from),
            error_type,
            error_from: of_result(&f.error_from),
            gives_held: Vec::new(),
            is_closure: false,
            span: Span::default(),
            places: SigPlaces::default(),
        });
        Self { is_closure: f.is_closure, ..ty }
    }

    /// A signature to check a call of such a function with. In messages it is called `name`.
    pub fn to_sig(&self, name: &str) -> FnSig {
        let param = |(i, ty): (usize, &Type)| (Self::param_name(i), ty.clone(), Span::default());
        FnSig {
            name: name.to_string(),
            has_self: false,
            params: self.params.iter().enumerate().map(param).collect(),
            param_from: self.param_from.clone(),
            return_type: self.return_type.clone(),
            return_from: self.return_from.clone(),
            error_type: self.error_type.clone(),
            error_from: self.error_from.clone(),
            gives_held: Vec::new(),
            is_closure: false,
            span: Span::default(),
            places: SigPlaces::default(),
        }
    }

    /// The types it is made of.
    pub fn types(&self) -> impl Iterator<Item = &Type> {
        self.params.iter().chain([&self.return_type]).chain(&self.error_type)
    }

    /// The same type without any `from`. Values go between types that differ only in that.
    pub fn without_from(&self) -> Self {
        fn plain(ty: &Type) -> Type {
            match ty {
                Type::Fn(f) => Type::Fn(Box::new(f.without_from())),
                Type::Ref { mutable, inner } => Type::make_ref(*mutable, plain(inner)),
                Type::List(item) => Type::List(Box::new(plain(item))),
                Type::Array(item, len) => Type::Array(Box::new(plain(item)), *len),
                Type::Optional(inner) => Type::Optional(Box::new(plain(inner))),
                Type::Map(key, value) => Type::Map(Box::new(plain(key)), Box::new(plain(value))),
                Type::Fallible { ok, err } => Type::Fallible { ok: Box::new(plain(ok)), err: Box::new(plain(err)) },
                _ => ty.clone(),
            }
        }
        Self {
            params: self.params.iter().map(plain).collect(),
            param_from: vec![Vec::new(); self.params.len()],
            return_type: plain(&self.return_type),
            return_from: None,
            error_type: self.error_type.as_ref().map(plain),
            error_from: None,
            is_closure: self.is_closure,
        }
    }

    pub fn has_from(&self) -> bool {
        let stores = self.param_from.iter().any(|sources| !sources.is_empty());
        stores || self.return_from.is_some() || self.error_from.is_some()
    }

    /// Parameters only have a name when there is a `from`. `a` is the first one.
    pub fn param_name(i: usize) -> String {
        match u8::try_from(i) {
            Ok(i) if i < 26 => char::from(b'a' + i).to_string(),
            _ => format!("p{i}"),
        }
    }
}

impl fmt::Display for FnType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let with_from = |ty: &Type, sources: Option<&[FromSource]>| {
            let Some(sources) = sources else {
                return ty.to_string();
            };
            let source = |s: &FromSource| {
                let name = Self::param_name(s.param);
                s.fields.iter().fold(name, |path, field| format!("{path}.{field}"))
            };
            // Nothing is left in one version of generic code, if what was written can't lend anything.
            let sources = match sources {
                [] => NOTHING.to_string(),
                _ => sources.iter().map(source).collect::<Vec<_>>().join(", "),
            };
            format!("{} from {sources}", ty.before_more())
        };
        let names = self.has_from();
        write!(f, "fn(")?;
        for (i, (ty, from)) in self.params.iter().zip(&self.param_from).enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            if names {
                write!(f, "{}: ", Self::param_name(i))?;
            }
            write!(f, "{}", with_from(ty, (!from.is_empty()).then_some(from)))?;
        }
        write!(f, ")")?;
        let result = with_from(&self.return_type, self.return_from.as_deref());
        match (&self.return_type, &self.error_type) {
            (Type::Void, _) => {}
            (ty, Some(_)) if ty.as_fn().is_some() => write!(f, " -> ({result})")?,
            _ => write!(f, " -> {result}")?,
        }
        match &self.error_type {
            Some(err) => write!(f, " fails {}", with_from(err, self.error_from.as_deref())),
            None => Ok(()),
        }
    }
}

/// What a type shows after `from` if a result can't borrow from any parameter.
pub const NOTHING: &str = "nothing";

/// Conservative maximum stack size for a single fixed-size array (`[T; N]`), in bytes (2 MiB).
/// Prevents arithmetic overflow in `N * sizeof(T)` and stack overflow at runtime.
pub const MAX_ARRAY_BYTES: usize = 2 * 1024 * 1024;

/// The name of one version of a generic type or function: `Stack[i64]`. Every type is written the
/// same way each time, so two versions have the same name only if they are the same.
pub fn version_name(template: &str, args: &[Type]) -> String {
    if args.is_empty() {
        return template.to_string();
    }
    let args: Vec<String> = args.iter().map(Type::to_string).collect();
    format!("{template}[{}]", args.join(", "))
}

/// The type to expect of `value` in `list.contains(value)`: `&u8` for `&2` in a list of `u8`.
pub fn item_expected(value: &Expr, item: &Type) -> Type {
    match (&value.kind, item) {
        (_, Type::Ref { .. }) => item.clone(),
        (ExprKind::Unary { op: UnaryOp::Ref, .. }, _) => Type::make_ref(false, item.clone()),
        _ => item.clone(),
    }
}

/// The type that `made` should have in `&made`, where the pointer should have the type `expected`:
/// `[int]` for the `[]` in `count(&[])`. A place such as `&user.name` already has a type. Behind the `&` of a `&fn(..)`,
/// there is a function that is a value like any other.
pub fn pointee_expected<'t>(made: &Expr, expected: Option<&'t Type>) -> Option<Cow<'t, Type>> {
    let is_place = match &made.kind {
        ExprKind::Ident(_) | ExprKind::Field { .. } | ExprKind::Index { .. } => true,
        ExprKind::Unary { op, .. } => *op == UnaryOp::Deref,
        _ => false,
    };
    let mut ty = expected.filter(|_| !is_place)?;
    if let Type::Optional(inner) = ty {
        ty = inner;
    }
    match ty {
        Type::Ref { inner, .. } => Some(match &**inner {
            Type::Fn(f) if f.is_closure => {
                Cow::Owned(Type::Fn(Box::new(FnType { is_closure: false, ..(**f).clone() })))
            }
            inner => Cow::Borrowed(inner),
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConstVal {
    /// `(magnitude, negative, int_type)`. Zero always has `negative = false`.
    Int(u128, bool, IntType),
    Float(f64, FloatType),
    Char(char),
    Bool(bool),
    StrView(String),
    Array {
        elem_ty: Type,
        elems: Vec<ConstVal>,
    },
    ArrayRepeat {
        elem_ty: Type,
        elem: Box<ConstVal>,
        len: usize,
    },
    /// Only the header of C has it. `c_code::ask` puts the real value here before the program is built.
    InC,
}

impl ConstVal {
    /// The literal with this value, and whether there is a `-` in front of it. Nothing for an array, and as long as only
    /// C knows the value.
    pub fn as_literal(&self) -> Option<(bool, Literal)> {
        Some(match self {
            ConstVal::Int(value, neg, _) => (*neg, Literal::Int { value: *value, suffix: None }),
            ConstVal::Float(value, ty) => {
                let (size, single) = (value.abs(), value.abs() as f32);
                // As it would be written: `0.1`, and not `0.10000000149011612`.
                let short = if *ty == FloatType::F32 { single.to_string().parse().ok() } else { None };
                (value.is_sign_negative(), Literal::Float { value: short.unwrap_or(size), single, suffix: None })
            }
            ConstVal::Char(c) => (false, Literal::Char(*c)),
            ConstVal::Bool(b) => (false, Literal::Bool(*b)),
            ConstVal::StrView(text) => (false, Literal::Str(text.clone())),
            ConstVal::Array { .. } | ConstVal::ArrayRepeat { .. } | ConstVal::InC => return None,
        })
    }
}

/// The value in an arm of a `when`.
#[derive(Debug, Clone, PartialEq)]
pub struct ConstArm {
    pub value: ArmValue,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArmValue {
    /// Written so that equal values are the same text, see `literal_value`. The name of the constant comes after it.
    Known(String, Option<String>),
    /// The whole numbers or letters that the arm stands for, and how it is written.
    Numbers(Ends, String),
    /// The full name of a constant of C.
    InC(String),
}

/// The value of a pattern, written so that equal values are the same text.
pub fn literal_value(neg: bool, lit: &Literal) -> String {
    let sign = if neg { "-" } else { "" };
    match lit {
        Literal::Int { value: 0, .. } => "0".to_string(),
        Literal::Int { value, .. } => format!("{sign}{value}"),
        Literal::Float { value, .. } if *value == 0.0 => "0.0".to_string(),
        Literal::Float { value, .. } => format!("{sign}{value:?}"),
        Literal::Bool(b) => b.to_string(),
        Literal::Char(c) => format!("{c:?}"),
        Literal::Str(s) => format!("{s:?}"),
        Literal::None => "none".to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct ConstDef {
    pub name: String,
    pub ty: Type,
    pub value: ConstVal,
    /// The place of the name where the constant is declared.
    pub span: Span,
}

/// True if a part of `ty` is not known, like the items of `[]`.
pub fn has_unknown_ty(ty: &Type) -> bool {
    match ty {
        Type::Unknown => true,
        Type::Optional(i) | Type::List(i) | Type::Array(i, _) | Type::Ref { inner: i, .. } => {
            has_unknown_ty(i)
        }
        Type::Map(k, v) => has_unknown_ty(k) || has_unknown_ty(v),
        _ => false,
    }
}

/// True for types permitted on top-level compile-time `const` declarations.
pub fn is_const_type(ty: &Type) -> bool {
    match ty {
        Type::Int(_) | Type::Float(_) | Type::Char | Type::Bool | Type::StrView => true,
        Type::Array(elem, _) => is_const_type(elem),
        _ => false,
    }
}

/// Why a type can't be the key of a map.
#[derive(Debug, Clone, PartialEq)]
pub struct NoKey {
    /// The type that can't, which is the key itself or the type of a field somewhere in it.
    pub ty: Type,
    pub why: WhyNoKey,
    /// The way from the key to that field.
    pub fields: Vec<FieldOnTheWay>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldOnTheWay {
    /// The name of the field, or of the variant that it is in.
    pub name: String,
    pub part: PartOfKey,
    pub ty: Type,
    pub at: Span,
}

impl NoKey {
    fn inside(mut self, part: PartOfKey, name: &str, ty: &Type, at: Span) -> Self {
        self.fields.insert(0, FieldOnTheWay { name: name.to_string(), part, ty: ty.clone(), at });
        self
    }
}

/// Where a part of a key is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartOfKey {
    Field,
    Variant,
    /// What the `key` of an `impl Hashable` gives.
    Key,
}

/// The state of a search for what can't be a key. See `TypeRegistry::no_key`.
struct KeySearch<'s> {
    /// The types around the one that is looked at.
    around: Vec<String>,
    /// The types that can be a key.
    fine: HashSet<String>,
    here: &'s [Limit],
    /// Whether this type parameter can't be a key.
    is_wrong_param: &'s mut dyn FnMut(&str) -> bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyNoKey {
    /// No value of this kind of type can be a key, such as a `float` or a list.
    Kind,
    ContainsItself,
    /// A map can't know which fields its `equals` looks at.
    OwnEquals,
    /// A union of C, or a struct of C that has more fields than it says.
    UnknownParts,
    /// A type parameter, and its limit doesn't say that it can be a key.
    Limit,
    /// The `key` of its `impl Hashable` gives the type itself again.
    KeyGivesItself,
}

/// A table with a number for what is in it. Whoever can change the table gives it a new number, one that no table has had
/// yet. So two tables with the same number are the same, and what was worked out with one of them is still right.
#[derive(Debug, Default, Clone)]
pub struct Watched<T> {
    table: T,
    /// 0 for a new table, which is empty.
    version: u64,
}

impl<T> Deref for Watched<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.table
    }
}

impl<T> DerefMut for Watched<T> {
    fn deref_mut(&mut self) -> &mut T {
        static LAST: AtomicU64 = AtomicU64::new(0);
        self.version = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        &mut self.table
    }
}

/// Holds all resolved top-level declarations for type, ownership, and lifetime queries.
#[derive(Debug, Default, Clone)]
pub struct TypeRegistry {
    pub structs: Watched<HashMap<String, StructDef>>,
    pub enums: Watched<HashMap<String, EnumDef>>,
    pub functions: HashMap<String, FnSig>,
    pub consts: HashMap<String, ConstDef>,
    /// Constants with a mistake. That was reported, so using them isn't another one.
    pub wrong_consts: HashSet<String>,
    /// Where each file of the program starts. The full name of something in C has the number of its file.
    pub file_starts: Vec<usize>,
    /// See `Program::renamed`.
    pub renamed: HashSet<usize>,
    /// See `Program::text_goes_to`.
    pub text_goes_to: HashMap<usize, String>,
    /// The functions of `Program::left_out` by their names, for the later stages.
    pub left_out: HashSet<String>,
    /// One of those that is used after all. Then the program has to be checked with all functions.
    pub missed: Option<String>,
    /// The arms of each `when` with a constant of C in it. Two arms can have the same value, and only the C header
    /// tells which ones, so `c_code::ask` looks for that.
    pub c_arms: Vec<Vec<ConstArm>>,
    /// Which of these write over a pointer is only known when clang has said where the fields are.
    pub union_changes: Vec<UnionChange>,
    /// Where the values of the C constants and the places of the fields in C structs come from.
    pub c_answered: crate::c_code::Answered,

    /// Inline value-containment SCC index for every named type (Struct or Enum).
    pub inline_scc_id: HashMap<String, usize>,
    /// Named types participating in an inline value-containment cycle
    /// (through struct fields, non-zero fixed arrays, optionals, or enum payloads).
    pub inline_cycle_types: HashSet<String>,
    /// Named types participating in ANY owned-containment cycle (including lists and maps),
    /// requiring iterative (stack-safe) drop, copy, and equality helpers.
    pub owned_cycle_types: HashSet<String>,
    /// Owned-containment SCC index for types in `owned_cycle_types`.
    pub owned_scc_id: HashMap<String, usize>,
    /// Sorted member names of each owned-cycle SCC.
    pub owned_sccs: Vec<Vec<String>>,
    /// Named types (structs and enums) that are constructible (have a finite base case). Used to reject
    /// uninhabited recursive types like `enum Bad { Loop(Bad) }`.
    pub constructible: HashSet<String>,
    /// The sizes of named types that are known already, see `find_size`.
    sizes: HashMap<String, usize>,

    /// The type parameters of every generic struct and enum. Those aren't types by themselves, so they
    /// aren't in `structs` or `enums`: only their versions are, under names such as `Stack[i64]`.
    pub generic_types: HashMap<String, Vec<String>>,
    /// Each version of a generic type: `Stack[i64]` is `Stack` with `i64`.
    pub instances: HashMap<String, (String, Vec<Type>)>,
    /// Versions that were refused, because writing them out would never end.
    pub refused: HashSet<String>,
    /// The generic function that each version was written out from.
    pub written_from: HashMap<String, String>,
    /// What the generic functions only take out of a parameter (see `is_taken_out`).
    pub taken_out: HashSet<(String, Gives, FromSource)>,
    /// The types that stand in for `T` while a generic function is checked by itself.
    pub stand_ins: Watched<HashSet<String>>,
    /// The ones with a limit in the function that is checked now. They are moved and not copied, because a type with
    /// the trait could be one that can't be copied. See `limit`.
    pub limited: Watched<HashSet<String>>,
    /// Those of them that can be keys of a map, because their limit is `Hashable`.
    pub keyed: HashSet<String>,
    /// Loops, `when` bindings and `else` in generic code where the type of the item doesn't depend on
    /// a type parameter, so they work as they do in ordinary code.
    pub settled_sites: HashSet<Span>,
    /// Every `try` and `else` in a generic function whose error is a type parameter. In a version, that can be nothing.
    pub open_errors: HashSet<Span>,
    /// The other ones, where the item always comes as a pointer.
    pub pointer_sites: HashSet<Span>,
    /// The type of every `if`, `when` and `? :` that gives a value, and of every function value that is
    /// called, by function and place. Only the checker works out how the types of branches fit
    /// together, and what is called.
    pub expr_types: HashMap<String, HashMap<Span, Type>>,
    /// Every `word.copy()` that gives a `str` although `word` is a pointer to a `&str` or a `&mut str`, because a `str` is
    /// needed there, by function and place.
    pub text_copies: HashMap<String, HashSet<Span>>,
    /// Every `word.copy()` as a key for `get_or_insert` that the map only makes if the key is new, by function and place.
    pub late_copies: HashMap<String, HashSet<Span>>,
    /// Every `p.a` that moves the field out of `p`, by function and place.
    pub moved_fields: HashMap<String, HashSet<Span>>,
    /// The default value of each parameter and field that has one, by its place: the one in the `params` of a function or in
    /// the `fields` of a struct. None if it is wrong, which is reported there.
    pub defaults: HashMap<Span, Option<Expr>>,
    /// The program with every version written out, if it has anything generic.
    pub expanded: Option<Program>,
    /// Without anything generic: the functions and tests that changed while they were checked, by their keys. All others are
    /// as they are written, so the program doesn't have to be copied for them.
    pub changed: HashMap<String, FnDecl>,
    /// With anything generic: the keys of the functions that didn't change. They have no body in `expanded`, because it is the
    /// one in the program.
    pub as_written: HashSet<String>,
    /// The fields and methods without `pub`, `User.id` and `User.rename()`, with the places of their names.
    pub private: HashMap<String, Span>,
    /// The functions whose body the compiler makes for a type of the user. They can use its private fields,
    /// because that is checked where the user calls them.
    pub made: HashSet<String>,
    /// The traits, by their full names.
    pub traits: HashMap<String, TraitDef>,
    /// The `impl`s for each type, by the name it is declared with, or `i64` for a built-in one.
    pub impls: HashMap<String, Arc<Impls>>,
    /// The limits of each generic function and type that has any, by the name it is declared with.
    pub limits: HashMap<String, Vec<Limit>>,
    /// The trait that a call in generic code means because of a limit, by the place of the function's name.
    pub by_limit: HashMap<Span, String>,
    /// What `fields()` of an `impl Codable` says, by the name that the struct is declared with.
    pub json_fields: HashMap<String, JsonFields>,
    /// The types with their own `encode` or `decode`, by the name that they are declared with.
    pub own_json: HashMap<String, OwnJson>,
    /// The structs with a `new()` and an `is_empty()`, by the name that they are declared with, and whether every module can
    /// call the two. `OmitEmpty` can be used for them. Empty in a program without an `impl Codable`.
    pub can_be_empty: HashMap<String, bool>,
    /// Where the name of each struct, enum and trait is declared, also of generic ones.
    pub type_places: HashMap<String, Span>,
    /// The structs with an `auto fn close(self)`, by the name they are declared with.
    pub auto_close: HashSet<String>,
    /// The types with an `equals`, by the name they are declared with.
    pub own_equals: HashSet<String>,
    /// The types with an `impl Hashable`, by the name they are declared with.
    pub own_keys: HashMap<String, OwnKey>,
    /// The structs of C.
    pub c_structs: HashSet<String>,
    /// Those of them that have fields in Kraken, and where C has these. `c_code::ask` fills that in, and until then it's
    /// empty. Of the other structs, a program can only have a pointer.
    pub c_layouts: HashMap<String, CLayout>,
    /// The functions that are written in C.
    pub c_functions: HashSet<String>,
    /// Those of them that take or give a struct, and that clang says a program can call by their name in C.
    pub c_by_name: HashSet<String>,
    /// What each parameter of a C function is, if one of them is a `clicked.data`.
    pub c_params: HashMap<String, Vec<CParam>>,
    /// The types of function values that can be a closure with variables of its own. Such a value has a counter, see
    /// `is_counted`. Each type is here without its `from`.
    pub counted: HashSet<FnType>,
}

/// The largest struct that a function can get in registers. With only decimal numbers, it can be twice as large on ARM.
const IN_REGISTERS: usize = 16;

/// Whether a function in C gets the address for a larger result like a first argument. On ARM it has a register of its own.
pub const RESULT_BY_ADDRESS: bool = cfg!(target_arch = "x86_64");
/// Whether a function of the program gets the address of a value that is too large for registers. On x86-64, C copies the
/// value onto the stack for each call. On ARM it gives an address by itself, and four `f64` go in registers.
pub const ARGUMENT_BY_ADDRESS: bool = cfg!(target_arch = "x86_64");

/// How a struct of C goes from the program to the small function that calls C, or back. In which registers it is depends
/// on the type of each field: two `f32` can be in two of them, and an `f32` with an `i32` is in one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CWay {
    /// Both know everything about it.
    Itself,
    /// As this many numbers of 8 bytes, because the program doesn't know all of its fields.
    Words(usize),
    Pointer,
}

/// Where a struct of C has its fields, as clang says it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CLayout {
    /// `union`: all fields are in the same place.
    pub is_union: bool,
    /// `..`: C has more fields than the program knows.
    pub has_more: bool,
    pub size: usize,
    pub align: usize,
    /// In the order of the declaration.
    pub fields: Vec<CPlace>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CPlace {
    pub at: usize,
    pub size: usize,
    pub align: usize,
}

/// A parameter of a C function with a `clicked.data`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CParam {
    /// The call gives it.
    Given,
    /// A function that the call gives, and that gets its `data` as the parameter with this number.
    Function { data: usize },
    /// The `data` of the parameter with this number. The call leaves it out.
    Data { of: usize },
    /// The function with which C frees the `data` of the parameter with this number. The call leaves it out, too.
    Free { of: usize },
}

/// A step from a union of C to a part of it.
#[derive(Debug, Clone, PartialEq)]
pub enum UnionStep {
    Field(String),
    /// An item of an array. Without a number, only the running program knows which one.
    Item(Option<u128>),
}

/// A place where the program changes a part of a union of C, or gets a pointer that can.
#[derive(Debug, Clone, PartialEq)]
pub struct UnionChange {
    pub union: String,
    pub path: Vec<UnionStep>,
    pub span: Span,
}

/// `trait Shape { ... }`.
#[derive(Debug, Clone)]
pub struct TraitDef {
    pub is_pub: bool,
    /// Where its name is declared.
    pub span: Span,
    pub functions: Vec<TraitFn>,
    /// See `TraitDecl::seen_in`.
    pub seen_in: Option<Vec<Span>>,
}

impl TraitDef {
    /// True if its functions can be called on a value in the file around `at`.
    pub fn is_seen_at(&self, at: Span) -> bool {
        let is_in = |file: &Span| file.start <= at.start && at.start <= file.end;
        self.seen_in.as_ref().is_none_or(|files| files.iter().any(is_in))
    }
}

/// One function that a trait asks for.
#[derive(Debug, Clone)]
pub struct TraitFn {
    pub name: Ident,
    pub has_self: bool,
    /// `&` for `&self`, `&mut ` for `&mut self`, and nothing for `self`.
    pub sign: &'static str,
}

/// `impl Shape for Circle { ... }`.
#[derive(Debug, Clone)]
pub struct ImplDef {
    /// The full name of the trait.
    pub of_trait: String,
    /// Up to the `{`.
    pub span: Span,
    /// The functions of the trait, each with the name that the type has it under. That is the same one if the type
    /// itself has the function.
    pub functions: HashMap<String, String>,
    /// The functions of the trait that are missing in the `impl` or that don't fit. That is reported at the `impl`,
    /// so calls of them report nothing more.
    pub wrong: HashSet<String>,
    /// The traits that the types in brackets must have, each with the place of the type: `Pair[T: Shape]`.
    pub limits: Vec<(usize, String)>,
}

/// The `impl`s for one type, in the order in which they were found.
#[derive(Debug, Clone, Default)]
pub struct Impls {
    all: Vec<ImplDef>,
    /// Where the `impl` of each trait is in `all`.
    by_trait: HashMap<String, usize>,
    /// Where the `impl`s are whose trait has a function with this name.
    by_function: HashMap<String, Vec<usize>>,
}

impl Impls {
    pub fn push(&mut self, def: ImplDef) {
        let at = self.all.len();
        self.by_trait.entry(def.of_trait.clone()).or_insert(at);
        for name in def.functions.keys() {
            self.by_function.entry(name.clone()).or_default().push(at);
        }
        self.all.push(def);
    }

    /// Says which names the type has these functions of the trait under.
    pub fn store_under(&mut self, of_trait: &str, names: impl Iterator<Item = (String, String)>) {
        let Some(&at) = self.by_trait.get(of_trait) else { return };
        for (name, stored) in names {
            if self.all[at].functions.insert(name.clone(), stored).is_none() {
                self.by_function.entry(name).or_default().push(at);
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &ImplDef> {
        self.all.iter()
    }

    pub fn of(&self, of_trait: &str) -> Option<&ImplDef> {
        self.by_trait.get(of_trait).map(|&at| &self.all[at])
    }

    pub fn of_mut(&mut self, of_trait: &str) -> Option<&mut ImplDef> {
        self.by_trait.get(of_trait).map(|&at| &mut self.all[at])
    }

    /// The ones whose trait has a function with this name.
    pub fn with_function(&self, name: &str) -> impl Iterator<Item = &ImplDef> {
        self.by_function.get(name).into_iter().flatten().map(|&at| &self.all[at])
    }
}

/// One trait that a type parameter must have: the `Shape` in `fn total[T: Shape](...)`.
#[derive(Debug, Clone)]
pub struct Limit {
    /// The place of the type parameter. The ones of the type around a function come first.
    pub param: usize,
    /// The full name of the type parameter.
    pub name: String,
    /// The full name of the trait. None if there is no such trait, which is reported there.
    pub of_trait: Option<String>,
    pub at: Span,
}

/// How `try` makes the error of a function out of the error of a call, if they have different types.
#[derive(Debug, Clone, PartialEq)]
pub enum Conversion {
    /// The text that `print` shows for it, for `fails str`. It was written by somebody.
    Text,
    /// The same for a type without a text of its own, which is only possible in the lines of an example.
    Shown,
    /// This function of the type `owner`, which it has because of the trait `From[..]`.
    From { owner: String, function: String, of_trait: String },
}

/// The trait of `std/json` that a type also has without an `impl`, if JSON can read and write it.
pub const CODABLE: &str = "std/json::Codable";
/// The two halves of it: only written, and only read.
pub const ENCODABLE: &str = "std/json::Encodable";
pub const DECODABLE: &str = "std/json::Decodable";
/// The trait of the language that says what `print(x)` and `f"{x}"` show. Every type has it, also without an `impl`.
pub const DEBUG: &str = "std/traits::Debug";

/// The name of its only function.
pub const STRING: &str = "string";

/// The trait of the language that says what `==` does. Every type has it that can be compared, also without an `impl`.
pub const EQUATABLE: &str = "std/traits::Equatable";
/// The name of its only function. A type can also have it without the `impl`.
pub const EQUALS: &str = "equals";

/// The trait of the language for the keys of maps. Every type has it that can be one, also without an `impl`.
pub const HASHABLE: &str = "std/traits::Hashable";
/// The function in an `impl` of it that gives what counts.
pub const KEY: &str = "key";

/// The `impl Hashable` of a type.
#[derive(Debug, Clone)]
pub struct OwnKey {
    /// The `impl`, up to the `{`.
    pub at: Span,
    /// The name of its `key` in the program, without the type. None in an empty `impl`: then all fields count.
    pub function: Option<String>,
    /// What the `impl` calls the types in the brackets.
    pub params: Vec<String>,
    /// What `key` gives.
    pub gives: Option<TypeExpr>,
    /// It has a mistake, which is reported there.
    pub is_wrong: bool,
}

/// The trait of the language for `try`: `impl From[ParseError] for AppError` makes an `AppError` out of a `ParseError`.
pub const FROM: &str = "std/traits::From";
/// The name of its only function.
pub const FROM_FN: &str = "from";
/// The function of the library that turns an error into its text.
pub const TEXT_OF: &str = "std/traits::text_of";

/// Whether a type has a trait.
#[derive(Debug, Clone, PartialEq)]
pub enum HasTrait {
    Yes,
    /// It depends on the actual type of a type parameter without limits.
    Open,
    /// `inner` lacks the trait `needs`. That is another type inside of it, if its `impl` has limits.
    No {
        inner: Type,
        needs: String,
    },
}

/// What `fields()` of an `impl Codable` says about a struct.
#[derive(Debug, Clone)]
pub struct JsonFields {
    /// The `impl`, up to the `{`.
    pub at: Span,
    /// The name of the function in the program, without the type.
    pub function: String,
    /// The module of the function.
    pub module: String,
    /// Only the fields that are in the list.
    pub fields: HashMap<String, JsonField>,
}

/// What is different about a field in JSON.
#[derive(Debug, Clone, Default)]
pub struct JsonField {
    pub name: Option<String>,
    /// Never written, but still read.
    pub omit: bool,
    /// Only written with a value.
    pub omit_none: bool,
    /// Only written if it isn't empty, and empty if it is missing.
    pub omit_empty: bool,
}

/// The own `encode` and `decode` of a type that is something else in JSON.
#[derive(Debug, Clone, Default)]
pub struct OwnJson {
    pub encode: Option<OwnHalf>,
    pub decode: Option<OwnHalf>,
}

/// One of these two functions.
#[derive(Debug, Clone)]
pub struct OwnHalf {
    /// The `impl`, up to the `{`.
    pub at: Span,
    /// The module of the `impl`. JSON can show the private fields of this module that are in the value.
    pub module: String,
    /// The name of the function in the program, without the type.
    pub function: String,
    /// What the `impl` calls the types in the brackets.
    pub params: Vec<String>,
    /// None after a mistake, which is reported at the `impl`.
    pub form: Option<OwnForm>,
    pub can_fail: bool,
}

/// What a type is in JSON. A type in here can have the names in `OwnHalf::params`.
#[derive(Debug, Clone)]
pub enum OwnForm {
    Value(TypeExpr),
    /// A list whose items come one after the other.
    Items(TypeExpr),
    /// An object whose members do.
    Members { key: TypeExpr, value: TypeExpr, each: EachMember },
}

/// What a loop over the members of an object gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EachMember {
    /// The key and the value, each by itself. That is a loop over a map.
    Two,
    /// A struct with both, or a pointer to one.
    Struct { is_pointer: bool },
}

impl OwnForm {
    pub fn types(&self) -> Vec<&TypeExpr> {
        match self {
            Self::Value(ty) | Self::Items(ty) => vec![ty],
            Self::Members { key, value, .. } => vec![key, value],
        }
    }
}

/// The type of the value that a `key` gives, which can be a pointer to it. Text is a value here.
pub fn behind_reads(ty: &Type) -> &Type {
    match ty {
        Type::Ref { mutable: false, inner } if !is_view(ty) => behind_reads(inner),
        _ => ty,
    }
}

/// See `TypeRegistry::compared`.
#[derive(Debug, Default)]
pub struct Compared {
    /// The types with their own `equals`.
    pub by_equals: BTreeSet<String>,
    /// The full name of every `key` that the keys of maps in it have. See `TypeRegistry::by_key`.
    pub by_key: BTreeSet<String>,
    /// Function values can't be compared.
    pub has_function: bool,
    /// A struct of C with fields that the program doesn't know, or a union.
    pub unknown: Option<String>,
    /// The type parameters with values in it.
    pub params: BTreeSet<String>,
}

/// What a value does with its pointers when it closes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Closing {
    /// It doesn't close, or it holds no pointers then.
    Nothing,
    /// `close` can read what they point at.
    Reads,
    /// `close` can also change it.
    Changes,
    /// `close` can also store pointers in it.
    Stores,
}

impl Closing {
    pub fn changes(self) -> bool {
        matches!(self, Closing::Changes | Closing::Stores)
    }
}

impl TypeRegistry {
    /// The numbers of the tables that say what a type holds and leads to. Answers about that stay right as long as these are
    /// the same.
    pub fn versions_of_types(&self) -> [u64; 4] {
        [self.structs.version, self.enums.version, self.stand_ins.version, self.limited.version]
    }

    /// The parameters of a C function that a call gives, each with its number in C.
    pub fn given_to_c(&self, sig: &FnSig) -> Vec<(usize, CParam)> {
        match self.c_params.get(&sig.name) {
            Some(all) => {
                let is_given = |(_, param): &(usize, CParam)| matches!(param, CParam::Given | CParam::Function { .. });
                all.iter().copied().enumerate().filter(is_given).collect()
            }
            None => (0..sig.params.len()).map(|i| (i, CParam::Given)).collect(),
        }
    }

    /// Computes inline-cycle SCCs (for automatic recursive boxing) and owned-cycle SCCs
    /// (for stack-safe iterative drop/copy/eq). Must be called once all struct/enum fields are resolved.
    pub fn analyze_recursive_types(&mut self) {
        self.inline_scc_id.clear();
        self.inline_cycle_types.clear();
        self.owned_cycle_types.clear();
        self.owned_scc_id.clear();
        self.owned_sccs.clear();
        self.constructible.clear();
        self.sizes.clear();
        self.analyze_new_types(self.structs.keys().chain(self.enums.keys()).cloned().collect());
    }

    /// Does the same for types that are new. An older type can't mention one of them, so nothing changes
    /// for the older ones, and the work doesn't grow with every type that there is.
    pub fn analyze_new_types(&mut self, mut names: Vec<String>) {
        names.retain(|name| !self.inline_scc_id.contains_key(name));
        names.sort();
        names.dedup();
        if names.is_empty() {
            return;
        }
        let known = self.inline_scc_id.len();
        let idx_of: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();

        // 1. Inline value-containment graph (struct fields, non-zero arrays, optionals, enum payloads;
        //    stops at List, Map, Ref).
        let mut inline_adj: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
        // 2. Owned-containment graph (also traverses List elements and Map values; stops at Ref).
        let mut owned_adj: Vec<Vec<usize>> = vec![Vec::new(); names.len()];

        for (u, name) in names.iter().enumerate() {
            let mut in_deps = Vec::new();
            let mut ow_deps = Vec::new();
            if let Some(s) = self.structs.get(name) {
                for (_, fty, _) in &s.fields {
                    collect_inline_containment_deps(fty, &mut in_deps);
                    collect_owned_containment_deps(fty, &mut ow_deps);
                }
            } else if let Some(e) = self.enums.get(name) {
                for v in &e.variants {
                    for (_, fty, _) in &v.fields {
                        collect_inline_containment_deps(fty, &mut in_deps);
                        collect_owned_containment_deps(fty, &mut ow_deps);
                    }
                }
            }
            for dep in in_deps {
                if let Some(&v) = idx_of.get(&dep) {
                    inline_adj[u].push(v);
                }
            }
            inline_adj[u].sort_unstable();
            inline_adj[u].dedup();

            for dep in ow_deps {
                if let Some(&v) = idx_of.get(&dep) {
                    owned_adj[u].push(v);
                }
            }
            owned_adj[u].sort_unstable();
            owned_adj[u].dedup();
        }

        // Tarjan SCC on inline graph.
        let inline_sccs = tarjan_scc(names.len(), &inline_adj);
        for (scc_idx, comp) in inline_sccs.iter().enumerate() {
            let is_cycle = comp.len() >= 2
                || (comp.len() == 1 && inline_adj[comp[0]].contains(&comp[0]));
            for &u in comp {
                let name = &names[u];
                // There are never more groups than types, so this number is new.
                self.inline_scc_id.insert(name.clone(), known + scc_idx);
                if is_cycle {
                    self.inline_cycle_types.insert(name.clone());
                }
            }
        }

        // Tarjan SCC on owned graph.
        let owned_sccs = tarjan_scc(names.len(), &owned_adj);
        for comp in owned_sccs {
            let is_cycle = comp.len() >= 2
                || (comp.len() == 1 && owned_adj[comp[0]].contains(&comp[0]));
            if !is_cycle {
                continue;
            }
            let scc_idx = self.owned_sccs.len();
            let mut members: Vec<String> = comp.into_iter().map(|u| names[u].clone()).collect();
            members.sort();
            for m in &members {
                self.owned_cycle_types.insert(m.clone());
                self.owned_scc_id.insert(m.clone(), scc_idx);
            }
            self.owned_sccs.push(members);
        }
        self.find_constructible(names);
    }

    /// True if `Optional(inner)` (`inner?`) is represented as a single nullable owned heap pointer
    /// (`T*`, where `NULL == none`) everywhere in the program (locals, fields, lists, params, `&T?`).
    pub fn is_boxed_optional(&self, inner: &Type) -> bool {
        if matches!(inner, Type::Ref { .. }) {
            return false;
        }
        self.type_contains_inline_cycle_type(inner)
    }

    fn type_contains_inline_cycle_type(&self, ty: &Type) -> bool {
        match ty {
            Type::Struct(n) | Type::Enum(n) => self.inline_cycle_types.contains(n),
            Type::Array(elem, len) => *len > 0 && self.type_contains_inline_cycle_type(elem),
            // An optional of a cycle type is boxed, so it is a pointer and holds nothing inline.
            Type::Optional(_) => false,
            Type::Fallible { ok, err } => {
                self.type_contains_inline_cycle_type(ok)
                    || self.type_contains_inline_cycle_type(err)
            }
            _ => false,
        }
    }

    /// True if payload field `fty` of enum `enum_name` is stored behind an owned heap pointer
    /// inside the enum variant to break an inline recursive cycle.
    pub fn is_boxed_enum_field(&self, enum_name: &str, fty: &Type) -> bool {
        if !self.inline_cycle_types.contains(enum_name) {
            return false;
        }
        let Some(&target_scc) = self.inline_scc_id.get(enum_name) else {
            return false;
        };
        self.type_reaches_inline_scc(fty, target_scc)
    }

    fn type_reaches_inline_scc(&self, ty: &Type, target_scc: usize) -> bool {
        match ty {
            Type::Struct(n) | Type::Enum(n) => self.inline_scc_id.get(n) == Some(&target_scc),
            Type::Array(elem, len) => *len > 0 && self.type_reaches_inline_scc(elem, target_scc),
            Type::Optional(sub) => {
                // A boxed optional is already a heap pointer, so do not double-box it.
                !self.is_boxed_optional(sub) && self.type_reaches_inline_scc(sub, target_scc)
            }
            Type::Fallible { ok, err } => {
                self.type_reaches_inline_scc(ok, target_scc)
                    || self.type_reaches_inline_scc(err, target_scc)
            }
            _ => false,
        }
    }

    /// Adds the ones among `names` that are constructible.
    fn find_constructible(&mut self, mut names: Vec<String>) {
        let mut ok = std::mem::take(&mut self.constructible);
        loop {
            let before = names.len();
            names.retain(|name| {
                let is_struct_ok = self.structs.get(name).is_some_and(|def| {
                    let mut fields = def.fields.iter();
                    fields.all(|(_, fty, _)| self.is_type_constructible(fty, &ok))
                });
                let is_ok = is_struct_ok
                    || self.enums.get(name).is_some_and(|def| {
                        let is_ok = |v: &VariantDef| v.fields.iter().all(|(_, fty, _)| self.is_type_constructible(fty, &ok));
                        def.variants.iter().any(is_ok)
                    });
                if is_ok {
                    ok.insert(name.clone());
                }
                !is_ok
            });
            if names.len() == before {
                break;
            }
        }
        self.constructible = ok;
    }

    fn is_type_constructible(&self, ty: &Type, ok: &HashSet<String>) -> bool {
        match ty {
            Type::Struct(n) => !self.structs.contains_key(n) || ok.contains(n),
            Type::Enum(n) => !self.enums.contains_key(n) || ok.contains(n),
            Type::Array(elem, len) => *len == 0 || self.is_type_constructible(elem, ok),
            Type::Fallible { ok: o, err } => {
                self.is_type_constructible(o, ok) || self.is_type_constructible(err, ok)
            }
            // Primitives, str, &str, Ref, List, Map, Optional, Range, Void, Never, Unknown, Error
            // can always be constructed (e.g. `[]`, `[:]`, `none`).
            _ => true,
        }
    }

    /// Collects post-boxing inline layout dependencies of `ty` (types whose full C struct layout
    /// must be known inline to lay out `ty`). Used for infinite-size cycle detection and topo sort.
    pub fn collect_post_box_inline_deps(&self, ty: &Type, out: &mut Vec<String>) {
        match ty {
            Type::Struct(n) | Type::Enum(n) => out.push(n.clone()),
            Type::Array(elem, len) => {
                if *len > 0 {
                    self.collect_post_box_inline_deps(elem, out);
                }
            }
            Type::Optional(inner) => {
                if !matches!(inner.as_ref(), Type::Ref { .. }) && !self.is_boxed_optional(inner) {
                    self.collect_post_box_inline_deps(inner, out);
                }
            }
            Type::Fallible { ok, err } => {
                self.collect_post_box_inline_deps(ok, out);
                self.collect_post_box_inline_deps(err, out);
            }
            _ => {}
        }
    }
    /// True if values of this type copy automatically on assignment or call (never move).
    pub fn is_auto_copy(&self, ty: &Type) -> bool {
        match ty {
            Type::Int(_)
            | Type::Float(_)
            | Type::Char
            | Type::Bool
            | Type::Void
            | Type::Never
            | Type::StrView
            | Type::Range(_)
            | Type::Fn(_)
            | Type::Unknown
            | Type::Error => true,
            Type::CPtr { .. } => true,
            Type::Ref { mutable, .. } => !mutable,
            Type::Optional(inner) | Type::Array(inner, _) => self.is_auto_copy(inner),
            Type::Struct(name) => self.stand_ins.contains(name) && !self.limited.contains(name),
            Type::Str
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Enum(_)
            | Type::Fallible { .. } => false,
        }
    }

    /// True if the struct `name` has its own `auto fn close(self)`.
    pub fn closes_itself(&self, name: &str) -> bool {
        self.auto_close.contains(self.declared_name(name))
    }

    /// The structs inside a value of type `ty` that close themselves when the value goes away.
    pub fn closers(&self, ty: &Type) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if !self.auto_close.is_empty() {
            self.add_closers(ty, &mut HashSet::new(), &mut found);
        }
        found
    }

    fn add_closers(&self, ty: &Type, visited: &mut HashSet<String>, found: &mut BTreeSet<String>) {
        match ty {
            Type::Array(_, 0) => {}
            Type::List(t) | Type::Array(t, _) | Type::Optional(t) => self.add_closers(t, visited, found),
            Type::Map(a, b) | Type::Fallible { ok: a, err: b } => {
                self.add_closers(a, visited, found);
                self.add_closers(b, visited, found);
            }
            Type::Struct(name) | Type::Enum(name) => {
                if !visited.insert(name.clone()) {
                    return;
                }
                if self.closes_itself(name) {
                    found.insert(name.clone());
                }
                self.parts_of(name).for_each(|t| self.add_closers(t, visited, found));
            }
            _ => {}
        }
    }

    /// The types of everything that the struct or enum `name` holds directly.
    pub fn parts_of<'r>(&'r self, name: &str) -> impl Iterator<Item = &'r Type> + use<'r> {
        let fields = self.structs.get(name).into_iter().flat_map(|s| &s.fields);
        let variants = self.enums.get(name).into_iter().flat_map(|e| &e.variants);
        let held = variants.flat_map(|v| &v.fields);
        fields.map(|(_, ty, _)| ty).chain(held.map(|(_, ty, _)| ty))
    }

    /// The types of what is left of a value of type `ty`, when the fields at `gone` were moved out of it.
    pub fn parts_without(&self, ty: &Type, gone: &[&[String]]) -> Vec<Type> {
        if gone.is_empty() {
            return vec![ty.clone()];
        }
        if gone.iter().any(|path| path.is_empty()) {
            return Vec::new();
        }
        let Type::Struct(name) = ty else {
            return vec![ty.clone()];
        };
        let fields = self.structs[name].fields.iter();
        let left = fields.flat_map(|(field, ty, _)| {
            let inside = gone.iter().filter(|path| path[0] == *field).map(|path| &path[1..]);
            self.parts_without(ty, &inside.collect::<Vec<_>>())
        });
        left.collect()
    }

    /// True if nothing but memory is given back when a value of type `ty` goes away. Otherwise a `close` runs, and that can
    /// look at other values. Every kind of type is listed here, because a wrong `true` can lead to a read of freed memory.
    pub fn only_frees(&self, ty: &Type) -> bool {
        self.only_frees_inner(ty, &mut HashSet::new())
    }

    fn only_frees_inner(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Int(_) | Type::Float(_) | Type::Char | Type::Bool | Type::Void | Type::Never | Type::Range(_) => true,
            Type::Str | Type::StrView | Type::Ref { .. } | Type::CPtr { .. } => true,
            Type::List(item) | Type::Array(item, _) | Type::Optional(item) => self.only_frees_inner(item, visited),
            Type::Map(a, b) | Type::Fallible { ok: a, err: b } => {
                self.only_frees_inner(a, visited) && self.only_frees_inner(b, visited)
            }
            // A closure that is kept can hold anything.
            Type::Fn(f) => !self.is_counted(f),
            Type::Struct(name) | Type::Enum(name) => {
                let is_known = self.structs.contains_key(name) || self.enums.contains_key(name);
                let is_new = visited.insert(name.clone());
                is_known
                    && !self.closes_itself(name)
                    && (!is_new || self.parts_of(name).all(|ty| self.only_frees_inner(ty, visited)))
            }
            Type::Unknown | Type::Error => false,
        }
    }

    /// What a value of type `ty` does with its pointers when it goes away.
    pub fn closing_of(&self, ty: &Type) -> Closing {
        // Most values hold no pointers, and looking for one is quicker than listing what closes.
        if self.auto_close.is_empty() || !self.contains_borrow(ty) {
            return Closing::Nothing;
        }
        self.closing(ty, &self.closers(ty))
    }

    /// What closing the structs `closers`, which are inside a value of type `ty`, does with the
    /// pointers in them.
    pub fn closing(&self, ty: &Type, closers: &BTreeSet<String>) -> Closing {
        // If the whole type doesn't pass a test, no struct inside it does.
        let any = |test: &dyn Fn(&Type) -> bool| {
            !closers.is_empty() && test(ty) && closers.iter().any(|name| test(&Type::Struct(name.clone())))
        };
        let stores = |ty: &Type| self.stores_in(ty).iter().any(|t| self.contains_borrow(t));
        if !any(&|ty| self.contains_borrow(ty)) {
            Closing::Nothing
        } else if any(&stores) {
            Closing::Stores
        } else if any(&|ty| !self.mut_ref_inner_types(ty).is_empty()) {
            Closing::Changes
        } else {
            Closing::Reads
        }
    }

    /// True if `.copy()` is allowed on `ty`. An exclusive `&mut T` can't be copied, and a value that
    /// closes itself would close twice.
    pub fn can_explicit_copy(&self, ty: &Type) -> bool {
        let mut visited = HashSet::new();
        self.can_explicit_copy_inner(ty, &mut visited)
    }

    fn can_explicit_copy_inner(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Fn(f) if f.is_closure => false,
            Type::Int(_)
            | Type::Float(_)
            | Type::Char
            | Type::Bool
            | Type::Void
            | Type::Never
            | Type::Str
            | Type::StrView
            | Type::Range(_)
            | Type::Fn(_)
            | Type::Unknown
            | Type::Error => true,
            Type::CPtr { .. } => true,
            Type::Ref { mutable, .. } => !mutable,
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => {
                self.can_explicit_copy_inner(inner, visited)
            }
            Type::Map(k, v) => {
                self.can_explicit_copy_inner(k, visited)
                    && self.can_explicit_copy_inner(v, visited)
            }
            Type::Struct(name) => {
                if self.closes_itself(name) {
                    return false;
                }
                if !visited.insert(name.clone()) {
                    return true;
                }
                self.structs
                    .get(name)
                    .map(|s| {
                        s.fields
                            .iter()
                            .all(|(_, fty, _)| self.can_explicit_copy_inner(fty, visited))
                    })
                    .unwrap_or(true)
            }
            Type::Enum(name) => {
                if !visited.insert(name.clone()) {
                    return true;
                }
                self.enums
                    .get(name)
                    .map(|e| {
                        e.variants.iter().all(|v| {
                            v.fields
                                .iter()
                                .all(|(_, fty, _)| self.can_explicit_copy_inner(fty, visited))
                        })
                    })
                    .unwrap_or(true)
            }
            Type::Fallible { ok, err } => {
                self.can_explicit_copy_inner(ok, visited)
                    && self.can_explicit_copy_inner(err, visited)
            }
        }
    }

    /// True if a function value of this type can be a closure with variables of its own: one block that all copies of the
    /// value share. A program that never puts such a closure into this type has plain addresses of functions there. The
    /// checker finds out which types those are, so this is only known after it.
    pub fn is_counted(&self, f: &FnType) -> bool {
        !f.is_closure && !self.counted.is_empty() && self.counted.contains(&f.without_from())
    }

    /// True for a value that is copied by itself, where a copy adds one to a counter.
    pub fn counts_copies(&self, ty: &Type) -> bool {
        !self.counted.is_empty() && self.is_auto_copy(ty) && self.needs_drop(ty)
    }

    /// True if something has to be done when a value of type `ty` goes away: it owns memory (`str`,
    /// `[T]`, `[K: V]`, a boxed recursive `T?` or enum payload), or it closes itself.
    pub fn needs_drop(&self, ty: &Type) -> bool {
        let mut visited = HashSet::new();
        self.needs_drop_inner(ty, &mut visited)
    }

    fn needs_drop_inner(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::Str | Type::List(_) | Type::Map(_, _) => true,
            Type::Fn(f) => self.is_counted(f),
            Type::Optional(inner) => {
                self.is_boxed_optional(inner) || self.needs_drop_inner(inner, visited)
            }
            Type::Array(inner, len) => *len > 0 && self.needs_drop_inner(inner, visited),
            Type::Struct(name) => {
                if self.closes_itself(name) {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                self.structs
                    .get(name)
                    .map(|s| {
                        s.fields
                            .iter()
                            .any(|(_, fty, _)| self.needs_drop_inner(fty, visited))
                    })
                    .unwrap_or(false)
            }
            Type::Enum(name) => {
                if !visited.insert(name.clone()) {
                    return false;
                }
                self.enums
                    .get(name)
                    .map(|e| {
                        e.variants.iter().any(|v| {
                            v.fields.iter().any(|(_, fty, _)| {
                                self.is_boxed_enum_field(name, fty)
                                    || self.needs_drop_inner(fty, visited)
                            })
                        })
                    })
                    .unwrap_or(false)
            }
            Type::Fallible { ok, err } => {
                self.needs_drop_inner(ok, visited)
                    || self.needs_drop_inner(err, visited)
            }
            _ => false,
        }
    }

    /// True if `ty` is or transitively contains any borrow (`&str`, `&T`, `&mut T`).
    pub fn contains_borrow(&self, ty: &Type) -> bool {
        let mut visited = HashSet::new();
        self.contains_borrow_inner(ty, &mut visited)
    }

    fn contains_borrow_inner(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        match ty {
            Type::StrView | Type::Ref { .. } => true,
            Type::Fn(f) => f.is_closure,
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => {
                self.contains_borrow_inner(inner, visited)
            }
            Type::Map(k, v) => {
                self.contains_borrow_inner(k, visited) || self.contains_borrow_inner(v, visited)
            }
            Type::Struct(name) => {
                if !visited.insert(name.clone()) {
                    return false;
                }
                self.structs
                    .get(name)
                    .map(|s| {
                        s.fields
                            .iter()
                            .any(|(_, fty, _)| self.contains_borrow_inner(fty, visited))
                    })
                    .unwrap_or(false)
            }
            Type::Enum(name) => {
                if !visited.insert(name.clone()) {
                    return false;
                }
                self.enums
                    .get(name)
                    .map(|e| {
                        e.variants.iter().any(|v| {
                            v.fields
                                .iter()
                                .any(|(_, fty, _)| self.contains_borrow_inner(fty, visited))
                        })
                    })
                    .unwrap_or(false)
            }
            Type::Fallible { ok, err } => {
                self.contains_borrow_inner(ok, visited) || self.contains_borrow_inner(err, visited)
            }
            _ => false,
        }
    }

    /// Collects all types reachable inside `ty` that a borrow could point into (including `StrView` from `Str`).
    fn reachable_borrowable_targets(&self, ty: &Type, out: &mut HashSet<Type>, visited: &mut HashSet<String>) {
        self.add_unknown_slot(ty, out);
        match ty {
            Type::Str => {
                out.insert(Type::Str);
                out.insert(Type::StrView);
            }
            Type::StrView => {
                out.insert(Type::StrView);
            }
            Type::Ref { inner, .. } => {
                add_slot(inner, out);
                self.reachable_borrowable_targets(inner, out, visited);
            }
            Type::Fn(f) if f.is_closure => {
                out.insert(Type::Unknown);
            }
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => {
                add_slot(ty, out);
                out.insert((**inner).clone());
                self.reachable_borrowable_targets(inner, out, visited);
            }
            Type::Map(k, v) => {
                out.insert(ty.clone());
                out.insert((**k).clone());
                out.insert((**v).clone());
                self.reachable_borrowable_targets(k, out, visited);
                self.reachable_borrowable_targets(v, out, visited);
            }
            Type::Struct(name) => {
                out.insert(ty.clone());
                if !visited.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.structs.get(name) {
                    for (_, fty, _) in &def.fields {
                        out.insert(fty.clone());
                        self.reachable_borrowable_targets(fty, out, visited);
                    }
                }
            }
            Type::Enum(name) => {
                out.insert(ty.clone());
                if !visited.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.enums.get(name) {
                    for var in &def.variants {
                        for (_, fty, _) in &var.fields {
                            out.insert(fty.clone());
                            self.reachable_borrowable_targets(fty, out, visited);
                        }
                    }
                }
            }
            Type::Fallible { ok, err } => {
                self.reachable_borrowable_targets(ok, out, visited);
                self.reachable_borrowable_targets(err, out, visited);
            }
            other => {
                out.insert(other.clone());
            }
        }
    }

    /// Collects all target types that borrows inside `ty` point to (`&T` -> `T`, `&str` -> `StrView`).
    fn borrow_targets_in(&self, ty: &Type, out: &mut HashSet<Type>, visited: &mut HashSet<String>) {
        match ty {
            Type::StrView => {
                out.insert(Type::StrView);
                out.insert(byte_list());
            }
            Type::Ref { mutable, inner } => {
                if can_be_text(*mutable, inner) {
                    out.insert(Type::StrView);
                }
                out.insert((**inner).clone());
                self.borrow_targets_in(inner, out, visited);
            }
            Type::Fn(f) if f.is_closure => {
                out.insert(Type::Unknown);
            }
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => {
                self.borrow_targets_in(inner, out, visited);
            }
            Type::Map(k, v) => {
                self.borrow_targets_in(k, out, visited);
                self.borrow_targets_in(v, out, visited);
            }
            Type::Struct(name) => {
                if !visited.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.structs.get(name) {
                    for (_, fty, _) in &def.fields {
                        self.borrow_targets_in(fty, out, visited);
                    }
                }
            }
            Type::Enum(name) => {
                if !visited.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.enums.get(name) {
                    for var in &def.variants {
                        for (_, fty, _) in &var.fields {
                            self.borrow_targets_in(fty, out, visited);
                        }
                    }
                }
            }
            Type::Fallible { ok, err } => {
                self.borrow_targets_in(ok, out, visited);
                self.borrow_targets_in(err, out, visited);
            }
            Type::Unknown => {
                out.insert(Type::Error);
            }
            _ => {}
        }
    }

    /// Type-directed Rule 2 check: can `output_ty` hold a borrow pointing into `input_ty`?
    /// (e.g., `describe(&Shape) -> &str` is false; `oldest(&[User]) -> &User` is true;
    /// `add_copy(&mut [str], &str)` is false for `[str]` borrowing `&str`.)
    pub fn output_can_borrow_from(&self, output_ty: &Type, input_ty: &Type) -> bool {
        let mut out_borrows = HashSet::new();
        self.borrow_targets_in(output_ty, &mut out_borrows, &mut HashSet::new());
        if out_borrows.is_empty() {
            return false;
        }
        let mut in_targets = HashSet::new();
        self.reachable_borrowable_targets(input_ty, &mut in_targets, &mut HashSet::new());
        // A type that couldn't be worked out might fit.
        let unsure = |t: &Type| t.is_error() || *t == Type::Unknown && self.holds_closure(output_ty);
        in_targets.contains(&Type::Unknown) || out_borrows.iter().any(|t| unsure(t) || in_targets.contains(t))
    }

    /// Can a borrow inside `holder` point into memory that only `owner` gives access to?
    ///
    /// That is everything `owner` holds inline, on the heap, or behind a `&mut`. Data behind a
    /// `&T` or `&str` doesn't count: the borrow of the variable that owns it already protects it,
    /// so `owner` itself is free to change. This is what lets a parser move on while a word from
    /// its text is still in use.
    pub fn can_point_into(&self, holder: &Type, owner: &Type) -> bool {
        let mut pointees = HashSet::new();
        self.pointees(holder, &mut pointees, &mut HashSet::new());
        if pointees.is_empty() {
            return false;
        }
        let mut slots = HashSet::new();
        self.owned_slots(owner, &mut slots, &mut HashSet::new());
        let unsure = |types: &HashSet<Type>| {
            types.contains(&Type::Unknown) || types.contains(&Type::Error)
        };
        unsure(&pointees) || unsure(&slots) || !pointees.is_disjoint(&slots)
    }

    /// The type of every place a borrow inside `ty` points at, following borrows of borrows.
    /// A `&str` points at the text of a `str`.
    fn pointees(&self, ty: &Type, out: &mut HashSet<Type>, visited: &mut HashSet<String>) {
        match ty {
            Type::StrView => {
                out.insert(Type::Str);
                out.insert(byte_list());
            }
            Type::Ref { mutable, inner } => {
                if can_be_text(*mutable, inner) {
                    out.insert(Type::Str);
                    out.insert(byte_list());
                }
                out.insert((**inner).clone());
                self.pointees(inner, out, visited);
            }
            Type::Unknown | Type::Error => {
                out.insert(ty.clone());
            }
            _ => self.for_each_part(ty, visited, &mut |part, visited| {
                self.pointees(part, out, visited);
            }),
        }
    }

    /// The type of every place reachable from a `ty` without going through a `&T` or `&str`.
    fn owned_slots(&self, ty: &Type, out: &mut HashSet<Type>, visited: &mut HashSet<String>) {
        add_slot(ty, out);
        self.add_unknown_slot(ty, out);
        match ty {
            Type::Ref { mutable, inner } => {
                if *mutable {
                    self.owned_slots(inner, out, visited);
                }
            }
            _ => self.for_each_part(ty, visited, &mut |part, visited| {
                self.owned_slots(part, out, visited);
            }),
        }
    }

    /// The types of the data at `path` inside a parameter of type `param`. A name steps into a field,
    /// and `HOP` follows every pointer kept at that point.
    pub fn types_at(&self, param: &Type, path: &[String]) -> Vec<Type> {
        let mut types = match param {
            Type::Ref { inner, .. } => vec![(**inner).clone()],
            Type::StrView => vec![Type::Str],
            _ => vec![param.clone()],
        };
        for step in path {
            let mut next = Vec::new();
            for ty in &types {
                if step == HOP {
                    next.extend(self.direct_pointees(ty).into_iter().map(|(_, t)| t));
                    continue;
                }
                next.push(self.field_type(ty, step));
            }
            types = next;
        }
        types
    }

    /// Like `types_at`, but only follows `&mut` pointers. So this is the data at `path` that can
    /// change through the parameter.
    pub fn types_behind_mut(&self, param: &Type, path: &[String]) -> Vec<Type> {
        let mut types = match param {
            Type::Ref { mutable: true, inner } => vec![(**inner).clone()],
            Type::Ref { .. } | Type::StrView => Vec::new(),
            _ => vec![param.clone()],
        };
        for step in path {
            let mut next = Vec::new();
            for ty in &types {
                if step == HOP {
                    let pointers = self.direct_pointees(ty).into_iter();
                    next.extend(pointers.filter(|(mutable, _)| *mutable).map(|(_, t)| t));
                } else {
                    next.push(self.field_type(ty, step));
                }
            }
            types = next;
        }
        types
    }

    /// How many of the names in `more` can follow `path` in data of type `param`. A type parameter
    /// can have any field, up to a limit.
    pub fn known_steps(&self, param: &Type, path: &[String], more: &[String]) -> usize {
        const MAX_OPEN_STEPS: usize = 12;
        let mut types = self.types_at(param, path);
        for (i, step) in more.iter().enumerate() {
            let mut next = Vec::new();
            for mut ty in &types {
                while let Type::Ref { inner, .. } = ty {
                    ty = inner;
                }
                let open = matches!(ty, Type::Struct(n) if self.stand_ins.contains(n));
                match self.field_type(ty, step) {
                    Type::Unknown if open && path.len() + i < MAX_OPEN_STEPS => next.push(ty.clone()),
                    Type::Unknown => {}
                    found => next.push(found),
                }
            }
            if next.is_empty() {
                return i;
            }
            types = next;
        }
        more.len()
    }

    /// The type of the field `name`, or `Unknown` if `ty` isn't a struct with that field.
    pub fn field_type(&self, ty: &Type, name: &str) -> Type {
        let Type::Struct(owner) = ty else {
            return Type::Unknown;
        };
        let fields = self.structs.get(owner).map(|def| &def.fields);
        let found = fields.and_then(|fields| fields.iter().find(|(n, _, _)| n == name));
        found.map_or(Type::Unknown, |(_, fty, _)| fty.clone())
    }

    /// True if a value of type `owner` can have an `inner` inside it, and not behind a pointer.
    pub fn holds_inline(&self, owner: &Type, inner: &Type) -> bool {
        let mut slots = HashSet::new();
        self.inline_slots(owner, &mut slots, &mut HashSet::new());
        let unsure = |t: &Type| matches!(t, Type::Unknown | Type::Error);
        unsure(inner) || slots.iter().any(unsure) || slots.contains(inner)
    }

    /// How many fields of a `ty` keep pointers: none, one, or two for any higher number. The items of a
    /// list, or the values in an enum, can't be told apart, so they count as one.
    pub fn pointer_fields(&self, ty: &Type) -> usize {
        if !self.contains_borrow(ty) {
            return 0;
        }
        let Type::Struct(name) = ty else {
            return 1;
        };
        let Some(def) = self.structs.get(name) else {
            return 1;
        };
        let mut found = 0;
        for (_, fty, _) in &def.fields {
            // A recursive type can only contain itself inside a list or an optional.
            found += self.pointer_fields(fty);
            if found > 1 {
                return 2;
            }
        }
        found
    }

    /// The path to each field that keeps pointers in a `ty`, and the type of that field. Only the fields of structs can be
    /// told apart, so anything else counts as one.
    pub fn pointer_places(&self, ty: &Type) -> Vec<(Vec<String>, Type)> {
        let mut found = Vec::new();
        self.pointer_places_in(ty, &mut Vec::new(), &mut found);
        found
    }

    fn pointer_places_in(&self, ty: &Type, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Type)>) {
        if !self.contains_borrow(ty) {
            return;
        }
        let known = out.len();
        if let Type::Struct(name) = ty
            && let Some(def) = self.structs.get(name)
        {
            // A recursive type can only contain itself inside a list or an optional.
            for (name, field, _) in &def.fields {
                path.push(name.clone());
                self.pointer_places_in(field, path, out);
                path.pop();
            }
        }
        if out.len() == known {
            out.push((path.clone(), ty.clone()));
        }
    }

    /// The type of each pointer that a value of type `ty` can keep. If there can be several of one type,
    /// it is there twice, and never more often.
    pub fn pointer_leaves(&self, ty: &Type) -> Vec<Type> {
        let mut out = Vec::new();
        self.pointer_leaves_rec(ty, usize::MAX, &mut out, &mut Walked::default());
        out
    }

    /// True if a value of type `ty` can keep more than one pointer.
    pub fn keeps_several_pointers(&self, ty: &Type) -> bool {
        let mut found = Vec::new();
        self.pointer_leaves_rec(ty, 2, &mut found, &mut Walked::default());
        found.len() > 1
    }

    /// Adds the pointers in `ty` to `out`, and stops once there are `enough`.
    ///
    /// The third time that a type comes up, everything in it is there twice already. Without that, two
    /// fields of the same type would double the work on each level.
    fn pointer_leaves_rec(&self, ty: &Type, enough: usize, out: &mut Vec<Type>, walked: &mut Walked) {
        if out.len() >= enough || !self.contains_borrow(ty) {
            return;
        }
        let first = out.len();
        let mut any_number = matches!(ty, Type::List(_) | Type::Array(..) | Type::Map(..));
        match ty {
            Type::Struct(name) | Type::Enum(name) => {
                let times = walked.times.entry(name.clone()).or_default();
                if walked.inside.contains(name) || *times == 2 {
                    return;
                }
                *times += 1;
                walked.inside.push(name.clone());
                let mut parts = Vec::new();
                self.for_each_part(ty, &mut HashSet::new(), &mut |part, _| parts.push(part.clone()));
                for part in &parts {
                    self.pointer_leaves_rec(part, enough, out, walked);
                }
                walked.inside.pop();
                any_number = out.len() < enough && parts.iter().any(|part| self.holds_inline(part, ty));
            }
            Type::List(_) | Type::Array(..) | Type::Map(..) | Type::Optional(_) | Type::Fallible { .. } => {
                let mut parts = Vec::new();
                self.for_each_part(ty, &mut HashSet::new(), &mut |part, _| parts.push(part.clone()));
                for part in &parts {
                    self.pointer_leaves_rec(part, enough, out, walked);
                }
            }
            _ => add_leaf(ty, out),
        }
        if any_number {
            for i in first..out.len() {
                let leaf = out[i].clone();
                add_leaf(&leaf, out);
            }
        }
    }

    /// True if a value with the pointers `leaves` can hold two of them that both came from one pointer
    /// to a `whole`, and one can be stored in what the other points at. They have to go to separate
    /// parts then, because a `&mut` never overlaps another pointer. The first one points at a part that
    /// `whole` holds itself: data behind its pointers has a borrow of its own.
    pub fn can_split(&self, whole: &Type, leaves: &[Type]) -> bool {
        let mut whole = whole;
        while let Type::Ref { inner, .. } = whole {
            whole = inner;
        }
        let (mut inside, mut reached) = (HashSet::new(), HashSet::new());
        self.for_each_part(whole, &mut HashSet::new(), &mut |part, _| {
            self.inline_slots(part, &mut inside, &mut HashSet::new());
            self.owned_slots(part, &mut reached, &mut HashSet::new());
        });
        let unsure = |t: &Type| matches!(t, Type::Unknown | Type::Error);
        let anything = unsure(whole) || reached.iter().any(unsure);
        let is_part = |parts: &HashSet<Type>, t: &Type| anything || unsure(t) || parts.contains(t);
        let stored_in = |place: &Type, from: &Type| {
            self.aims(from).iter().any(|(_, data)| is_part(&reached, data) && self.leads_into(place, data))
        };
        leaves.iter().enumerate().any(|(i, to)| {
            let place = match to {
                Type::StrView | Type::Ref { mutable: false, .. } => return false,
                Type::Ref { inner, .. } => inner,
                _ => &Type::Unknown,
            };
            let mut others = leaves.iter().enumerate().filter(|(j, _)| i != *j);
            is_part(&inside, place) && others.any(|(_, from)| stored_in(place, from))
        })
    }

    /// True if a `holder` made from pointers to `sources` can keep a `&` that goes through a `&mut` in
    /// `whole`, next to its own `&mut` pointers. If the `holder` always has a `&mut` to all the data
    /// behind that pointer, there can't be a `&` to it as well.
    pub fn view_beside(&self, holder: &Type, whole: &Type, sources: &[Type]) -> bool {
        let views = self.views_in(holder);
        if views.is_empty() {
            return false;
        }
        let mut owned = Vec::new();
        self.sure_mut_pointees(holder, &mut owned, &mut HashSet::new());
        let is_owned = |t: &Type| self.is_owned(t, &owned, sources);
        if is_owned(whole) {
            return false;
        }
        let unsure = |t: &Type| matches!(t, Type::Unknown | Type::Error);
        self.direct_pointees(whole).iter().any(|(mutable, behind)| {
            let mut slots = HashSet::new();
            self.owned_slots(behind, &mut slots, &mut HashSet::new());
            let fits = slots.iter().any(unsure) || views.iter().any(|v| unsure(v) || slots.contains(v));
            *mutable && fits && !is_owned(behind)
        })
    }

    /// True if a `holder` made from pointers to `sources` can keep a `&` to `whole` itself, or to a part of it. As for
    /// `view_beside`, not if the `holder` always has a `&mut` to all of it.
    pub fn view_of(&self, holder: &Type, whole: &Type, sources: &[Type]) -> bool {
        let views = self.views_in(holder);
        if views.is_empty() {
            return false;
        }
        let mut owned = Vec::new();
        self.sure_mut_pointees(holder, &mut owned, &mut HashSet::new());
        let mut slots = HashSet::new();
        self.inline_slots(whole, &mut slots, &mut HashSet::new());
        let unsure = |t: &Type| matches!(t, Type::Unknown | Type::Error);
        let fits = slots.iter().any(unsure) || views.iter().any(|v| unsure(v) || slots.contains(v));
        fits && !self.is_owned(whole, &owned, sources)
    }

    /// What the `&` pointers point at that a value of type `holder` leads to.
    fn views_in(&self, holder: &Type) -> Vec<Type> {
        let pointees = self.aims(holder).into_iter();
        pointees.filter(|(mutable, _)| !mutable).map(|(_, t)| t).collect()
    }

    /// True if `ty` is one of the `owned`, and there is only one of them in the `sources`.
    fn is_owned(&self, ty: &Type, owned: &[Type], sources: &[Type]) -> bool {
        let places = |s| self.places_of(ty, s, &mut HashMap::new());
        owned.contains(ty) && sources.iter().map(places).sum::<usize>() == 1
    }

    /// What the `&mut` pointers point at that every value of type `ty` has.
    fn sure_mut_pointees(&self, ty: &Type, out: &mut Vec<Type>, visited: &mut HashSet<String>) {
        match ty {
            Type::Ref { mutable: true, inner } => out.push((**inner).clone()),
            Type::Struct(name) if visited.insert(name.clone()) => {
                for (_, field, _) in self.structs.get(name).iter().flat_map(|def| &def.fields) {
                    self.sure_mut_pointees(field, out, visited);
                }
            }
            _ => {}
        }
    }

    /// How many values of type `wanted` a function can get a `&mut` to through a `from`: none, one, or
    /// two for any higher number. `known` has the number for each type so far, and `None` for one that
    /// `from` is inside of.
    fn places_of(&self, wanted: &Type, from: &Type, known: &mut HashMap<String, Option<usize>>) -> usize {
        let many_if = |any: bool| if any { 2 } else { 0 };
        if from == wanted {
            let mut parts = HashSet::new();
            self.for_each_part(from, &mut HashSet::new(), &mut |part, visited| {
                self.owned_slots(part, &mut parts, visited);
            });
            return if parts.contains(wanted) { 2 } else { 1 };
        }
        let mut parts = Vec::new();
        match from {
            Type::Ref { mutable: true, inner } => self.places_of(wanted, inner, known),
            Type::Unknown | Type::Error => 2,
            Type::Struct(name) | Type::Enum(name) => {
                match known.get(name) {
                    Some(Some(found)) => return *found,
                    Some(None) => {
                        let mut slots = HashSet::new();
                        self.owned_slots(from, &mut slots, &mut HashSet::new());
                        return many_if(slots.contains(wanted));
                    }
                    None => {}
                }
                known.insert(name.clone(), None);
                self.for_each_part(from, &mut HashSet::new(), &mut |part, _| parts.push(part.clone()));
                let found: usize = parts.iter().map(|part| self.places_of(wanted, part, known)).sum();
                known.insert(name.clone(), Some(found.min(2)));
                found.min(2)
            }
            _ => {
                self.for_each_part(from, &mut HashSet::new(), &mut |part, _| parts.push(part.clone()));
                let found: usize = parts.iter().map(|part| self.places_of(wanted, part, known)).sum();
                let is_one = matches!(from, Type::Optional(_) | Type::Fallible { .. });
                if is_one { found.min(2) } else { many_if(found > 0) }
            }
        }
    }

    /// The parts of data of type `data` that a value of type `param` can point at, directly or through
    /// more pointers. `None` if a type isn't known.
    pub fn parts_reached(&self, param: &Type, data: &Type, only_mut: bool) -> Option<Vec<Type>> {
        let unsure = |t: &Type| matches!(t, Type::Unknown | Type::Error);
        let (mut waiting, mut seen, mut parts) = (vec![param.clone()], Vec::new(), Vec::new());
        while let Some(ty) = waiting.pop() {
            for (mutable, to) in self.direct_pointees(&ty) {
                if only_mut && !mutable || seen.contains(&to) {
                    continue;
                }
                if unsure(&to) || unsure(data) {
                    return None;
                }
                if self.holds_inline(data, &to) {
                    parts.push(to.clone());
                } else if self.holds_inline(&to, data) {
                    parts.push(data.clone());
                }
                waiting.push(to.clone());
                seen.push(to);
            }
        }
        Some(parts)
    }

    /// True if a function that gets a `param` can store one of its pointers, or a pointer to something
    /// behind them, in data of type `data` that it can change through another one.
    pub fn can_store_own(&self, param: &Type, data: &Type) -> bool {
        let Some(parts) = self.parts_reached(param, data, true) else {
            return true;
        };
        let pointees = self.direct_pointees(param);
        parts.iter().any(|part| pointees.iter().any(|(_, behind)| self.leads_into(part, behind)))
    }

    /// What the pointers kept in a value of type `ty` point at, and whether each is a `&mut`.
    pub fn direct_pointees(&self, ty: &Type) -> Vec<(bool, Type)> {
        let mut out = Vec::new();
        self.direct_pointees_rec(ty, &mut out, &mut HashSet::new());
        out
    }

    /// What the pointers kept in a `holder` can point at, as in `direct_pointees`. For a `&[u8]` and a
    /// `&u8`, that is also the text of a `str`.
    pub fn aims(&self, holder: &Type) -> Vec<(bool, Type)> {
        let mut out = self.direct_pointees(holder);
        add_text(&mut out);
        out
    }

    /// The same for every pointer that is further in, behind any number of pointers.
    pub fn aims_further_in(&self, holders: &[Type]) -> Vec<(bool, Type)> {
        let mut out: Vec<(bool, Type)> = Vec::new();
        let mut waiting = holders.to_vec();
        while let Some(holder) = waiting.pop() {
            for found in self.direct_pointees(&holder) {
                if !out.contains(&found) {
                    waiting.push(found.1.clone());
                    out.push(found);
                }
            }
        }
        add_text(&mut out);
        out
    }

    /// True if it is known that a function can't keep a `&` to data that only a `&mut` leads to, when it gets a `&mut` to a
    /// `data`: it can't take that `&mut` out of its place.
    ///
    /// Through a `w: &mut Work`, a function gets to the `&mut` pointers in there only for as long as `w` is lent. A `&` that it
    /// keeps for longer needs a pointer on the way to the data that is a `&`, or a `&mut` that can come free. Nothing comes
    /// free if each `&mut` lies in the field of a struct or in a fixed array, and no `&` leads to one: the function would need
    /// something to put in its place. It has nothing: a `&mut` to a new value or to a variable doesn't live long enough, and
    /// one of another argument needs a `from` (`can_keep_views`). If Kraken ever allows `&mut` of a constant or of an empty
    /// list, this no longer holds. The same goes for a function without variables of its own, a `fn() -> &mut [int]`: it has
    /// no `&mut` to give only because there are no global variables, nothing that is never closed can be made on purpose, and a
    /// kept closure can't give out what it owns.
    ///
    /// An optional, a list, a map or an enum can be left empty, or shorter. What comes free from there can take the place of
    /// others, and those of still others. So with a single one of them, nothing is known.
    pub fn keeps_each_mut(&self, data: &Type) -> bool {
        self.has_no_free_mut(data, true)
    }

    /// True if a value of type `ty` can hold a `&mut`, or lead to one.
    pub fn leads_to_mut(&self, ty: &Type) -> bool {
        !self.has_no_free_mut(ty, false)
    }

    /// True if no `&mut` that `ty` leads to can come free, where `is_fixed` says that one in `ty` itself can't.
    fn has_no_free_mut(&self, ty: &Type, is_fixed: bool) -> bool {
        let mut seen = HashSet::new();
        // Each type, and whether a `&mut` in there has a fixed place.
        let mut waiting = vec![(ty.clone(), is_fixed)];
        while let Some((ty, is_fixed)) = waiting.pop() {
            if !seen.insert((ty.clone(), is_fixed)) {
                continue;
            }
            let is_fixed = match &ty {
                Type::Unknown | Type::Error => return false,
                Type::Fn(f) if f.is_closure => return false,
                Type::Struct(name) if !self.structs.contains_key(name) || self.stand_ins.contains(name) => return false,
                Type::Enum(name) if !self.enums.contains_key(name) => return false,
                Type::Ref { mutable: true, .. } if !is_fixed => return false,
                Type::Ref { mutable, inner } => {
                    waiting.push(((**inner).clone(), *mutable));
                    continue;
                }
                Type::Struct(_) | Type::Array(..) => is_fixed,
                _ => false,
            };
            let add = &mut |part: &Type, _: &mut HashSet<String>| waiting.push((part.clone(), is_fixed));
            self.for_each_part(&ty, &mut HashSet::new(), add);
        }
        true
    }

    fn direct_pointees_rec(
        &self,
        ty: &Type,
        out: &mut Vec<(bool, Type)>,
        visited: &mut HashSet<String>,
    ) {
        let found = match ty {
            Type::StrView => (false, Type::Str),
            Type::Ref { mutable, inner } => (*mutable, (**inner).clone()),
            Type::Unknown | Type::Error => (true, Type::Unknown),
            _ => {
                return self.for_each_part(ty, visited, &mut |part, visited| {
                    self.direct_pointees_rec(part, out, visited);
                });
            }
        };
        if !out.contains(&found) {
            out.push(found);
        }
    }

    /// True if a value of type `ty` holds pointers that aren't in a value of the type `owner` inside it.
    pub fn holds_more_than(&self, ty: &Type, owner: &Type) -> bool {
        let mut held = match owner {
            Type::Struct(name) | Type::Enum(name) => HashSet::from([name.clone()]),
            _ => HashSet::new(),
        };
        let mut pointers = Vec::new();
        self.direct_pointees_rec(ty, &mut pointers, &mut held);
        !pointers.is_empty()
    }

    /// True if a value of type `holder` can hold a borrow of data of type `source`.
    pub fn can_lend_to(&self, holder: &Type, source: &Type) -> bool {
        self.points_into(holder, source) || self.output_can_borrow_from(holder, source)
    }

    /// True if everything that `what` gets from `source` was taken out of it.
    ///
    /// Behind a `&mut` there can be values that the function moves out: `fn take(from: &mut [Pair]) ->
    /// Pair?`. Such a value keeps the pointers it already had, but it doesn't point into the data it
    /// came from. So the caller doesn't have to keep that data locked, and the function can't return a
    /// `Pair` that does point into it, unless its `from` names the exact field: `-> Pair from p.text`. A
    /// pointer in the result that isn't part of such a value can always point into the data.
    ///
    /// This only depends on the signature. For a generic function it depends on how the function is
    /// declared, so it is the same for every version.
    pub fn is_taken_out(&self, sig: &FnSig, what: Gives, source: &FromSource) -> bool {
        self.is_taken_out_or(sig, what, source, || self.takes_all_out(sig, what, source))
    }

    /// The same, where `by_types` is `takes_all_out`. Only an ordinary function needs that.
    pub fn is_taken_out_or(&self, sig: &FnSig, what: Gives, source: &FromSource, by_types: impl FnOnce() -> bool) -> bool {
        if sig.name == REPLACE {
            return what == Gives::Result;
        }
        if sig.gives_held.contains(&what) {
            return true;
        }
        // It copies whole items, so it only passes on the pointers that are in them.
        if sig.name == EXTEND {
            return true;
        }
        if let Some(template) = self.written_from.get(&sig.name) {
            return self.taken_out.contains(&(template.clone(), what, source.clone()));
        }
        by_types()
    }

    /// `is_taken_out` for a function that isn't generic. It only depends on the types of `source`, of `what` and of the
    /// parameter that `what` is stored in.
    pub fn takes_all_out(&self, sig: &FnSig, what: Gives, source: &FromSource) -> bool {
        self.pointers_not_taken(sig, what, source).is_some_and(|(pointers, slots)| {
            pointers.iter().all(|t| *t != Type::Unknown && !slots.contains(t))
        })
    }

    /// True if `is_taken_out` would be false with `source` as the only one in the `from`.
    pub fn can_name(&self, sig: &FnSig, what: Gives, source: &FromSource) -> bool {
        let (pointers, slots) = self.pointers_not_taken(sig, what, source).unwrap_or_default();
        pointers.iter().any(|t| slots.contains(t))
    }

    /// Works out `is_taken_out` for the generic function `template`. In `sig`, stand-ins take the place
    /// of its type parameters.
    pub fn find_taken_out(&mut self, template: &str, sig: &FnSig) {
        for what in sig.gives() {
            for source in sig.sources_of(what) {
                // Any other pointer could fit, depending on the actual types.
                let is_all = self.pointers_not_taken(sig, what, &source).is_some_and(|(rest, _)| rest.is_empty());
                if is_all {
                    self.taken_out.insert((template.to_string(), what, source));
                }
            }
        }
    }

    /// What the pointers in `what` point at, without the ones in values that `source` holds itself, and
    /// the types of everything it holds. None if nothing can be taken out of `source`.
    fn pointers_not_taken(
        &self,
        sig: &FnSig,
        what: Gives,
        source: &FromSource,
    ) -> Option<(Vec<Type>, HashSet<Type>)> {
        let param_ty = &sig.params[source.param].1;
        if !matches!(param_ty, Type::Ref { mutable: true, .. }) {
            return None;
        }
        let holder = sig.type_of(what)?;
        if let Gives::Stored(param) = what {
            // Behind a second `&mut` there is other data to store in, with other pointers.
            if self.stores_in(&sig.params[param].1).len() > 1 {
                return None;
            }
        }
        let whole = self.types_at(param_ty, &source.fields);
        let mut slots = HashSet::new();
        for t in &whole {
            self.for_each_part(t, &mut HashSet::new(), &mut |part, visited| {
                self.inline_slots(part, &mut slots, visited);
            });
        }
        let name = |t: &Type| match t {
            Type::Struct(name) | Type::Enum(name) => Some(name.clone()),
            _ => None,
        };
        // Only what is inside can be moved out. So `fn child(of: &mut Scope) -> Scope` can still return a
        // `Scope` that points at `of`.
        let mut held: HashSet<String> = slots.iter().filter_map(name).collect();
        if matches!(what, Gives::Stored(_))
            && let Some(name) = name(holder)
        {
            // The function can also store a new pointer in a field of it.
            held.remove(&name);
        }
        for t in &whole {
            add_slot(t, &mut slots);
            self.add_unknown_slot(t, &mut slots);
        }
        if slots.contains(&Type::Unknown) || slots.contains(&Type::Error) {
            return None;
        }
        let mut pointers = Vec::new();
        self.direct_pointees_rec(holder, &mut pointers, &mut held);
        add_text(&mut pointers);
        Some((pointers.into_iter().map(|(_, t)| t).collect(), slots))
    }

    /// True if a function of type `actual` can be used where an `expected` is wanted: it takes and
    /// gives the same types, and it borrows and stores no more than `expected` says.
    pub fn fn_fits(&self, expected: &FnType, actual: &FnType) -> bool {
        if !expected.types().eq(actual.types()) || expected.error_type.is_some() != actual.error_type.is_some() {
            return false;
        }
        let (wanted, sig) = (expected.to_sig(""), actual.to_sig(""));
        sig.gives().all(|what| self.gives_no_more(&wanted, &sig, what))
    }

    /// True if `what` borrows no more from the parameters of `sig` than `wanted` says.
    fn gives_no_more(&self, wanted: &FnSig, sig: &FnSig, what: Gives) -> bool {
        self.gives_more(wanted, sig, what).is_none()
    }

    /// Something that `what` can borrow from in `sig`, although `wanted` doesn't say so.
    pub fn gives_more(&self, wanted: &FnSig, sig: &FnSig, what: Gives) -> Option<FromSource> {
        let holders = match what {
            Gives::Stored(param) => self.stores_in(&sig.params[param].1),
            _ => sig.type_of(what).cloned().into_iter().collect(),
        };
        let allowed = wanted.sources_of(what);
        let is_said = |s: &FromSource| {
            let param_ty = &sig.params[s.param].1;
            // Nothing can point into an argument that the function owns and that holds no pointers. And
            // a `&` never leads to a `&mut`.
            let is_shared = matches!(param_ty, Type::StrView | Type::Ref { mutable: false, .. });
            if !self.contains_borrow(param_ty) || is_shared && holders.iter().all(|h| self.only_changes(h)) {
                return true;
            }
            let at_path = self.types_at(&sig.params[s.param].1, &s.fields);
            let any = |fits: &dyn Fn(&Type, &Type) -> bool| {
                holders.iter().any(|holder| at_path.iter().any(|t| fits(holder, t)))
            };
            let points_into = any(&|holder, t| self.points_into(holder, t)) && !self.is_taken_out(sig, what, s);
            let says_so = |a: &FromSource| {
                a.covers(s.param, &s.fields) && !(points_into && self.is_taken_out(wanted, what, a))
            };
            allowed.iter().any(says_so) || !any(&|holder, t| self.can_lend_to(holder, t))
        };
        sig.sources_of(what).into_iter().find(|s| !is_said(s))
    }

    /// True if a value of type `ty` holds pointers, all of them a `&mut` to data that has none.
    fn only_changes(&self, ty: &Type) -> bool {
        let pointees = self.direct_pointees(ty);
        !pointees.is_empty() && pointees.iter().all(|(mutable, to)| *mutable && !self.contains_borrow(to))
    }

    /// True if the type of a function value says everything that a caller of `sig` has to know.
    pub fn type_says_all(&self, sig: &FnSig) -> bool {
        let as_type = FnType::new(sig).to_sig("");
        sig.gives().all(|what| self.gives_no_more(&as_type, sig, what))
    }

    /// What `==` looks at in a value of type `ty`. It follows every pointer, and doesn't look inside a type with its own
    /// `equals`.
    pub fn compared(&self, ty: &Type) -> Compared {
        let mut found = Compared::default();
        self.add_compared(ty, &mut HashSet::new(), &mut found);
        found
    }

    fn add_compared(&self, ty: &Type, visited: &mut HashSet<String>, found: &mut Compared) {
        match ty {
            Type::Fn(_) => found.has_function = true,
            Type::Struct(name) if self.stand_ins.contains(name) => {
                found.params.insert(name.clone());
            }
            Type::Struct(name) if self.has_unknown_parts(name) => found.unknown = Some(name.clone()),
            Type::Struct(name) | Type::Enum(name) if self.has_equals(name) => {
                found.by_equals.insert(name.clone());
            }
            Type::Ref { inner, .. } => self.add_compared(inner, visited, found),
            // One map looks for the keys of the other.
            Type::Map(key, value) => {
                found.by_key.extend(self.by_key(key));
                self.add_compared(value, visited, found);
            }
            _ => self.for_each_part(ty, visited, &mut |part, visited| self.add_compared(part, visited, found)),
        }
    }

    /// What keeps `ty` from being the key of a map, or `None` if it can be one. A struct or enum can if all of its fields
    /// can. This looks at the fields, so all types have to be known.
    pub fn no_key(&self, ty: &Type) -> Option<NoKey> {
        self.find_no_key(ty, &[], &mut |name| self.limited.contains(name) && !self.keyed.contains(name))
    }

    fn find_no_key(&self, ty: &Type, here: &[Limit], is_wrong_param: &mut dyn FnMut(&str) -> bool) -> Option<NoKey> {
        self.search_no_key(ty, &mut KeySearch { around: Vec::new(), fine: HashSet::new(), here, is_wrong_param })
    }

    fn search_no_key(&self, ty: &Type, search: &mut KeySearch) -> Option<NoKey> {
        let here = |why| Some(NoKey { ty: ty.clone(), why, fields: Vec::new() });
        match ty {
            Type::Int(_) | Type::Bool | Type::Char | Type::Str | Type::StrView | Type::Unknown | Type::Error => None,
            Type::Optional(inner) | Type::Array(inner, _) => self.search_no_key(inner, search),
            Type::Struct(name) | Type::Enum(name) => {
                if self.stand_ins.contains(name) {
                    return if (search.is_wrong_param)(name) { here(WhyNoKey::Limit) } else { None };
                }
                let own = self.own_keys.get(self.declared_name(name));
                if search.fine.contains(name) || own.is_some_and(|own| own.is_wrong) {
                    return None;
                }
                let given = self.own_key(name, search.here);
                if search.around.contains(name) {
                    return here(if given.is_some() { WhyNoKey::KeyGivesItself } else { WhyNoKey::ContainsItself });
                }
                if given.is_none() && self.has_equals(name) {
                    return here(WhyNoKey::OwnEquals);
                }
                if given.is_none() && self.has_unknown_parts(name) {
                    return here(WhyNoKey::UnknownParts);
                }
                search.around.push(name.clone());
                let mut found = None;
                if let Some((_, given)) = given {
                    let at = own.and_then(|own| own.gives.as_ref()).map_or(Span::default(), |ty| ty.span);
                    let given = behind_reads(&given);
                    found = self.search_no_key(given, search).map(|inside| inside.inside(PartOfKey::Key, "key()", given, at));
                } else if let Some(def) = self.structs.get(name) {
                    found = def.fields.iter().find_map(|(field, ty, span)| {
                        Some(self.search_no_key(ty, search)?.inside(PartOfKey::Field, field, ty, *span))
                    });
                } else if let Some(def) = self.enums.get(name) {
                    found = def.variants.iter().find_map(|variant| {
                        variant.fields.iter().find_map(|(_, ty, span)| {
                            Some(self.search_no_key(ty, search)?.inside(PartOfKey::Variant, &variant.name, ty, *span))
                        })
                    });
                }
                search.around.pop();
                if found.is_none() {
                    search.fine.insert(name.clone());
                }
                found
            }
            _ => here(WhyNoKey::Kind),
        }
    }

    /// The full name of the `key` that says for the type `name` what counts in a map, and the type that it gives. None if all
    /// fields count, or if the type is no key at all. `here` are the limits of the code around it.
    pub fn own_key(&self, name: &str, here: &[Limit]) -> Option<(String, Type)> {
        let own = self.own_keys.get(self.declared_name(name))?;
        let (function, gives) = (own.function.as_ref()?, own.gives.as_ref()?);
        let i = self.impl_of(name, HASHABLE)?;
        // `impl Hashable for Pair[T: Shape]` is only for those pairs.
        if matches!(self.fits_impl(name, i, here), HasTrait::No { .. }) {
            return None;
        }
        Some((format!("{name}.{function}"), crate::checker::type_in_impl(self, name, &own.params, gives)))
    }

    /// The full names of the `key` functions that a map with keys of type `ty` calls to look for one.
    pub fn by_key(&self, ty: &Type) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if !self.own_keys.is_empty() {
            self.add_by_key(ty, &mut HashSet::new(), &mut found);
        }
        found
    }

    fn add_by_key(&self, ty: &Type, visited: &mut HashSet<String>, found: &mut BTreeSet<String>) {
        let own = if let Type::Struct(name) | Type::Enum(name) = ty { self.own_key(name, &[]) } else { None };
        if let Some((function, gives)) = own {
            if found.insert(function) {
                self.add_by_key(behind_reads(&gives), visited, found);
            }
            return;
        }
        self.for_each_part(ty, visited, &mut |part, visited| self.add_by_key(part, visited, found));
    }

    /// True if `function` is the `key` that a map can call for the keys of a type.
    pub fn is_own_key(&self, function: &str) -> bool {
        let Some((owner, name)) = function.rsplit_once('.').filter(|_| !self.own_keys.is_empty()) else { return false };
        self.own_keys.get(self.declared_name(owner)).is_some_and(|own| own.function.as_deref() == Some(name))
    }

    /// True if the type `name` has its own `equals`, which is what `==` uses for it. `impl Equatable for Pair[T: Shape]`
    /// is only for those pairs.
    pub fn has_equals(&self, name: &str) -> bool {
        self.own_equals.contains(self.declared_name(name))
            && self.impl_of(name, EQUATABLE).is_none_or(|i| !matches!(self.fits_impl(name, i, &[]), HasTrait::No { .. }))
    }

    /// True if comparing two values of type `ty` can call an `equals`.
    pub fn compares_by_equals(&self, ty: &Type) -> bool {
        !self.own_equals.is_empty() && !self.compared(ty).by_equals.is_empty()
    }

    /// Whether the function that compares two values of type `ty` gets their addresses. An `equals` needs them. For a large value, a
    /// copy would take longer than most comparisons, because the first field that is different ends them.
    pub fn is_compared_by_address(&self, ty: &Type) -> bool {
        const LARGE: usize = 64;
        self.compares_by_equals(ty) || self.estimated_type_size(ty).is_some_and(|size| size > LARGE)
    }

    /// True if comparing two values of type `ty` can call an `equals`, or the `key` of the keys of a map.
    pub fn compares_by_function(&self, ty: &Type) -> bool {
        if self.own_equals.is_empty() && self.own_keys.is_empty() {
            return false;
        }
        let compared = self.compared(ty);
        !compared.by_equals.is_empty() || !compared.by_key.is_empty()
    }

    /// The name that the type `owner` has the function under that shows its values, if it has an `impl Debug`.
    pub fn own_string(&self, owner: &str) -> Option<&str> {
        let i = self.impl_of(owner, DEBUG)?;
        let fits = !matches!(self.fits_impl(owner, i, &[]), HasTrait::No { .. });
        i.functions.get("string").filter(|_| fits).map(String::as_str)
    }

    /// The types with a function of their own to show them that showing a value of type `ty` calls. It doesn't look
    /// inside such a type. A pointer shows what is behind it.
    pub fn shown(&self, ty: &Type) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if !self.impls.is_empty() {
            self.add_shown(ty, &mut HashSet::new(), &mut found);
        }
        found
    }

    fn add_shown(&self, ty: &Type, visited: &mut HashSet<String>, found: &mut BTreeSet<String>) {
        match ty {
            Type::Struct(name) | Type::Enum(name) if self.own_string(name).is_some() => {
                found.insert(name.clone());
            }
            Type::Ref { inner, .. } => self.add_shown(inner, visited, found),
            _ => self.for_each_part(ty, visited, &mut |part, visited| self.add_shown(part, visited, found)),
        }
    }

    /// True if a pointer kept in a `holder` could point at data that a value of type `owner` holds
    /// itself, and not through a pointer.
    pub fn points_into(&self, holder: &Type, owner: &Type) -> bool {
        let mut slots = HashSet::new();
        self.inline_slots(owner, &mut slots, &mut HashSet::new());
        let unsure = slots.contains(&Type::Unknown) || slots.contains(&Type::Error);
        let mut pointees = self.aims(holder).into_iter();
        pointees.any(|(_, t)| unsure || t == Type::Unknown || slots.contains(&t))
    }

    /// True if a pointer kept in a `holder` could point at data that `owner` reaches through its `&mut`
    /// pointers.
    pub fn leads_beyond(&self, holder: &Type, owner: &Type) -> bool {
        self.direct_pointees(owner).iter().any(|(mutable, t)| *mutable && self.leads_into(holder, t))
    }

    /// Like `points_into`, but also true for data that `owner` reaches through its `&mut` pointers.
    /// `owner` can change that data, so it has to stay locked while the pointer is in use.
    pub fn leads_into(&self, holder: &Type, owner: &Type) -> bool {
        let mut slots = HashSet::new();
        self.owned_slots(owner, &mut slots, &mut HashSet::new());
        let unsure = slots.contains(&Type::Unknown) || slots.contains(&Type::Error);
        let mut pointees = self.aims(holder).into_iter();
        pointees.any(|(_, t)| unsure || t == Type::Unknown || slots.contains(&t))
    }

    fn inline_slots(&self, ty: &Type, out: &mut HashSet<Type>, visited: &mut HashSet<String>) {
        add_slot(ty, out);
        self.add_unknown_slot(ty, out);
        self.for_each_part(ty, visited, &mut |part, visited| {
            self.inline_slots(part, out, visited);
        });
    }

    /// True if a value of type `ty` can hold a pointer to a closure, or lead to one.
    pub fn holds_closure(&self, ty: &Type) -> bool {
        let mut pointees = HashSet::new();
        self.pointees(ty, &mut pointees, &mut HashSet::new());
        pointees.iter().any(|t| matches!(t, Type::Fn(f) if f.is_closure))
    }

    /// True if a value of type `ty` can own a kept closure with variables of its own. What closing that runs isn't known
    /// from the type.
    pub fn owns_kept_closure(&self, ty: &Type) -> bool {
        !self.counted.is_empty() && self.owns_kept_inside(ty, &mut HashSet::new())
    }

    fn owns_kept_inside(&self, ty: &Type, visited: &mut HashSet<String>) -> bool {
        let mut found = matches!(ty, Type::Fn(f) if self.is_counted(f));
        self.for_each_part(ty, visited, &mut |part, visited| {
            found = found || !matches!(part, Type::Ref { .. }) && self.owns_kept_inside(part, visited);
        });
        found
    }

    /// Calls `visit` on the types directly inside `ty`, entering each named type once.
    /// Pointers have no parts here.
    ///
    /// A closure is a hidden struct with pointers to what it uses from outside. Nobody else knows their types, so the
    /// only part here is a `&mut` to anything. Behind a `&fn`, that can't change anything, like in any other struct.
    fn for_each_part(
        &self,
        ty: &Type,
        visited: &mut HashSet<String>,
        visit: &mut dyn FnMut(&Type, &mut HashSet<String>),
    ) {
        match ty {
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => {
                visit(inner, visited);
            }
            Type::Map(k, v) => {
                visit(k, visited);
                visit(v, visited);
            }
            Type::Fallible { ok, err } => {
                visit(ok, visited);
                visit(err, visited);
            }
            Type::Fn(f) if f.is_closure => visit(&Type::make_ref(true, Type::Unknown), visited),
            Type::Struct(name) => {
                if visited.insert(name.clone())
                    && let Some(def) = self.structs.get(name)
                {
                    for (_, fty, _) in &def.fields {
                        visit(fty, visited);
                    }
                }
            }
            Type::Enum(name) => {
                if visited.insert(name.clone())
                    && let Some(def) = self.enums.get(name)
                {
                    for (_, fty, _) in def.variants.iter().flat_map(|v| &v.fields) {
                        visit(fty, visited);
                    }
                }
            }
            _ => {}
        }
    }

    /// True if any struct or enum declares a function called `name`.
    pub fn has_method_named(&self, name: &str) -> bool {
        let named = |key: &String| key.split_once('.').is_some_and(|(_, n)| n == name);
        self.functions.keys().any(named)
    }

    pub fn are_in_one_file(&self, a: Span, b: Span) -> bool {
        let file = |at: Span| self.file_starts.partition_point(|start| *start <= at.start);
        file(a) == file(b)
    }

    /// True if only the module of `owner` can use this field or method of it, and `user` is a function
    /// of another one.
    pub fn is_private(&self, user: &str, owner: &str, member: &str, is_fn: bool) -> bool {
        let declared = self.declared_name(owner);
        let brackets = if is_fn { "()" } else { "" };
        module_of(declared) != module_of(user) && !self.made.contains(user) && self.private.contains_key(&format!("{declared}.{member}{brackets}"))
    }

    /// The mistake in using a field or method of `owner` inside the function `user`, if it is private.
    pub fn private_member(&self, user: &str, owner: &str, member: &Ident, is_fn: bool) -> Option<Diagnostic> {
        let Ident { name, span } = member;
        if !self.is_private(user, owner, name, is_fn) {
            return None;
        }
        let (kind, code, key) = match is_fn {
            true => ("method", "private-method", format!("{}.{name}()", self.declared_name(owner))),
            false => ("field", "private-field", format!("{}.{name}", self.declared_name(owner))),
        };
        let found = Diagnostic::error(format!("{kind} `{name}` of `{owner}` is private"), *span)
            .with_code(code)
            .with_primary_label(format!("private {kind}"))
            .with_label(self.private[&key], "defined here without `pub`")
            .with_help(format!("make it public with `pub` where `{name}` is declared"));
        Some(found)
    }

    /// The fields of a struct, with the places of their names.
    pub fn known_fields(&self, name: &str) -> Vec<(&str, Span)> {
        let fields = self.structs.get(name).into_iter().flat_map(|def| &def.fields);
        fields.map(|(name, _, span)| (name.as_str(), *span)).collect()
    }

    /// The name of the struct or enum `ty`, looking through pointers.
    /// What a task gives: `int` for `sync.Task[int]`. None if this is no task.
    pub fn result_of_task(&self, ty: &Type) -> Option<&Type> {
        let Type::Struct(name) = ty else {
            return None;
        };
        let (template, args) = self.instances.get(name)?;
        (template == TASK).then(|| &args[0])
    }

    /// The error that a task in a value of the type `ty` can fail with. It gets lost with the value.
    pub fn error_of_task_in<'t>(&'t self, ty: &'t Type) -> Option<&'t Type> {
        let mut seen = HashSet::new();
        let mut parts = vec![ty];
        while let Some(ty) = parts.pop() {
            match (ty, self.result_of_task(ty)) {
                (_, Some(Type::Fallible { err, .. })) => return Some(err),
                (_, Some(result)) => parts.push(result),
                (Type::List(item) | Type::Array(item, _) | Type::Optional(item), _) => parts.push(item),
                (Type::Map(key, value), _) => parts.extend([&**key, &**value]),
                (Type::Struct(name), _) if seen.insert(name) => {
                    parts.extend(self.structs.get(name).into_iter().flat_map(|def| &def.fields).map(|(_, ty, _)| ty));
                }
                (Type::Enum(name), _) if seen.insert(name) => {
                    let variants = self.enums.get(name).into_iter().flat_map(|def| &def.variants);
                    parts.extend(variants.flat_map(|variant| &variant.fields).map(|(_, ty, _)| ty));
                }
                _ => {}
            }
        }
        None
    }

    pub fn named(ty: &Type) -> Option<&str> {
        let mut base = ty;
        while let Type::Ref { inner, .. } = base {
            base = inner;
        }
        match base {
            Type::Struct(name) | Type::Enum(name) => Some(name),
            _ => None,
        }
    }

    /// The name that the functions of `ty` are stored under, looking through pointers. A built-in type has some if there
    /// is an `impl` for it: `i64`.
    pub fn owner_name(ty: &Type) -> Option<&str> {
        match ty.behind_pointers() {
            Type::Struct(name) | Type::Enum(name) => Some(name),
            Type::Int(it) => Some(it.as_str()),
            Type::Float(ft) => Some(ft.as_str()),
            Type::Bool => Some("bool"),
            Type::Char => Some("char"),
            Type::Str | Type::StrView => Some("str"),
            _ => None,
        }
    }

    /// The method `name` of the type `ty`, looking through pointers.
    pub fn method(&self, ty: &Type, name: &str) -> Option<&FnSig> {
        self.functions.get(&format!("{}.{name}", Self::owner_name(ty)?))
    }

    /// True if this function of the trait has a mistake in the `impl` for `owner`.
    pub fn is_wrong_impl(&self, owner: &str, of_trait: &str, name: &str) -> bool {
        self.impl_of(owner, of_trait).is_some_and(|i| i.wrong.contains(name))
    }

    /// The `impl` that gives the type `owner` this trait.
    pub fn impl_of(&self, owner: &str, of_trait: &str) -> Option<&ImplDef> {
        self.impls.get(self.declared_name(owner))?.of(of_trait)
    }

    /// The name that the type `owner` has the function `name` of a trait under, if it has the trait.
    pub fn function_of_trait(&self, owner: &str, of_trait: &str, name: &str) -> Option<&str> {
        self.impl_of(owner, of_trait)?.functions.get(name).map(String::as_str)
    }

    /// The limits of the type parameters in a function or type, by the name it is declared with.
    pub fn limits_in(&self, template: &str) -> &[Limit] {
        self.limits.get(template).map(Vec::as_slice).unwrap_or_default()
    }

    /// How `try` makes the error `to` of a function out of an error of another type `from`. None if it can't.
    pub fn conversion(&self, from: &Type, to: &Type) -> Option<Conversion> {
        if *to == Type::Str {
            let is_text = matches!(from.behind_pointers(), Type::Str | Type::StrView);
            // Every type fits the limit `E: Debug`, also one without a text of its own.
            let is_own = |name: &str| !self.stand_ins.contains(name) && self.own_string(name).is_some();
            let has_own = || TypeRegistry::named(from).is_some_and(is_own);
            return (is_text || has_own()).then_some(Conversion::Text);
        }
        let (Type::Struct(owner) | Type::Enum(owner)) = to else { return None };
        let of_trait = crate::names::from_trait(&crate::checker::type_to_expr(from, Span::default()));
        let stored = self.function_of_trait(owner, &of_trait, FROM_FN)?;
        Some(Conversion::From { owner: owner.to_string(), function: stored.to_string(), of_trait })
    }

    /// Whether `ty` has the trait `of_trait` in a function with the limits `here`. A pointer to a type with it doesn't,
    /// except for `Equatable`: `==` compares what two pointers lead to.
    pub fn has_trait(&self, ty: &Type, of_trait: &str, here: &[Limit]) -> HasTrait {
        let no = || HasTrait::No { inner: ty.clone(), needs: of_trait.to_string() };
        let owner = match ty {
            ty if ty.is_error() => return HasTrait::Open,
            // Every type has it, except for one that can have no value.
            _ if of_trait == DEBUG => {
                let is_open = |name: &str| self.stand_ins.contains(name) && !self.limited.contains(name);
                return match ty.behind_pointers() {
                    Type::Optional(_) => no(),
                    Type::Struct(name) if is_open(name) => HasTrait::Open,
                    _ => HasTrait::Yes,
                };
            }
            Type::Struct(name) if self.stand_ins.contains(name) => {
                let mut own = here.iter().filter(|limit| limit.name == *name).peekable();
                let is_open = own.peek().is_none() || own.clone().any(|limit| limit.of_trait.is_none());
                let known: Vec<&str> = own.filter_map(|limit| limit.of_trait.as_deref()).collect();
                return match known.contains(&of_trait) || crate::checker::has_halves(&known, of_trait) {
                    true => HasTrait::Yes,
                    false if is_open => HasTrait::Open,
                    false => no(),
                };
            }
            _ if of_trait == EQUATABLE => return self.is_equatable(ty, here),
            Type::Ref { .. } => return no(),
            _ if of_trait == HASHABLE => return self.is_hashable(ty, here),
            Type::StrView => return no(),
            _ if [CODABLE, ENCODABLE, DECODABLE].contains(&of_trait) => {
                return crate::checker::is_codable(self, ty, of_trait, here);
            }
            _ => Self::owner_name(ty),
        };
        match owner.and_then(|owner| Some((owner, self.impl_of(owner, of_trait)?))) {
            Some((owner, i)) => self.fits_impl(owner, i, here),
            None => no(),
        }
    }

    /// Whether `==` can compare two values of type `ty`.
    fn is_equatable(&self, ty: &Type, here: &[Limit]) -> HasTrait {
        let compared = self.compared(ty);
        if compared.has_function || compared.unknown.is_some() {
            return HasTrait::No { inner: ty.clone(), needs: EQUATABLE.to_string() };
        }
        let mut all = HasTrait::Yes;
        for param in compared.params {
            match self.has_trait(&Type::Struct(param), EQUATABLE, here) {
                HasTrait::Yes => {}
                HasTrait::Open => all = HasTrait::Open,
                no => return no,
            }
        }
        all
    }

    /// Whether a map can have keys of the type `ty`.
    fn is_hashable(&self, ty: &Type, here: &[Limit]) -> HasTrait {
        let mut is_open = false;
        let mut is_wrong_param = |name: &str| match self.has_trait(&Type::Struct(name.to_string()), HASHABLE, here) {
            HasTrait::Yes => false,
            HasTrait::Open => {
                is_open = true;
                false
            }
            HasTrait::No { .. } => true,
        };
        match self.find_no_key(ty, here, &mut is_wrong_param) {
            Some(found) => HasTrait::No { inner: found.ty, needs: HASHABLE.to_string() },
            None if is_open => HasTrait::Open,
            None => HasTrait::Yes,
        }
    }

    /// Whether the types in the brackets of `owner` have what its `impl` needs.
    pub fn fits_impl(&self, owner: &str, i: &ImplDef, here: &[Limit]) -> HasTrait {
        let args = self.instances.get(owner).map(|(_, args)| args.as_slice()).unwrap_or_default();
        let mut all = HasTrait::Yes;
        for (param, of_trait) in &i.limits {
            match args.get(*param).map_or(HasTrait::Open, |ty| self.has_trait(ty, of_trait, here)) {
                HasTrait::Yes => {}
                HasTrait::Open => all = HasTrait::Open,
                no => return no,
            }
        }
        all
    }

    /// True for a struct or enum that can be used as a type.
    pub fn is_type_name(&self, name: &str) -> bool {
        self.structs.contains_key(name) || self.enums.contains_key(name)
    }

    /// The name a type was declared with: `Stack` for `Stack[i64]`.
    pub fn declared_name<'n>(&'n self, name: &'n str) -> &'n str {
        self.instances.get(name).map_or(name, |(template, _)| template)
    }

    /// How many types are nested inside each other, counting the ones in brackets.
    pub fn nesting(&self, ty: &Type) -> usize {
        match ty {
            Type::List(t) | Type::Array(t, _) | Type::Optional(t) | Type::Range(t) => 1 + self.nesting(t),
            Type::Ref { inner, .. } | Type::CPtr { inner, .. } => 1 + self.nesting(inner),
            Type::Map(k, v) => 1 + self.nesting(k).max(self.nesting(v)),
            Type::Struct(n) | Type::Enum(n) => {
                let args = self.instances.get(n).map(|(_, args)| args.as_slice()).unwrap_or_default();
                1 + args.iter().map(|a| self.nesting(a)).max().unwrap_or(0)
            }
            Type::Fn(f) => 1 + f.types().map(|t| self.nesting(t)).max().unwrap_or(0),
            _ => 1,
        }
    }

    /// Adds a type that stands in for the type parameter `name`. If `holds_borrow` is true, it holds a
    /// borrow of data that nothing else can point at.
    pub fn add_stand_in(&mut self, name: &str, holds_borrow: bool) {
        // Neither name can be written in a program.
        let tag = format!("data behind {name}");
        let pointer = Type::make_ref(false, Type::Struct(tag.clone()));
        let borrow = ("the borrow".to_string(), pointer, Span::default());
        let fields = if holds_borrow { vec![borrow] } else { Vec::new() };
        for (name, fields) in [(tag, Vec::new()), (name.to_string(), fields)] {
            let def = StructDef {
                name: name.clone(),
                fields,
                span: Span::default(),
            };
            self.structs.insert(name, def);
        }
        self.stand_ins.insert(name.to_string());
    }

    /// Says which stand-ins have a limit in the code that is checked next. Any borrow can point into a value of such a
    /// type, so only the signatures in its traits tell what a borrow is from, as they do for whoever calls them. And
    /// one that holds a borrow can hold any.
    ///
    /// `keyed` are the ones that can be the keys of a map.
    pub fn limit(&mut self, limited: HashSet<String>, keyed: HashSet<String>) {
        const ANYTHING: &str = "anything";
        // No answer that is kept is about keys, so this needs no new version.
        self.keyed = keyed;
        // Then all that is known about the types stays right.
        if *self.limited == limited {
            return;
        }
        for name in self.limited.symmetric_difference(&limited) {
            let Some(def) = self.structs.get_mut(name) else { continue };
            match limited.contains(name) {
                true if def.fields.is_empty() => {}
                true => def.fields.push((ANYTHING.to_string(), Type::Unknown, Span::default())),
                false => def.fields.retain(|(field, ..)| field != ANYTHING),
            }
        }
        *self.limited = limited;
    }

    /// Adds the type of every place in a `ty` that nobody knows, because it is a type parameter with a limit.
    fn add_unknown_slot(&self, ty: &Type, slots: &mut HashSet<Type>) {
        if matches!(ty, Type::Struct(name) if self.limited.contains(name)) {
            slots.insert(Type::Unknown);
        }
    }

    /// Takes away what `add_stand_in` added.
    pub fn remove_stand_in(&mut self, name: &str) {
        self.structs.remove(&format!("data behind {name}"));
        self.structs.remove(name);
        self.stand_ins.remove(name);
    }

    /// True if a type parameter appears anywhere in `ty`.
    pub fn mentions_stand_in(&self, ty: &Type) -> bool {
        self.mentions_one_of(ty, &|name| self.stand_ins.contains(name))
    }

    /// The same for one that has no limit in the code that is checked now.
    pub fn mentions_open(&self, ty: &Type) -> bool {
        self.mentions_one_of(ty, &|name| self.stand_ins.contains(name) && !self.limited.contains(name))
    }

    /// True if the struct or enum that `is_one` looks for appears anywhere in `ty`.
    pub fn mentions_one_of(&self, ty: &Type, is_one: &impl Fn(&str) -> bool) -> bool {
        let has = |ty: &Type| self.mentions_one_of(ty, is_one);
        match ty {
            Type::Struct(n) | Type::Enum(n) => {
                is_one(n) || self.instances.get(n).is_some_and(|(_, args)| args.iter().any(has))
            }
            Type::List(t) | Type::Array(t, _) | Type::Optional(t) | Type::Range(t) => has(t),
            Type::Ref { inner, .. } => has(inner),
            Type::Map(k, v) => has(k) || has(v),
            Type::Fallible { ok, err } => has(ok) || has(err),
            Type::Fn(f) => f.types().any(has),
            _ => false,
        }
    }

    /// True if it depends on a type parameter whether `ty` can be copied: `T`, `T?` or `[T; 4]`. Also
    /// true for a type that couldn't be worked out without knowing `T`.
    pub fn copying_is_open(&self, ty: &Type) -> bool {
        match ty {
            Type::Struct(name) => self.stand_ins.contains(name),
            Type::Optional(inner) | Type::Array(inner, _) => self.copying_is_open(inner),
            Type::Error | Type::Unknown => true,
            _ => false,
        }
    }

    /// True if copying is how a loop, `when` or `else` at `site` hands over a borrowed item.
    ///
    /// In generic code, an item whose type depends on a type parameter always comes as a pointer.
    /// Otherwise the same code would mean something else for `int` than for `str`.
    pub fn copies_item(&self, ty: &Type, site: Span) -> bool {
        self.is_auto_copy(ty) && !self.pointer_sites.contains(&site)
    }

    /// The structs of C that a union has as a field, or in one.
    pub fn structs_in_unions(&self) -> HashSet<String> {
        let mut found = HashSet::new();
        for (name, _) in self.c_layouts.iter().filter(|(_, c)| c.is_union) {
            self.add_c_structs(&Type::Struct(name.clone()), &mut found);
        }
        found
    }

    fn add_c_structs(&self, ty: &Type, found: &mut HashSet<String>) {
        self.for_each_part(ty, &mut HashSet::new(), &mut |part, _| match part {
            Type::Struct(name) if !found.insert(name.clone()) => {}
            part => self.add_c_structs(part, found),
        });
    }

    /// How an argument that is the struct `name` goes to the small function in C.
    pub fn way_to_c(&self, name: &str) -> CWay {
        let size = self.c_layouts[name].size;
        match self.is_all_known(name) {
            true if size <= IN_REGISTERS || size <= 2 * IN_REGISTERS && self.is_all_float(name) => CWay::Itself,
            false if size <= IN_REGISTERS => CWay::Words(size.div_ceil(8)),
            // This way it's only copied once.
            _ => CWay::Pointer,
        }
    }

    /// The same for a result. One that is larger than four vectors is always in memory, and the one who calls says where.
    pub fn way_from_c(&self, name: &str) -> CWay {
        let size = self.c_layouts[name].size;
        if size > 4 * IN_REGISTERS || self.is_all_known(name) { CWay::Itself } else { CWay::Words(size.div_ceil(8)) }
    }

    /// Whether the program calls this C function itself, and not through a small one that knows the header. Then a struct
    /// isn't copied for the small one. For that, clang has to pass the struct in Kraken just like the one in C.
    pub fn calls_itself(&self, function: &str) -> bool {
        let sig = self.functions.get(function).filter(|_| self.c_by_name.contains(function));
        sig.is_some_and(|sig| {
            let mut types = sig.params.iter().map(|(_, ty, _)| ty).chain([&sig.return_type]);
            types.all(
                |ty| !matches!(ty, Type::Struct(name) if self.c_layouts[name].size == 0 || !self.is_all_known(name)),
            )
        })
    }

    /// Whether the program calls this C function itself, and gets a struct that is too large for registers.
    pub fn gives_in_memory(&self, function: &str) -> bool {
        self.calls_itself(function) && self.is_large_in_c(&self.functions[function].return_type)
    }

    /// Whether a value of this type is too large for registers. Then a copy of it goes through memory.
    pub fn is_large(&self, ty: &Type) -> bool {
        self.estimated_type_size(ty).is_some_and(|size| size > IN_REGISTERS)
    }

    /// Whether this is a struct of C that is too large for registers, apart from one with only decimal numbers on ARM.
    pub fn is_large_in_c(&self, ty: &Type) -> bool {
        matches!(ty, Type::Struct(name) if self.c_layouts[name].size > IN_REGISTERS)
    }

    /// Whether a C function on ARM gets the address of a copy if a program gives it this struct. Four `f64` go in registers.
    pub fn goes_by_address(&self, name: &str) -> bool {
        let size = self.c_layouts[name].size;
        size > 2 * IN_REGISTERS || size > IN_REGISTERS && !(self.is_all_float(name) && self.smallest_part(name) == 8)
    }

    /// The size of the smallest number in a struct of C.
    pub fn smallest_part(&self, name: &str) -> usize {
        let fields = self.structs[name].fields.iter().zip(&self.c_layouts[name].fields);
        let sizes = fields.map(|((_, ty, _), place)| match ty.in_arrays() {
            Type::Struct(inner) => self.smallest_part(inner),
            _ => place.align,
        });
        sizes.min().unwrap_or(1)
    }

    /// Whether everything in a struct is an `f32` or an `f64`.
    fn is_all_float(&self, name: &str) -> bool {
        self.structs[name].fields.iter().all(|(_, ty, _)| match ty.in_arrays() {
            Type::Struct(inner) => self.is_all_float(inner),
            ty => matches!(ty, Type::Float(_)),
        })
    }

    /// Whether a struct of C has only what its fields in Kraken say, so that both have the same type for clang.
    fn is_all_known(&self, name: &str) -> bool {
        let layout = &self.c_layouts[name];
        let mut order: Vec<_> = self.structs[name].fields.iter().zip(&layout.fields).collect();
        order.sort_by_key(|(_, place)| place.at);
        let (mut end, mut align) = (0usize, 1);
        let has_no_gap = order.into_iter().all(|((_, ty, _), place)| {
            let is_next = place.at == end.next_multiple_of(place.align);
            (end, align) = (place.at + place.size, align.max(place.align));
            is_next && !matches!(ty.in_arrays(), Type::Struct(inner) if !self.is_all_known(inner))
        });
        !layout.is_union
            && !layout.has_more
            && has_no_gap
            && layout.align == align
            && layout.size == end.next_multiple_of(align)
    }

    pub fn is_c_union(&self, name: &str) -> bool {
        self.c_layouts.get(name).is_some_and(|c| c.is_union)
    }

    /// The first struct in a value of type `ty` that has parts only C knows, if there is no C pointer that the program
    /// can name.
    pub fn only_unknown_parts(&self, ty: &Type) -> Option<String> {
        let mut unknown = None;
        let is_known = self.finds_c_pointer(ty, &mut HashSet::new(), &mut unknown);
        unknown.filter(|_| !is_known)
    }

    /// Whether only C knows everything that is in this struct. One of its parts could be a pointer.
    pub fn has_unknown_parts(&self, name: &str) -> bool {
        self.c_layouts.get(name).is_some_and(|c| c.is_union || c.has_more)
    }

    /// Whether a value of this type has a pointer of C in it, also behind a `&`.
    pub fn holds_c_pointer(&self, ty: &Type) -> bool {
        let mut unknown = None;
        self.finds_c_pointer(ty, &mut HashSet::new(), &mut unknown) || unknown.is_some()
    }

    /// Whether there is a C pointer in it. `unknown` is the first struct that could have another one.
    fn finds_c_pointer(&self, ty: &Type, visited: &mut HashSet<String>, unknown: &mut Option<String>) -> bool {
        match ty {
            Type::CPtr { .. } => true,
            Type::Ref { inner, .. } => self.finds_c_pointer(inner, visited, unknown),
            _ => {
                if let Type::Struct(name) = ty
                    && self.has_unknown_parts(name)
                {
                    unknown.get_or_insert_with(|| name.clone());
                }
                let mut found = false;
                self.for_each_part(ty, visited, &mut |part, visited| {
                    found |= self.finds_c_pointer(part, visited, unknown);
                });
                found
            }
        }
    }

    /// Collects every `U` reachable through a mutable reference (`&mut U`) inside `ty`,
    /// stopping inside immutable `&T` references (which forbid interior mutation).
    pub fn mut_ref_inner_types(&self, ty: &Type) -> Vec<Type> {
        let mut out = Vec::new();
        self.mut_ref_inner_types_rec(ty, &mut out, &mut HashSet::new());
        out
    }

    /// The part of `mut_ref_inner_types` that a function can store something in. It can only call a closure, and a
    /// closure keeps nothing of what it is given.
    pub fn stores_in(&self, ty: &Type) -> Vec<Type> {
        let mut types = self.mut_ref_inner_types(ty);
        types.retain(|ty| !matches!(ty, Type::Fn(f) if f.is_closure));
        types
    }

    fn mut_ref_inner_types_rec(
        &self,
        ty: &Type,
        out: &mut Vec<Type>,
        visited: &mut HashSet<String>,
    ) {
        match ty {
            Type::Ref {
                mutable: true,
                inner,
            } => {
                out.push((**inner).clone());
                self.mut_ref_inner_types_rec(inner, out, visited);
            }
            Type::Ref { mutable: false, .. } => {}
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => {
                self.mut_ref_inner_types_rec(inner, out, visited);
            }
            Type::Map(k, v) => {
                self.mut_ref_inner_types_rec(k, out, visited);
                self.mut_ref_inner_types_rec(v, out, visited);
            }
            Type::Struct(name) => {
                if !visited.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.structs.get(name) {
                    for (_, fty, _) in &def.fields {
                        self.mut_ref_inner_types_rec(fty, out, visited);
                    }
                }
            }
            Type::Enum(name) => {
                if !visited.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.enums.get(name) {
                    for var in &def.variants {
                        for (_, fty, _) in &var.fields {
                            self.mut_ref_inner_types_rec(fty, out, visited);
                        }
                    }
                }
            }
            Type::Fallible { ok, err } => {
                self.mut_ref_inner_types_rec(ok, out, visited);
                self.mut_ref_inner_types_rec(err, out, visited);
            }
            _ => {}
        }
    }

    /// Conservative byte size estimate for `ty`, returning `None` on overflow.
    pub fn estimated_type_size(&self, ty: &Type) -> Option<usize> {
        let mut visiting = HashSet::new();
        let mut memo = HashMap::new();
        self.estimated_type_size_inner(ty, &mut visiting, &mut memo)
    }

    /// Does the same, and remembers the size of `ty` and of every type in it. Without that, a long chain
    /// of types would be gone through once for each of them.
    pub fn find_size(&mut self, ty: &Type) -> Option<usize> {
        let mut found = HashMap::new();
        let size = self.estimated_type_size_inner(ty, &mut HashSet::new(), &mut found);
        // The size of a type that is inside itself depends on where the walk started.
        found.retain(|name, _| !self.inline_cycle_types.contains(name));
        self.sizes.extend(found);
        size
    }

    fn estimated_type_size_inner(
        &self,
        ty: &Type,
        visiting: &mut HashSet<String>,
        memo: &mut HashMap<String, usize>,
    ) -> Option<usize> {
        match ty {
            Type::Int(IntType::I8 | IntType::U8) | Type::Bool => Some(1),
            Type::Int(IntType::I16 | IntType::U16) => Some(2),
            Type::Int(IntType::I32 | IntType::U32) | Type::Float(FloatType::F32) | Type::Char => {
                Some(4)
            }
            _ if is_view(ty) => Some(16),
            Type::Int(IntType::I64 | IntType::U64 | IntType::Isize | IntType::Usize)
            | Type::Float(FloatType::F64)
            | Type::Fn(_)
            | Type::CPtr { .. }
            | Type::Ref { .. } => Some(8),
            Type::Int(IntType::I128 | IntType::U128) | Type::StrView | Type::Range(_) => Some(16),
            Type::Str | Type::List(_) => Some(24),
            Type::Map(_, _) => Some(32),
            Type::Void | Type::Never | Type::Unknown | Type::Error => Some(1),
            Type::Optional(inner) => {
                if is_nullable_pointer(ty) || self.is_boxed_optional(inner) {
                    Some(8)
                } else {
                    self.estimated_type_size_inner(inner, visiting, memo)?
                        .checked_add(8)
                }
            }
            Type::Fallible { ok, err } => {
                let ok_sz = self.estimated_type_size_inner(ok, visiting, memo)?;
                let err_sz = self.estimated_type_size_inner(err, visiting, memo)?;
                ok_sz.max(err_sz).checked_add(8)
            }
            Type::Array(inner, len) => {
                if *len == 0 {
                    Some(1)
                } else {
                    let esz = self.estimated_type_size_inner(inner, visiting, memo)?;
                    esz.checked_mul(*len)
                }
            }
            Type::Struct(name) => {
                if let Some(&sz) = self.sizes.get(name).or_else(|| memo.get(name)) {
                    return Some(sz);
                }
                if !visiting.insert(name.clone()) {
                    return Some(1);
                }
                let mut total = 0usize;
                if let Some(def) = self.structs.get(name) {
                    for (_, fty, _) in &def.fields {
                        let fsz = self.estimated_type_size_inner(fty, visiting, memo)?;
                        total = total.checked_add(fsz)?;
                    }
                }
                visiting.remove(name);
                let sz = total.max(1);
                memo.insert(name.clone(), sz);
                Some(sz)
            }
            Type::Enum(name) => {
                if let Some(&sz) = self.sizes.get(name).or_else(|| memo.get(name)) {
                    return Some(sz);
                }
                if !visiting.insert(name.clone()) {
                    return Some(1);
                }
                let mut max_var = 0usize;
                if let Some(def) = self.enums.get(name) {
                    for v in &def.variants {
                        let mut vsz = 0usize;
                        for (_, fty, _) in &v.fields {
                            let fsz = if self.is_boxed_enum_field(name, fty) {
                                8
                            } else {
                                self.estimated_type_size_inner(fty, visiting, memo)?
                            };
                            vsz = vsz.checked_add(fsz)?;
                        }
                        max_var = max_var.max(vsz);
                    }
                }
                visiting.remove(name);
                let sz = max_var.checked_add(8)?;
                memo.insert(name.clone(), sz);
                Some(sz)
            }
        }
    }
}

/// The structs and enums that `pointer_leaves_rec` has been in.
#[derive(Default)]
struct Walked {
    /// The ones that it is in now.
    inside: Vec<String>,
    /// How often it has been in each one.
    times: HashMap<String, usize>,
}

/// Adds a pointer, unless there are two of its type already.
fn add_leaf(ty: &Type, out: &mut Vec<Type>) {
    if out.iter().filter(|known| *known == ty).count() < 2 {
        out.push(ty.clone());
    }
}

fn collect_inline_containment_deps(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Struct(n) | Type::Enum(n) => out.push(n.clone()),
        Type::Optional(inner) => {
            if !matches!(inner.as_ref(), Type::Ref { .. }) {
                collect_inline_containment_deps(inner, out);
            }
        }
        Type::Array(elem, len) => {
            if *len > 0 {
                collect_inline_containment_deps(elem, out);
            }
        }
        Type::Fallible { ok, err } => {
            collect_inline_containment_deps(ok, out);
            collect_inline_containment_deps(err, out);
        }
        _ => {}
    }
}

fn collect_owned_containment_deps(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Struct(n) | Type::Enum(n) => out.push(n.clone()),
        Type::List(inner) | Type::Optional(inner) => {
            if !matches!(inner.as_ref(), Type::Ref { .. }) {
                collect_owned_containment_deps(inner, out);
            }
        }
        Type::Array(elem, len) => {
            if *len > 0 {
                collect_owned_containment_deps(elem, out);
            }
        }
        Type::Map(_, v) => collect_owned_containment_deps(v, out),
        Type::Fallible { ok, err } => {
            collect_owned_containment_deps(ok, out);
            collect_owned_containment_deps(err, out);
        }
        _ => {}
    }
}

/// Deterministic iterative/recursive Tarjan strongly connected components algorithm.
fn tarjan_scc(n: usize, adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct State<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }
    fn strongconnect(v: usize, st: &mut State<'_>) {
        st.indices[v] = Some(st.index);
        st.lowlink[v] = st.index;
        st.index += 1;
        st.stack.push(v);
        st.on_stack[v] = true;

        for &w in &st.adj[v] {
            if st.indices[w].is_none() {
                strongconnect(w, st);
                st.lowlink[v] = st.lowlink[v].min(st.lowlink[w]);
            } else if st.on_stack[w] {
                st.lowlink[v] = st.lowlink[v].min(st.indices[w].unwrap());
            }
        }

        if st.lowlink[v] == st.indices[v].unwrap() {
            let mut comp = Vec::new();
            while let Some(w) = st.stack.pop() {
                st.on_stack[w] = false;
                comp.push(w);
                if w == v {
                    break;
                }
            }
            st.sccs.push(comp);
        }
    }

    let mut st = State {
        adj,
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for v in 0..n {
        if st.indices[v].is_none() {
            strongconnect(v, &mut st);
        }
    }
    st.sccs
}

/// The walks through types that must not do the same work twice, next to simple ones that do.
#[cfg(test)]
mod walks {
    use super::*;

    /// Every pointer in a `ty`, one for each way to get there, and twice for what a list can repeat.
    fn all_leaves(r: &TypeRegistry, ty: &Type, out: &mut Vec<Type>, inside: &mut Vec<String>) {
        if !r.contains_borrow(ty) {
            return;
        }
        let first = out.len();
        let mut parts = Vec::new();
        r.for_each_part(ty, &mut HashSet::new(), &mut |part, _| parts.push(part.clone()));
        let mut any_number = matches!(ty, Type::List(_) | Type::Array(..) | Type::Map(..));
        match ty {
            Type::Struct(name) | Type::Enum(name) => {
                if inside.contains(name) {
                    return;
                }
                inside.push(name.clone());
                parts.iter().for_each(|part| all_leaves(r, part, out, inside));
                inside.pop();
                any_number = parts.iter().any(|part| r.holds_inline(part, ty));
            }
            _ if parts.is_empty() => out.push(ty.clone()),
            _ => parts.iter().for_each(|part| all_leaves(r, part, out, inside)),
        }
        if any_number {
            out.extend(out[first..].to_vec());
        }
    }

    fn all_fields(r: &TypeRegistry, ty: &Type) -> usize {
        match ty {
            _ if !r.contains_borrow(ty) => 0,
            Type::Struct(name) => r.structs[name].fields.iter().map(|(_, t, _)| all_fields(r, t)).sum(),
            _ => 1,
        }
    }

    fn all_places(r: &TypeRegistry, wanted: &Type, from: &Type, inside: &mut Vec<String>) -> usize {
        let many_if = |any: bool| if any { 2 } else { 0 };
        let mut slots = HashSet::new();
        let mut parts = Vec::new();
        r.for_each_part(from, &mut HashSet::new(), &mut |part, _| parts.push(part.clone()));
        if from == wanted {
            parts.iter().for_each(|part| r.owned_slots(part, &mut slots, &mut HashSet::new()));
            return 1 + many_if(slots.contains(wanted));
        }
        let name = match from {
            Type::Ref { mutable: true, inner } => return all_places(r, wanted, inner, inside),
            Type::Struct(name) | Type::Enum(name) => Some(name.clone()),
            _ => None,
        };
        if name.as_ref().is_some_and(|name| inside.contains(name)) {
            r.owned_slots(from, &mut slots, &mut HashSet::new());
            return many_if(slots.contains(wanted));
        }
        inside.extend(name.clone());
        let found: usize = parts.iter().map(|part| all_places(r, wanted, part, inside)).sum();
        if name.is_some() {
            inside.pop();
        }
        match from {
            Type::List(_) | Type::Array(..) | Type::Map(..) => many_if(found > 0),
            _ => found,
        }
    }

    /// Each type with how often it is there, up to two times, in the order of the first ones.
    fn counted(leaves: &[Type]) -> Vec<(Type, usize)> {
        let mut found: Vec<(Type, usize)> = Vec::new();
        for leaf in leaves {
            match found.iter_mut().find(|(ty, _)| ty == leaf) {
                Some((_, count)) => *count = 2,
                None => found.push((leaf.clone(), 1)),
            }
        }
        found
    }

    #[test]
    fn walking_through_types_stays_the_same() {
        let from_env = |name: &str, usual: usize| std::env::var(name).map_or(usual, |n| n.parse().expect("a number"));
        let (rounds, mut seed) = (from_env("KRAKEN_STEPS", 400), from_env("KRAKEN_SEED", 3));
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % below
        };
        let (mut several, mut one_place, mut beside) = (0, 0, 0);
        for round in 0..rounds {
            let count = 1 + next(5);
            let mut r = TypeRegistry::default();
            let named = |i: usize| match i % 3 {
                2 => Type::Enum(format!("S{i}")),
                _ => Type::Struct(format!("S{i}")),
            };
            for i in 0..count {
                let mut field = |j: usize| {
                    // Without a list, optional or pointer in between, only an earlier type fits.
                    let (any, earlier) = (named(next(count)), if i > 0 { named(next(i)) } else { Type::Bool });
                    let ty = match next(13) {
                        0 => Type::StrView,
                        1 => Type::Bool,
                        2 => Type::Str,
                        3 => Type::make_ref(true, Type::Bool),
                        4 => Type::make_ref(true, any),
                        5 => Type::make_ref(false, any),
                        6 => Type::List(Box::new(any)),
                        7 => Type::Optional(Box::new(any)),
                        8 => Type::Map(Box::new(Type::Str), Box::new(any)),
                        9 => Type::Array(Box::new(earlier), 2),
                        10 => Type::List(Box::new(Type::StrView)),
                        _ => earlier,
                    };
                    (format!("f{j}"), ty, Span::default())
                };
                let fields: Vec<_> = (0..1 + i % 3).map(&mut field).collect();
                let (name, span) = (format!("S{i}"), Span::default());
                if i % 3 == 2 {
                    let fields = fields.into_iter().map(|(name, ty, span)| (Some(name), ty, span)).collect();
                    let variants = vec![VariantDef { name: "V".to_string(), fields, span }];
                    r.enums.insert(name.clone(), EnumDef { name, variants, span });
                } else {
                    r.structs.insert(name.clone(), StructDef { name, fields, span });
                }
            }
            r.analyze_recursive_types();
            let mut types: Vec<Type> = (0..count).map(named).collect();
            types.extend((0..count).map(|i| Type::List(Box::new(named(i)))));
            types.extend((0..count).map(|i| Type::make_ref(true, named(i))));
            for ty in &types {
                let mut all = Vec::new();
                all_leaves(&r, ty, &mut all, &mut Vec::new());
                let found = r.pointer_leaves(ty);
                assert_eq!(counted(&found), counted(&all), "round {round}, {ty}: {:?}", r.structs);
                assert!(found.len() <= 2 * counted(&all).len(), "{found:?}");
                assert_eq!(r.keeps_several_pointers(ty), all.len() > 1, "round {round}, {ty}");
                assert_eq!(r.pointer_fields(ty), all_fields(&r, ty).min(2), "round {round}, {ty}");
                several += usize::from(all.len() > found.len());
                for from in &types {
                    let real = all_places(&r, ty, from, &mut Vec::new()).min(2);
                    assert_eq!(r.places_of(ty, from, &mut HashMap::new()), real, "round {round}, {ty} in {from}: {:?} {:?}", r.structs, r.enums);
                    one_place += usize::from(real == 1);
                    beside += usize::from(r.view_beside(ty, from, &types[..1]));
                }
            }
        }
        assert!(several > 100 && one_place > 100 && beside > 100, "{several} {one_place} {beside}");
    }

    /// Two fields of the type before, twenty times. Without remembering, that is a million walks.
    #[test]
    fn many_types_inside_each_other() {
        let mut r = TypeRegistry::default();
        let last = 20;
        for i in 0..=last {
            let inner = |list: bool| match (i, list) {
                (0, _) => Type::StrView,
                (_, true) => Type::List(Box::new(Type::Struct(format!("S{}", i - 1)))),
                (_, false) => Type::Struct(format!("S{}", i - 1)),
            };
            for (kind, list) in [("S", i % 2 == 0), ("I", false)] {
                let ty = match (kind, i) {
                    ("I", 1..) => Type::Struct(format!("I{}", i - 1)),
                    ("I", _) => Type::make_ref(true, Type::Bool),
                    _ => inner(list),
                };
                let field = |name: &str| (name.to_string(), ty.clone(), Span::default());
                let name = format!("{kind}{i}");
                r.structs.insert(name.clone(), StructDef { name, fields: vec![field("a"), field("b")], span: Span::default() });
            }
        }
        let (lists, inline) = (Type::Struct(format!("S{last}")), Type::Struct(format!("I{last}")));
        assert_eq!(r.pointer_leaves(&lists), [Type::StrView, Type::StrView]);
        assert!(r.keeps_several_pointers(&lists));
        assert_eq!(r.pointer_fields(&inline), 2);
        assert_eq!(r.places_of(&Type::Struct("S0".to_string()), &lists, &mut HashMap::new()), 2);
        assert_eq!(r.places_of(&Type::Bool, &inline, &mut HashMap::new()), 2);
        assert!(!r.view_beside(&inline, &lists, std::slice::from_ref(&lists)));
        let mut deep = Type::StrView;
        for _ in 0..20 {
            deep = Type::List(Box::new(deep));
        }
        assert_eq!(r.pointer_leaves(&deep), [Type::StrView, Type::StrView]);
    }
}
