use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::arm_numbers::{self, Covered, NO_LETTERS, Order};
use crate::ast::*;
use crate::c_results::write_straight;
use crate::fixed_tables::FixedTables;
use crate::joined::join;
use crate::checker::{BUILTIN_ASSERT, block_reads, copied_by, index_has_parts, is_key_to_read, only_reads, reads, stmts_read, wants_view, with_names};
use crate::handed_on::hand_on;
use crate::names::{IN_MODULE, without_modules};
use crate::parts::MovedParts;
use crate::span::{SourceFile, Span};
use crate::types::{
    CParam, ConstVal, Conversion, FloatType, FnSig, FnType, IntType, ItemsOp, LetterOp, ListOp, NumberOp, REPLACE, SAME_PLACE, RESULT_BY_ADDRESS, TotalOp,
    SigPlaces, TEXT_OF, TextOp, Type, TypeRegistry, bytes_view, has_unknown_ty, is_bytes, is_nullable_pointer, is_shown_in_steps, is_view, item_expected,
    pointee_expected, version_name,
};

mod byte_loops;
mod rows;

use byte_loops::ScaledReq;
use rows::Row;

pub type LocalId = usize;

/// What `index_of` gives.
fn found_at() -> Type {
    Type::Optional(Box::new(Type::Int(IntType::Usize)))
}
pub type BlockId = usize;

#[derive(Debug, Clone)]
pub struct IrModule {
    pub structs: Vec<IrStruct>,
    pub enums: Vec<IrEnum>,
    pub consts: Vec<IrGlobalConst>,
    pub functions: Vec<IrFunction>,
    pub tests: Vec<IrTest>,
    /// The files, each with the position of its first byte. A message about a failed check needs them to say
    /// where it is, and says nothing about that without them.
    pub sources: Vec<(SourceFile, usize)>,
    /// The names for the linker of the C functions that have other ones than in C, see `c_code::private`.
    pub c_names: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct IrTest {
    pub name: String,
    pub func: IrFunction,
}

#[derive(Debug, Clone)]
pub struct IrGlobalConst {
    pub name: String,
    pub ty: Type,
    pub value: ConstVal,
}

#[derive(Debug, Clone)]
pub struct IrStruct {
    pub name: String,
    pub fields: Vec<(String, Type)>,
}

#[derive(Debug, Clone)]
pub struct IrEnum {
    pub name: String,
    pub variants: Vec<IrVariant>,
}

#[derive(Debug, Clone)]
pub struct IrVariant {
    pub name: String,
    pub fields: Vec<(Option<String>, Type)>,
}

#[derive(Debug, Clone)]
pub struct IrLoopRegion {
    /// Single-entry preheader block executed once before entering `body_blocks`.
    pub preheader: BlockId,
    /// All basic blocks belonging exclusively to this loop.
    pub body_blocks: Vec<BlockId>,
    /// First basic block of the loop body iteration.
    pub body_entry: BlockId,
    /// Loop increment/latch block executed at the end of each iteration.
    pub step_bb: BlockId,
    /// Loop exit block jumped to upon normal termination.
    pub exit_bb: BlockId,
    /// Induction variable incremented in `step_bb`.
    pub idx_local: LocalId,
}

#[derive(Debug, Clone)]
pub struct IrFunction {
    pub name: String,
    pub params: Vec<(LocalId, String, Type)>,
    pub return_type: Type,
    pub error_type: Option<Type>,
    pub locals: Vec<IrLocal>,
    pub blocks: Vec<IrBlock>,
    pub loop_regions: Vec<IrLoopRegion>,
    /// Set if this is the body of a closure.
    pub closure: Option<IrClosure>,
    /// True if it belongs to the function after it: a closure, or a version of a function for a closure. The C compiler
    /// can only merge them if they are in the same file.
    pub with_next: bool,
    /// Where it is declared, like `at` of a check. None for a closure, and for a function that the compiler made.
    pub declared_at: Option<usize>,
    /// Set if this runs another function in a way that only C code can.
    pub starts: Option<IrStart>,
    /// The variables that clang has to keep in a normal register on ARM, see `divisors`.
    pub in_registers: HashSet<LocalId>,
}

/// What a function does that runs the closure of `sync.spawn(|| ..)` or `sync.catch_panic(|| ..)`. In its body is only the
/// call, with its own parameters. If it gives a task, the result of the call goes there.
#[derive(Debug, Clone)]
pub struct IrStart {
    /// What the call gives. It closes right away, if nobody gets the task.
    pub result: Type,
    pub way: IrWay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrWay {
    Task,
    /// A task with a thread of its own.
    Thread,
    /// Right here, and the program goes on after a panic. The first parameter is the closure.
    Caught,
    /// Called by C. It ends the program if there is a panic, because that can't go on through the functions of C. If C keeps
    /// it, C can call it whenever it likes. If not, only until the call that gives it to C is done.
    FromC {
        is_kept: bool,
        /// Whether C can free the closure that it calls, also while it runs.
        frees: bool,
    },
}

/// What C gets for a function with a `data`.
#[derive(Clone, Copy)]
struct KeptForC {
    /// The address of the function that C calls.
    way: LocalId,
    /// The closure itself, which is the `void *` in C.
    value: LocalId,
    /// The address of the function that lets go of the closure, if C wants one.
    free: Option<LocalId>,
}

/// A function that C calls. `is_kept` tells whether that can also be after the call that gives it to C.
fn during_or_after(is_kept: bool) -> IrWay {
    IrWay::FromC { is_kept, frees: false }
}

/// What the function of a closure gets besides its parameters.
#[derive(Debug, Clone)]
pub struct IrClosure {
    pub ty: FnType,
    /// The variables outside that it uses. Each is a local here, but it lives in the function around it. The closure
    /// only has a pointer to it.
    pub captured: Vec<LocalId>,
    /// True if the variables live in the closure itself, which is a function value then. See `IrInst::KeepClosure`.
    pub owns: bool,
}

impl IrFunction {
    pub fn captured(&self) -> &[LocalId] {
        self.closure.as_ref().map_or(&[], |closure| &closure.captured)
    }

    /// Whether it starts a task or catches a panic. Then the program needs the part of the runtime for tasks.
    pub fn starts_task(&self) -> bool {
        self.starts.as_ref().is_some_and(|start| !matches!(start.way, IrWay::FromC { .. }))
    }

    /// Whether C calls it, instead of the function after it.
    pub fn is_called_by_c(&self) -> bool {
        self.starts.as_ref().is_some_and(|start| matches!(start.way, IrWay::FromC { .. }))
    }

    /// Whether C can still call it after the call that has given it to C.
    pub fn is_kept_by_c(&self) -> bool {
        self.starts.as_ref().is_some_and(|start| matches!(start.way, IrWay::FromC { is_kept: true, .. }))
    }

    /// The locals that have a value when the function starts.
    pub fn given(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.params.iter().map(|(id, _, _)| *id).chain(self.captured().iter().copied())
    }
}

/// Whether a text is going to be printed. Then it is written out and emptied whenever it is long, so that a large value
/// never is in memory as a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Printed {
    No,
    Yes,
    /// If this variable of the type `bool` is true.
    If(LocalId),
}

/// What the name of the second version of a type's own `string` ends with. It adds the text to another one.
pub const SHOW: &str = "$show";

#[derive(Debug, Clone)]
pub struct IrLocal {
    pub id: LocalId,
    #[allow(dead_code)]
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub struct IrBlock {
    pub id: BlockId,
    pub insts: Vec<IrInst>,
    pub term: IrTerm,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IrConst {
    Int(u128, bool, IntType), // (magnitude, negative, type)
    Float(f64, FloatType),
    Char(char),
    Bool(bool),
    StrView(String),
    /// A pointer to a `&str` that is a constant of the program.
    StrViewPlace(String),
    NumericMin(Type),
    NumericMax(Type),
    FloatInf(FloatType),
    FloatNan(FloatType),
    /// A function as a value, by its full name.
    Function(String),
    /// These three are only in a table that stays in the program, see `fixed_tables`.
    List(Vec<IrConst>),
    Array(Vec<IrConst>),
    /// With a value for each field.
    Struct(Vec<IrConst>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pred {
    Nan,
    Inf,
    Finite,
    /// What kind of letter a `u8` is.
    Byte(LetterOp),
    /// The same for a `char`.
    Char(LetterOp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatMathUnary {
    Abs,
    Sqrt,
    Floor,
    Ceil,
    Round,
    Trunc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatMathBinary {
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntUnaryOp {
    Abs,
    CountOnes,
    LeadingZeros,
    TrailingZeros,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntMathOp {
    Min,
    Max,
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    SaturatingAdd,
    SaturatingSub,
    SaturatingMul,
}

/// `at` in an `IrPlace` or `IrInst` is what the message points at if a check there ends the program. It can
/// start before an operator, right after the left side. It is empty if the check can't fail.
#[derive(Debug, Clone)]
pub enum IrPlace {
    Local(LocalId),
    Const(String),
    Deref(LocalId),
    Field {
        base: Box<IrPlace>,
        #[allow(dead_code)]
        struct_name: String,
        field_name: String,
        #[allow(dead_code)]
        field_idx: usize,
        auto_deref_count: usize,
    },
    Index {
        base: Box<IrPlace>,
        index: LocalId,
        elem_ty: Type,
        container_ty: Type,
        auto_deref_count: usize,
        bounds_elided: bool,
        at: Span,
    },
}

impl IrPlace {
    /// The local that this place is in, and the fields that lead to it from there. `None` if the way
    /// goes through a pointer or an item.
    pub fn path_in_local(&self) -> Option<(LocalId, Vec<String>)> {
        match self {
            IrPlace::Local(id) => Some((*id, Vec::new())),
            IrPlace::Field { base, field_name, auto_deref_count: 0, .. } => {
                let (id, mut path) = base.path_in_local()?;
                path.push(field_name.clone());
                Some((id, path))
            }
            _ => None,
        }
    }

    /// Whether reaching this place looks up a map key.
    #[allow(dead_code)]
    fn through_map(&self) -> bool {
        match self {
            IrPlace::Local(_) | IrPlace::Const(_) | IrPlace::Deref(_) => false,
            IrPlace::Field { base, .. } => base.through_map(),
            IrPlace::Index { base, container_ty, .. } => {
                matches!(container_ty, Type::Map(..)) || base.through_map()
            }
        }
    }

    /// Whether reaching this place evaluates any container index (list, array, or map).
    fn through_index(&self) -> bool {
        match self {
            IrPlace::Local(_) | IrPlace::Const(_) | IrPlace::Deref(_) => false,
            IrPlace::Field { base, .. } => base.through_index(),
            IrPlace::Index { .. } => true,
        }
    }
}

#[derive(Debug, Clone)]
pub enum IrFormatPart {
    Text(String),
    Value(LocalId, Type, Option<FormatSpec>),
    /// A value inside of another one, so a text gets quotes.
    Item(LocalId, Type),
}

impl IrFormatPart {
    /// The variable that this part shows, and its type.
    pub fn value(&self) -> Option<(LocalId, &Type)> {
        match self {
            Self::Text(_) => None,
            Self::Value(id, ty, _) | Self::Item(id, ty) => Some((*id, ty)),
        }
    }

    /// True if this can't be added to a text in one step.
    pub fn has_steps(&self) -> bool {
        matches!(self, Self::Item(..)) || self.value().is_some_and(|(_, ty)| is_shown_in_steps(ty.behind_pointers()))
    }
}

/// The functions of `std/traits` that a collection of the library shows its items with. The last one gives the text back.
const SHOW_TEXT: &str = "std/traits::show";
const SHOW_ITEM: &str = "std/traits::show_item[";
const SHOWN: &str = "std/traits::shown";

#[derive(Debug, Clone)]
pub enum IrCallee {
    /// A declared function, by its full name.
    Function(String),
    /// A function value, or a closure.
    Value(LocalId),
    /// The closure in this local, where it is known which function that is.
    Closure { function: String, closure: LocalId },
    /// A function of text that is written in C.
    Text(TextOp),
    /// `retain` or `sort_by`, with a pointer to the list or array, and the closure. The code for it is written out for each
    /// call. `function` is what the closure runs, where that is known.
    List { op: ItemsOp, item: Type, function: Option<String> },
}

impl IrCallee {
    /// The declared function or closure that this calls, where it is known.
    pub fn function(&self) -> Option<&str> {
        match self {
            Self::Function(name) | Self::Closure { function: name, .. } | Self::List { function: Some(name), .. } => Some(name),
            Self::Value(_) | Self::Text(_) | Self::List { function: None, .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum IrInst {
    /// `|x| x + n`: a pointer to a new closure. `captured` are pointers to the variables that `function` uses.
    MakeClosure {
        dst: LocalId,
        function: String,
        captured: Vec<LocalId>,
    },
    /// The same closure as a function value that can be kept: `taken` moves into it.
    KeepClosure {
        dst: LocalId,
        function: String,
        taken: Vec<LocalId>,
    },
    Const {
        dst: LocalId,
        value: IrConst,
    },
    CopyLocal {
        dst: LocalId,
        src: LocalId,
    },
    SetFlag {
        flag: LocalId,
        active: bool,
    },
    Unary {
        dst: LocalId,
        op: UnaryOp,
        val: LocalId,
        at: Span,
    },
    Binary {
        dst: LocalId,
        op: BinaryOp,
        left: LocalId,
        right: LocalId,
        at: Span,
    },
    /// Compares two values of type `ty` behind pointers, where they are.
    EqBehind {
        dst: LocalId,
        negated: bool,
        left: LocalId,
        right: LocalId,
        ty: Type,
    },
    /// Whether two pointers lead to the same place. For a part of a list and a text, also whether both have the same length.
    SamePlace {
        dst: LocalId,
        left: LocalId,
        right: LocalId,
    },
    Cast {
        dst: LocalId,
        val: LocalId,
        to: Type,
    },
    AddrOf {
        dst: LocalId,
        place: IrPlace,
        mutable: bool,
    },
    LoadPlace {
        dst: LocalId,
        place: IrPlace,
    },
    StorePlace {
        place: IrPlace,
        val: LocalId,
    },
    MakeStruct {
        dst: LocalId,
        struct_name: String,
        fields: Vec<LocalId>,
        /// Which fields these are, if there are others. Everything else in the struct is zero then.
        only: Option<Vec<usize>>,
    },
    MakeEnum {
        dst: LocalId,
        enum_name: String,
        variant_idx: usize,
        fields: Vec<LocalId>,
    },
    EnumTag {
        dst: LocalId,
        scrutinee: LocalId,
        #[allow(dead_code)]
        enum_name: String,
        is_ref: bool,
    },
    EnumField {
        dst: LocalId,
        scrutinee: LocalId,
        #[allow(dead_code)]
        enum_name: String,
        variant_idx: usize,
        field_idx: usize,
        is_ref: bool,
        borrow_field: bool,
        #[allow(dead_code)]
        borrow_mut: bool,
    },
    MakeSome {
        dst: LocalId,
        val: LocalId,
        opt_ty: Type,
    },
    MakeNone {
        dst: LocalId,
        opt_ty: Type,
    },
    IsSome {
        dst: LocalId,
        opt: LocalId,
        opt_ty: Type,
    },
    UnwrapSome {
        dst: LocalId,
        opt: LocalId,
        opt_ty: Type,
    },
    /// Borrows a pointer to the inner payload of a non-empty optional place (`&place.val` or `place`).
    UnwrapSomeRef {
        dst: LocalId,
        place: IrPlace,
        opt_ty: Type,
        mutable: bool,
    },
    TakeOptional {
        dst: LocalId,
        place: IrPlace,
        opt_ty: Type,
    },
    MakeOk {
        dst: LocalId,
        val: Option<LocalId>,
        res_ty: Type,
    },
    MakeErr {
        dst: LocalId,
        err: LocalId,
        res_ty: Type,
    },
    IsOk {
        dst: LocalId,
        res: LocalId,
        res_ty: Type,
    },
    UnwrapOk {
        dst: LocalId,
        res: LocalId,
        res_ty: Type,
    },
    UnwrapErr {
        dst: LocalId,
        res: LocalId,
        res_ty: Type,
    },
    ListNew {
        dst: LocalId,
        elem_ty: Type,
    },
    ListConst {
        dst: LocalId,
        elem_ty: Type,
        values: Vec<IrConst>,
        /// True if the list is the same table in the program at each call, see `fixed_tables`. Then nothing closes it.
        fixed: bool,
    },
    ListInit {
        dst: LocalId,
        elem_ty: Type,
        elems: Vec<LocalId>,
    },
    ListPush {
        list: IrPlace,
        auto_deref: bool,
        val: LocalId,
        elem_ty: Type,
    },
    ListPop {
        dst: LocalId,
        list: IrPlace,
        auto_deref: bool,
        elem_ty: Type,
    },
    /// `list.insert(i, item)` and the other methods in `ListOp`. Only `remove` has a `dst`.
    ListChange {
        op: ListOp,
        dst: Option<LocalId>,
        list: IrPlace,
        auto_deref: bool,
        args: Vec<LocalId>,
        elem_ty: Type,
        at: Span,
    },
    /// `xs.reserve(n)`, for a list, a `str` or a map, which is `ty`.
    Reserve {
        object: IrPlace,
        auto_deref: bool,
        ty: Type,
        more: LocalId,
        at: Span,
    },
    ListLen {
        dst: LocalId,
        list: LocalId,
        elem_ty: Type,
        is_ref: bool,
    },
    ListGet {
        dst: LocalId,
        list: LocalId,
        index: LocalId,
        elem_ty: Type,
        is_ref: bool,
    },
    /// `list.first()`, or `list.last()` if `last` is true.
    ListEnd {
        dst: LocalId,
        list: LocalId,
        last: bool,
        elem_ty: Type,
        is_ref: bool,
    },
    /// `list.sum()`, `list.min()` or `list.max()`. For an array, `list` is a pointer to it, and `array` is how many items it has.
    ListTotal {
        dst: LocalId,
        op: TotalOp,
        list: LocalId,
        array: Option<usize>,
        elem_ty: Type,
        is_ref: bool,
        at: Span,
    },
    /// `list.contains(val)`, or `list.index_of(val)` if `position` is true.
    ListContains {
        dst: LocalId,
        position: bool,
        list: LocalId,
        val: LocalId,
        elem_ty: Type,
        is_ref: bool,
        val_is_ref: bool,
    },
    ListJoin {
        dst: LocalId,
        list: LocalId,
        sep: LocalId,
        elem_ty: Type,
        is_ref: bool,
    },
    ListSwap {
        list: IrPlace,
        auto_deref: bool,
        i: LocalId,
        j: LocalId,
        elem_ty: Type,
        /// For `i` and for `j`.
        at: [Span; 2],
    },
    /// `data.read_u32_le(index)`, where `data` is a `[u8]` or `[u8; N]`.
    ReadNumber {
        dst: LocalId,
        op: NumberOp,
        data: IrPlace,
        auto_deref: bool,
        data_ty: Type,
        index: LocalId,
        bounds_elided: bool,
        at: Span,
    },
    /// `data.write_u32_le(index, val)`.
    WriteNumber {
        op: NumberOp,
        data: IrPlace,
        auto_deref: bool,
        data_ty: Type,
        index: LocalId,
        val: LocalId,
        bounds_elided: bool,
        at: Span,
    },
    ArrayInit {
        dst: LocalId,
        elem_ty: Type,
        elems: Vec<LocalId>,
    },
    ArrayConst {
        dst: LocalId,
        elem_ty: Type,
        len: usize,
        values: Vec<IrConst>,
    },
    ArrayRepeat {
        dst: LocalId,
        elem_ty: Type,
        val: LocalId,
        len: usize,
    },
    ArrayGet {
        dst: LocalId,
        arr_ptr: LocalId,
        index: LocalId,
        elem_ty: Type,
        len: usize,
    },
    ArrayContains {
        dst: LocalId,
        position: bool,
        arr_ptr: LocalId,
        val: LocalId,
        elem_ty: Type,
        len: usize,
        val_is_ref: bool,
    },
    ArraySwap {
        arr: IrPlace,
        auto_deref: bool,
        i: LocalId,
        j: LocalId,
        elem_ty: Type,
        len: usize,
        /// For `i` and for `j`.
        at: [Span; 2],
    },
    MapNew {
        dst: LocalId,
        key_ty: Type,
        val_ty: Type,
        /// How many entries the literal has. The map gets a table for all of them at once.
        entries: usize,
    },
    MapSet {
        map: IrPlace,
        auto_deref: bool,
        key: LocalId,
        val: LocalId,
        key_ty: Type,
        val_ty: Type,
    },
    /// Points `dst` at the value of `key`. If the map doesn't have the key, it gets the key and `val` first, and
    /// otherwise `val` is dropped. For `str` keys, `key` can be a `&str` too: then only a new key is copied.
    MapGetOrInsert {
        dst: LocalId,
        map: IrPlace,
        auto_deref: bool,
        key: LocalId,
        val: LocalId,
        key_ty: Type,
        val_ty: Type,
    },
    MapGet {
        dst: LocalId,
        map: LocalId,
        key: LocalId,
        key_ty: Type,
        val_ty: Type,
        is_ref: bool,
    },
    MapContains {
        dst: LocalId,
        map: LocalId,
        key: LocalId,
        key_ty: Type,
        val_ty: Type,
        is_ref: bool,
    },
    MapRemove {
        dst: LocalId,
        map: IrPlace,
        auto_deref: bool,
        key: LocalId,
        key_ty: Type,
        val_ty: Type,
    },
    MapLen {
        dst: LocalId,
        map: LocalId,
        key_ty: Type,
        val_ty: Type,
        is_ref: bool,
    },
    /// Finds the next entry of the map that `map` points at. `pos` counts the slots that are done.
    MapNext {
        found: LocalId,
        pos: LocalId,
        map: LocalId,
    },
    /// Points at the key or the value of the entry that `MapNext` found.
    MapEntry {
        dst: LocalId,
        map: LocalId,
        pos: LocalId,
        is_key: bool,
    },
    /// Reads the next character of a text, and moves `pos` to the byte after it.
    TextNext {
        found: LocalId,
        ch: LocalId,
        pos: LocalId,
        text: LocalId,
    },
    /// Streams the next line of a `&str` without allocating a `[&str]` list.
    LinesNext {
        found: LocalId,
        line: LocalId,
        pos: LocalId,
        text: LocalId,
    },
    /// Finds the next part of a `&str` between separators, without a `[&str]` list. `pos` is where it starts.
    SplitNext {
        found: LocalId,
        part: LocalId,
        pos: LocalId,
        text: LocalId,
        separator: LocalId,
    },
    /// How many parts `text.split(separator)` or `text.lines()` has, or the part `index`, without a `[&str]` list.
    /// It is for `lines` if there is no separator.
    PartOf {
        dst: LocalId,
        text: LocalId,
        separator: Option<LocalId>,
        index: Option<LocalId>,
        at: Span,
    },
    StrFromView {
        dst: LocalId,
        view: LocalId,
    },
    StrAsView {
        dst: LocalId,
        str_val: LocalId,
        is_ref: bool,
    },
    /// Reads text through a `&str` as if it was a `str`: `*x`. The result doesn't own the text.
    ViewAsStr {
        dst: LocalId,
        view: LocalId,
    },
    StrLen {
        dst: LocalId,
        s: LocalId,
        #[allow(dead_code)]
        is_owned: bool,
        is_ref: bool,
    },
    StrTrim {
        dst: LocalId,
        s: LocalId,
        is_owned: bool,
        is_ref: bool,
    },
    StrLines {
        dst: LocalId,
        s: LocalId,
        is_owned: bool,
        is_ref: bool,
    },
    /// `s.byte(index)`, which is `none` after the end.
    StrByte {
        dst: LocalId,
        s: LocalId,
        is_owned: bool,
        is_ref: bool,
        index: LocalId,
        bounds_elided: bool,
    },
    StrSlice {
        dst: LocalId,
        s: LocalId,
        is_owned: bool,
        is_ref: bool,
        start: LocalId,
        end: LocalId,
        /// The type of the last position, for a part with `..=`. Then `end` is the position after it.
        last: Option<IntType>,
        /// If true, returns `&str?` (`none` on out-of-bounds); if false, panics on out-of-bounds.
        checked_opt: bool,
        at: Span,
    },
    /// `list[start..end]` of a `&[T]`. Without an `end` it goes up to the end of the list.
    ListSlice {
        dst: LocalId,
        list: LocalId,
        start: LocalId,
        end: Option<LocalId>,
        /// The same as in `StrSlice`.
        last: Option<IntType>,
        /// If true, gives a `&[T]?` (`none` if it is out of range); if false, stops the program then.
        checked_opt: bool,
        at: Span,
    },
    ReadFile {
        dst: LocalId,
        path: LocalId,
    },
    CloneVal {
        dst: LocalId,
        src: LocalId,
        src_ty: Type,
        dst_ty: Type,
    },
    /// Asks a number or a letter what kind it is.
    Is {
        dst: LocalId,
        val: LocalId,
        pred: Pred,
    },
    FloatMathUnary {
        dst: LocalId,
        val: LocalId,
        op: FloatMathUnary,
        ty: FloatType,
    },
    FloatMathBinary {
        dst: LocalId,
        left: LocalId,
        right: LocalId,
        op: FloatMathBinary,
        ty: FloatType,
    },
    /// `val`, or the end of `low..high` that is closest to it. Panics if `low` is above `high`.
    Clamp {
        dst: LocalId,
        val: LocalId,
        low: LocalId,
        high: LocalId,
        at: Span,
    },
    IntUnary {
        dst: LocalId,
        val: LocalId,
        op: IntUnaryOp,
        ty: IntType,
    },
    IntMath {
        dst: LocalId,
        left: LocalId,
        right: LocalId,
        op: IntMathOp,
        ty: IntType,
    },
    AssertFail {
        msg: Option<LocalId>,
        at: Span,
    },
    /// The panic for a C function that gave null, but whose type says that it never does.
    NullFail {
        function: String,
        at: Span,
    },
    Call {
        dst: Option<LocalId>,
        callee: IrCallee,
        args: Vec<LocalId>,
        at: Span,
    },
    Print {
        args: Vec<(LocalId, Type)>,
    },
    /// Puts the parts of formatted text together in a new `str`.
    Format {
        dst: LocalId,
        parts: Vec<IrFormatPart>,
    },
    /// Puts the parts at the end of a text that is there already, behind the `&mut str` in `text`. One of them can be
    /// a piece of that same text.
    AddFormat {
        text: LocalId,
        parts: Vec<IrFormatPart>,
        printed: Printed,
    },
    Drop {
        local: LocalId,
        flag: Option<LocalId>,
    },
    DropPlace {
        place: IrPlace,
        ty: Type,
    },
    /// Frees what is left of a value that can have lost some of its fields.
    DropParts {
        flag: Option<LocalId>,
        parts: Vec<DropPart>,
    },
}

/// A part of a value that is freed by itself, unless one of the flags says that it was moved away.
#[derive(Debug, Clone)]
pub struct DropPart {
    pub place: IrPlace,
    pub ty: Type,
    pub unless: Vec<LocalId>,
}

#[derive(Debug, Clone)]
pub enum IrTerm {
    Jump(BlockId),
    Branch {
        cond: LocalId,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    /// Like `Branch`, with a hint that `then_bb` is the expected fast path.
    BranchLikely {
        cond: LocalId,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    SwitchTag {
        scrutinee: LocalId,
        cases: Vec<(Case, BlockId)>,
        default_bb: BlockId,
    },
    Return(Option<LocalId>),
    Unreachable,
}

/// The numbers of one `case`, with the last one. If two ranges of a switch have a number in common, the first one counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Case {
    pub first: i128,
    pub last: i128,
}

impl Case {
    fn one(number: i128) -> Self {
        Self { first: number, last: number }
    }
}

impl std::fmt::Display for Case {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.first == self.last {
            true => write!(f, "{}", self.first),
            false => write!(f, "{}..={}", self.first, self.last),
        }
    }
}

/// Lowers a validated Kraken AST and its `TypeRegistry` into backend-independent `kIR`.
/// Test blocks are excluded from normal builds.
pub fn lower(program: &Program, registry: &TypeRegistry) -> IrModule {
    lower_with_tests(program, registry, false)
}

/// The place of the operator between two values: the first text after `left` that isn't a space. In code that the checker
/// has written, as for `xs.map(f).sum()`, it is the place that the code was written for.
fn operator_between(left: &Expr, right: &Expr) -> Span {
    match left.span.is_hidden() {
        true => left.span.shown(),
        false => Span::new(left.span.end, right.span.start),
    }
}

/// Lowers a validated Kraken AST including top-level `test` blocks for `kraken test`.
pub fn lower_tests(program: &Program, registry: &TypeRegistry) -> IrModule {
    lower_with_tests(program, registry, true)
}

fn lower_with_tests(program: &Program, registry: &TypeRegistry, include_tests: bool) -> IrModule {
    // A program with generics has a second form, where every version is an ordinary declaration.
    // The functions that aren't in `expanded`, or are there without their body. The ones as they are written count last.
    let named = if registry.as_written.is_empty() { None } else { with_names(program) };
    let named = named.as_ref().unwrap_or(program);
    let written = named.items.iter().filter(|_| !registry.as_written.is_empty()).flat_map(Item::functions);
    let written: HashMap<_, _> = written.map(|f| (f.key(), f)).filter(|(key, _)| registry.as_written.contains(key)).collect();
    // Without this, a function would silently do nothing.
    assert_eq!(written.len(), registry.as_written.len(), "every function without its body is in the program");
    let changed = registry.changed.iter().map(|(key, f)| (key.clone(), f));
    let in_place: HashMap<String, &FnDecl> = changed.chain(written).collect();
    let program = registry.expanded.as_ref().unwrap_or(program);
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut consts = Vec::new();
    let mut functions = Vec::new();
    let mut tests = Vec::new();
    let mut test_idx = 0usize;

    for item in &program.items {
        match item {
            Item::Struct(s) => {
                if let Some(def) = registry.structs.get(&s.name.name).filter(|_| s.c.as_ref().is_none_or(|c| c.has_fields)) {
                    structs.push(IrStruct {
                        name: def.name.clone(),
                        fields: def
                            .fields
                            .iter()
                            .map(|(n, t, _)| (n.clone(), t.clone()))
                            .collect(),
                    });
                }
            }
            Item::Enum(e) => {
                if let Some(def) = registry.enums.get(&e.name.name) {
                    enums.push(IrEnum {
                        name: def.name.clone(),
                        variants: def
                            .variants
                            .iter()
                            .map(|v| IrVariant {
                                name: v.name.clone(),
                                fields: v
                                    .fields
                                    .iter()
                                    .map(|(n, t, _)| (n.clone(), t.clone()))
                                    .collect(),
                            })
                            .collect(),
                    });
                }
            }
            Item::Const(c) => {
                if let Some(def) = registry.consts.get(&c.name.name)
                    && def.span == c.name.span
                {
                    consts.push(IrGlobalConst {
                        name: def.name.clone(),
                        ty: def.ty.clone(),
                        value: def.value.clone(),
                    });
                }
            }
            // The code of a C function isn't here.
            Item::Fn(f) if f.is_c => continue,
            Item::Fn(_) => {}
            // The checker gets the functions and structs in it one by one.
            Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {}
            Item::Test(t) => {
                let idx = test_idx;
                test_idx += 1;
                if include_tests {
                    let synth = registry.changed.get(&TestDecl::fn_key(idx)).cloned().unwrap_or_else(|| t.as_fn(idx));
                    let mut lowerer = FnLowerer::new(registry, &synth);
                    lowerer.lower_fn(&synth);
                    functions.append(&mut lowerer.closures);
                    tests.push(IrTest {
                        name: t.name.name.clone(),
                        func: lowerer.finish(),
                    });
                }
            }
        }
        for f in item.functions().iter().filter(|f| !registry.left_out.contains(&f.key())) {
            let f = if in_place.is_empty() { f } else { in_place.get(&f.key()).copied().unwrap_or(f) };
            let mut lowerer = FnLowerer::new(registry, f);
            let shows = |owner: &str| registry.own_string(owner) == Some(&f.name.name);
            let shows = f.owner.as_deref().is_some_and(shows);
            if shows && block_reads(&f.body, SHOWN) {
                lowerer.start_text();
            }
            lowerer.lower_fn(f);
            functions.append(&mut lowerer.closures);
            functions.push(lowerer.finish());
            if shows {
                functions.extend(FnLowerer::lower_show(registry, f));
            }
        }
    }
    keep_used_shows(registry, &mut functions, &tests);
    let mut functions = with_ways_from_c(functions);
    let all = functions.iter_mut().chain(tests.iter_mut().map(|test| &mut test.func));
    all.for_each(|f| {
        hand_on(f);
        join(f, registry);
    });
    let tables = FixedTables::new(registry, &consts, &functions);
    let all = functions.iter_mut().chain(tests.iter_mut().map(|test| &mut test.func));
    all.for_each(|f| tables.keep(f));

    if RESULT_BY_ADDRESS {
        let all = functions.iter_mut().chain(tests.iter_mut().map(|test| &mut test.func));
        all.for_each(|f| write_straight(f, |name| registry.gives_in_memory(name)));
    }

    IrModule {
        structs,
        enums,
        consts,
        functions,
        tests,
        sources: Vec::new(),
        c_names: HashMap::new(),
    }
}

const FOR_C: &str = " for C";

/// Whether this is the name of a function that only C calls.
pub fn is_way_from_c(name: &str) -> bool {
    name.ends_with(FOR_C) || name.contains(&format!("{FOR_C} with "))
}

/// Puts each function that C calls instead of another one right before that one, so that the C compiler can make one out of
/// both. The same function can go to C in several places, and always has the same address.
fn with_ways_from_c(functions: Vec<IrFunction>) -> Vec<IrFunction> {
    if !functions.iter().any(IrFunction::is_called_by_c) {
        return functions;
    }
    let (same, others): (Vec<_>, Vec<_>) = functions.into_iter().partition(IrFunction::is_called_by_c);
    let mut ways: HashMap<String, IrFunction> = HashMap::new();
    for way in same {
        let Some(IrStart { way: IrWay::FromC { is_kept, frees }, .. }) = way.starts else { unreachable!() };
        let known = ways.entry(way.name.clone()).or_insert(way);
        if let Some(IrStart { way: IrWay::FromC { is_kept: also_kept, frees: also_frees }, .. }) = &mut known.starts {
            *also_kept |= is_kept;
            *also_frees |= frees;
        }
    }
    let mut all = Vec::with_capacity(ways.len() + others.len());
    for f in others {
        if let Some(mut way) = ways.remove(&format!("{}{FOR_C}", f.name)) {
            way.with_next = true;
            all.push(way);
        }
        all.push(f);
    }
    // These call whatever closure they get.
    let mut others: Vec<IrFunction> = ways.into_values().collect();
    others.sort_by(|a, b| a.name.cmp(&b.name));
    all.extend(others);
    all
}

/// The names of the parameters of a closure, or numbers for anything else.
fn param_names(function: &Expr, count: usize) -> Vec<String> {
    match &function.kind {
        ExprKind::Closure(closure) => closure.params.iter().map(|param| param.name.name.clone()).collect(),
        _ => (1..=count).map(|number| format!("parameter {number}")).collect(),
    }
}

/// The second version of a `string` that this function belongs to: itself, or the one around a closure, such as
/// `closure 1 in User.string$show`.
fn show_around(f: &IrFunction) -> Option<&str> {
    let name = f.name.strip_suffix(FOR_C).unwrap_or(&f.name);
    name.rsplit(" in ").next().filter(|name| name.ends_with(SHOW))
}

/// Keeps the second version of a `string` only if something shows a value of that type.
fn keep_used_shows(registry: &TypeRegistry, functions: &mut Vec<IrFunction>, tests: &[IrTest]) {
    let mut second: HashMap<&str, Vec<&IrFunction>> = HashMap::new();
    for f in functions.iter() {
        if let Some(name) = show_around(f) {
            second.entry(name).or_default().push(f);
        }
    }
    if second.is_empty() {
        return;
    }
    let first = functions.iter().filter(|f| show_around(f).is_none());
    let mut waiting: Vec<&IrFunction> = first.chain(tests.iter().map(|t| &t.func)).collect();
    let mut used: HashSet<String> = HashSet::new();
    while let Some(f) = waiting.pop() {
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            let IrInst::AddFormat { parts, .. } = inst else { continue };
            for owner in parts.iter().filter_map(IrFormatPart::value).flat_map(|(_, ty)| registry.shown(ty)) {
                let name = format!("{owner}.{}{SHOW}", registry.own_string(&owner).unwrap_or_default());
                if let Some(all) = second.get(name.as_str())
                    && used.insert(name)
                {
                    waiting.extend(all);
                }
            }
        }
    }
    functions.retain(|f| show_around(f).is_none_or(|name| used.contains(name)));
}

/// Verifies structural invariants of an `IrModule` (valid block targets, valid local IDs, non-empty blocks).
pub fn verify(module: &IrModule) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for f in module.functions.iter().chain(module.tests.iter().map(|t| &t.func)) {
        let num_locals = f.locals.len();
        let num_blocks = f.blocks.len();
        if num_blocks == 0 {
            errors.push(format!("fn `{}` has no basic blocks", f.name));
            continue;
        }
        for loc in &f.locals {
            if has_unknown_ty(&loc.ty) {
                errors.push(format!(
                    "fn `{}`: local %{} has unresolved type `{}`",
                    f.name, loc.id, loc.ty
                ));
            }
        }
        for bb in &f.blocks {
            let check_local = |id: LocalId, ctx: &str, errs: &mut Vec<String>| {
                if id >= num_locals {
                    errs.push(format!(
                        "fn `{}` bb{}: invalid local %{id} in {ctx} (max {})",
                        f.name, bb.id, num_locals
                    ));
                }
            };
            let check_bb = |id: BlockId, errs: &mut Vec<String>| {
                if id >= num_blocks {
                    errs.push(format!(
                        "fn `{}` bb{}: invalid target bb{id} (max {})",
                        f.name, bb.id, num_blocks
                    ));
                }
            };
            let check_place = |place: &IrPlace, ctx: &str, errs: &mut Vec<String>| {
                fn rec(p: &IrPlace, max: usize, fn_name: &str, bbid: usize, ctx: &str, errs: &mut Vec<String>) {
                    match p {
                        IrPlace::Local(id) | IrPlace::Deref(id) => {
                            if *id >= max {
                                errs.push(format!("fn `{fn_name}` bb{bbid}: invalid local %{id} in {ctx}"));
                            }
                        }
                        IrPlace::Const(_) => {}
                        IrPlace::Field { base, .. } => rec(base, max, fn_name, bbid, ctx, errs),
                        IrPlace::Index { base, index, .. } => {
                            rec(base, max, fn_name, bbid, ctx, errs);
                            if *index >= max {
                                errs.push(format!("fn `{fn_name}` bb{bbid}: invalid index %{index} in {ctx}"));
                            }
                        }
                    }
                }
                rec(place, num_locals, &f.name, bb.id, ctx, errs);
            };
            for inst in &bb.insts {
                if let IrInst::CopyLocal { dst, src } = inst
                    && let (Some(to), Some(from)) = (f.locals.get(*dst), f.locals.get(*src))
                    && !can_copy(&from.ty, &to.ty)
                {
                    errors.push(format!(
                        "fn `{}` bb{}: copy of `{}` into `{}`",
                        f.name, bb.id, from.ty, to.ty
                    ));
                }
                match inst {
                    IrInst::Const { dst, .. }
                    | IrInst::MakeNone { dst, .. }
                    | IrInst::ListNew { dst, .. }
                    | IrInst::ListConst { dst, .. }
                    | IrInst::MapNew { dst, .. } => check_local(*dst, "inst", &mut errors),
                    IrInst::ArrayConst {
                        dst, len, values, ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        if values.len() != *len {
                            errors.push(format!(
                                "fn `{}` bb{}: array_const length mismatch (expected {len}, got {})",
                                f.name,
                                bb.id,
                                values.len()
                            ));
                        }
                    }
                    IrInst::SetFlag { flag, .. } => check_local(*flag, "flag", &mut errors),
                    IrInst::CopyLocal { dst, src }
                    | IrInst::Unary { dst, val: src, .. }
                    | IrInst::Cast { dst, val: src, .. }
                    | IrInst::MakeSome { dst, val: src, .. }
                    | IrInst::IsSome { dst, opt: src, .. }
                    | IrInst::UnwrapSome { dst, opt: src, .. }
                    | IrInst::MakeErr { dst, err: src, .. }
                    | IrInst::IsOk { dst, res: src, .. }
                    | IrInst::UnwrapOk { dst, res: src, .. }
                    | IrInst::UnwrapErr { dst, res: src, .. }
                    | IrInst::EnumTag {
                        dst,
                        scrutinee: src,
                        ..
                    }
                    | IrInst::EnumField {
                        dst,
                        scrutinee: src,
                        ..
                    }
                    | IrInst::ListLen { dst, list: src, .. }
                    | IrInst::ListEnd { dst, list: src, .. }
                    | IrInst::ListTotal { dst, list: src, .. }
                    | IrInst::MapLen { dst, map: src, .. }
                    | IrInst::StrFromView { dst, view: src }
                    | IrInst::ViewAsStr { dst, view: src }
                    | IrInst::StrAsView {
                        dst, str_val: src, ..
                    }
                    | IrInst::StrLen { dst, s: src, .. }
                    | IrInst::StrTrim { dst, s: src, .. }
                    | IrInst::StrLines { dst, s: src, .. }
                    | IrInst::ReadFile { dst, path: src }
                    | IrInst::CloneVal { dst, src, .. }
                    | IrInst::Is { dst, val: src, .. }
                    | IrInst::FloatMathUnary { dst, val: src, .. }
                    | IrInst::IntUnary { dst, val: src, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*src, "src", &mut errors);
                    }
                    IrInst::FloatMathBinary {
                        dst, left, right, ..
                    }
                    | IrInst::IntMath {
                        dst, left, right, ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*left, "left", &mut errors);
                        check_local(*right, "right", &mut errors);
                    }
                    IrInst::Clamp { dst, val, low, high, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        for (id, name) in [(val, "val"), (low, "low"), (high, "high")] {
                            check_local(*id, name, &mut errors);
                        }
                    }
                    IrInst::NullFail { .. } => {}
                    IrInst::AssertFail { msg, .. } => {
                        if let Some(m) = msg {
                            check_local(*m, "msg", &mut errors);
                        }
                    }
                    IrInst::ListSlice { dst, list, start, end, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*list, "list", &mut errors);
                        check_local(*start, "start", &mut errors);
                        end.iter().for_each(|end| check_local(*end, "end", &mut errors));
                    }
                    IrInst::StrSlice {
                        dst,
                        s,
                        start,
                        end,
                        ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*s, "s", &mut errors);
                        check_local(*start, "start", &mut errors);
                        check_local(*end, "end", &mut errors);
                    }
                    IrInst::StrByte { dst, s, index, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*s, "s", &mut errors);
                        check_local(*index, "index", &mut errors);
                    }
                    IrInst::MapNext { found, pos, map } => {
                        check_local(*found, "found", &mut errors);
                        check_local(*pos, "pos", &mut errors);
                        check_local(*map, "map", &mut errors);
                    }
                    IrInst::MapEntry { dst, map, pos, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*map, "map", &mut errors);
                        check_local(*pos, "pos", &mut errors);
                    }
                    IrInst::TextNext { found, ch, pos, text } => {
                        check_local(*found, "found", &mut errors);
                        check_local(*ch, "ch", &mut errors);
                        check_local(*pos, "pos", &mut errors);
                        check_local(*text, "text", &mut errors);
                    }
                    IrInst::LinesNext { found, line, pos, text } => {
                        check_local(*found, "found", &mut errors);
                        check_local(*line, "line", &mut errors);
                        check_local(*pos, "pos", &mut errors);
                        check_local(*text, "text", &mut errors);
                    }
                    IrInst::SplitNext { found, part, pos, text, separator } => {
                        check_local(*found, "found", &mut errors);
                        check_local(*part, "part", &mut errors);
                        check_local(*pos, "pos", &mut errors);
                        check_local(*text, "text", &mut errors);
                        check_local(*separator, "separator", &mut errors);
                    }
                    IrInst::PartOf { dst, text, separator, index, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*text, "text", &mut errors);
                        separator.iter().chain(index).for_each(|id| check_local(*id, "argument", &mut errors));
                    }
                    IrInst::EqBehind { dst, left, right, .. } | IrInst::SamePlace { dst, left, right } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*left, "left", &mut errors);
                        check_local(*right, "right", &mut errors);
                    }
                    IrInst::Binary {
                        dst, left, right, ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*left, "left", &mut errors);
                        check_local(*right, "right", &mut errors);
                    }
                    IrInst::AddrOf { dst, place, .. }
                    | IrInst::LoadPlace { dst, place }
                    | IrInst::TakeOptional { dst, place, .. }
                    | IrInst::UnwrapSomeRef { dst, place, .. }
                    | IrInst::ListPop { dst, list: place, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_place(place, "place", &mut errors);
                    }
                    IrInst::StorePlace { place, val } | IrInst::ListPush { list: place, val, .. } => {
                        check_place(place, "place", &mut errors);
                        check_local(*val, "val", &mut errors);
                    }
                    IrInst::MakeStruct { dst, fields, .. }
                    | IrInst::MakeEnum { dst, fields, .. }
                    | IrInst::MakeClosure { dst, captured: fields, .. }
                    | IrInst::KeepClosure { dst, taken: fields, .. }
                    | IrInst::ListInit {
                        dst,
                        elems: fields,
                        ..
                    }
                    | IrInst::ArrayInit {
                        dst,
                        elems: fields,
                        ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        for fld in fields {
                            check_local(*fld, "field", &mut errors);
                        }
                    }
                    IrInst::ArrayRepeat { dst, val, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*val, "val", &mut errors);
                    }
                    IrInst::MakeOk { dst, val, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        if let Some(v) = val {
                            check_local(*v, "ok val", &mut errors);
                        }
                    }
                    IrInst::ListGet { dst, list, index, .. }
                    | IrInst::ArrayGet {
                        dst,
                        arr_ptr: list,
                        index,
                        ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*list, "list", &mut errors);
                        check_local(*index, "index", &mut errors);
                    }
                    IrInst::ListContains { dst, list, val, .. }
                    | IrInst::ArrayContains {
                        dst,
                        arr_ptr: list,
                        val,
                        ..
                    } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*list, "list", &mut errors);
                        check_local(*val, "val", &mut errors);
                    }
                    IrInst::ListJoin { dst, list, sep, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*list, "list", &mut errors);
                        check_local(*sep, "sep", &mut errors);
                    }
                    IrInst::ListChange { dst, list, args, .. } => {
                        check_place(list, "place", &mut errors);
                        for id in dst.iter().chain(args) {
                            check_local(*id, "list change", &mut errors);
                        }
                    }
                    IrInst::Reserve { object, more, .. } => {
                        check_place(object, "place", &mut errors);
                        check_local(*more, "more", &mut errors);
                    }
                    IrInst::ReadNumber { dst: value, data, index, .. }
                    | IrInst::WriteNumber { val: value, data, index, .. } => {
                        check_place(data, "data", &mut errors);
                        check_local(*index, "index", &mut errors);
                        check_local(*value, "value", &mut errors);
                    }
                    IrInst::ListSwap {
                        list: place, i, j, ..
                    }
                    | IrInst::ArraySwap {
                        arr: place, i, j, ..
                    } => {
                        check_place(place, "place", &mut errors);
                        check_local(*i, "i", &mut errors);
                        check_local(*j, "j", &mut errors);
                    }
                    IrInst::MapSet { map, key, val, .. } => {
                        check_place(map, "map", &mut errors);
                        check_local(*key, "key", &mut errors);
                        check_local(*val, "val", &mut errors);
                    }
                    IrInst::MapGetOrInsert { dst, map, key, val, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_place(map, "map", &mut errors);
                        check_local(*key, "key", &mut errors);
                        check_local(*val, "val", &mut errors);
                    }
                    IrInst::MapGet { dst, map, key, .. }
                    | IrInst::MapContains { dst, map, key, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_local(*map, "map", &mut errors);
                        check_local(*key, "key", &mut errors);
                    }
                    IrInst::MapRemove { dst, map, key, .. } => {
                        check_local(*dst, "dst", &mut errors);
                        check_place(map, "map", &mut errors);
                        check_local(*key, "key", &mut errors);
                    }
                    IrInst::Print { args } => {
                        for (a, _) in args {
                            check_local(*a, "print arg", &mut errors);
                        }
                    }
                    IrInst::Format { dst: text, parts } | IrInst::AddFormat { text, parts, .. } => {
                        check_local(*text, "format text", &mut errors);
                        if let IrInst::AddFormat { printed: Printed::If(prints), .. } = inst {
                            check_local(*prints, "format printed", &mut errors);
                        }
                        for part in parts {
                            if let Some((id, _)) = part.value() {
                                check_local(id, "format part", &mut errors);
                            }
                        }
                    }
                    IrInst::Drop { local, flag } => {
                        check_local(*local, "drop", &mut errors);
                        if let Some(fl) = flag {
                            check_local(*fl, "drop_flag", &mut errors);
                        }
                    }
                    IrInst::DropPlace { place, .. } => {
                        check_place(place, "drop_place", &mut errors);
                    }
                    IrInst::DropParts { flag, parts } => {
                        for part in parts {
                            check_place(&part.place, "drop_part", &mut errors);
                        }
                        for flag in flag.iter().chain(parts.iter().flat_map(|part| &part.unless)) {
                            check_local(*flag, "drop_flag", &mut errors);
                        }
                    }
                    IrInst::Call { dst, args, callee, .. } => {
                        if let IrCallee::Value(f) | IrCallee::Closure { closure: f, .. } = callee {
                            check_local(*f, "callee", &mut errors);
                        }
                        if let Some(d) = dst {
                            check_local(*d, "call dst", &mut errors);
                        }
                        for a in args {
                            check_local(*a, "call arg", &mut errors);
                        }
                    }
                }
            }
            match &bb.term {
                IrTerm::Jump(t) => check_bb(*t, &mut errors),
                IrTerm::Branch {
                    cond,
                    then_bb,
                    else_bb,
                }
                | IrTerm::BranchLikely {
                    cond,
                    then_bb,
                    else_bb,
                } => {
                    check_local(*cond, "branch cond", &mut errors);
                    check_bb(*then_bb, &mut errors);
                    check_bb(*else_bb, &mut errors);
                }
                IrTerm::SwitchTag {
                    scrutinee,
                    cases,
                    default_bb,
                } => {
                    check_local(*scrutinee, "switch scrutinee", &mut errors);
                    for (_, target) in cases {
                        check_bb(*target, &mut errors);
                    }
                    check_bb(*default_bb, &mut errors);
                }
                IrTerm::Return(Some(v)) => check_local(*v, "return", &mut errors),
                IrTerm::Return(None) | IrTerm::Unreachable => {}
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

impl IrModule {
    pub fn format_ir(&self) -> String {
        let mut out = String::new();
        for s in &self.structs {
            let fields: Vec<String> = s.fields.iter().map(|(n, t)| format!("{n}: {t}")).collect();
            writeln!(out, "struct {} {{ {} }}", s.name, fields.join(", ")).unwrap();
        }
        for e in &self.enums {
            let vars: Vec<String> = e
                .variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        v.name.clone()
                    } else {
                        let fs: Vec<String> = v.fields.iter().map(|(_, t)| t.to_string()).collect();
                        format!("{}({})", v.name, fs.join(", "))
                    }
                })
                .collect();
            writeln!(out, "enum {} {{ {} }}", e.name, vars.join(" | ")).unwrap();
        }
        for c in &self.consts {
            writeln!(out, "const {}: {} = {:?}", c.name, c.ty, c.value).unwrap();
        }
        if !self.structs.is_empty() || !self.enums.is_empty() || !self.consts.is_empty() {
            out.push('\n');
        }
        for f in &self.functions {
            let mut ps = Vec::new();
            for (id, name, ty) in &f.params {
                ps.push(format!("%{id}({name}): {ty}"));
            }
            let err = f
                .error_type
                .as_ref()
                .map(|e| format!(" fails {e}"))
                .unwrap_or_default();
            writeln!(
                out,
                "fn {}({}) -> {}{err} {{",
                f.name,
                ps.join(", "),
                f.return_type
            )
            .unwrap();
            for bb in &f.blocks {
                writeln!(out, "  bb{}:", bb.id).unwrap();
                for inst in &bb.insts {
                    writeln!(out, "    {}", fmt_inst(inst)).unwrap();
                }
                writeln!(out, "    {}", fmt_term(&bb.term)).unwrap();
            }
            writeln!(out, "}}\n").unwrap();
        }
        for t in &self.tests {
            writeln!(out, "test {:?} ({}) {{", t.name, t.func.name).unwrap();
            for bb in &t.func.blocks {
                writeln!(out, "  bb{}:", bb.id).unwrap();
                for inst in &bb.insts {
                    writeln!(out, "    {}", fmt_inst(inst)).unwrap();
                }
                writeln!(out, "    {}", fmt_term(&bb.term)).unwrap();
            }
            writeln!(out, "}}\n").unwrap();
        }
        out
    }
}

fn fmt_place(p: &IrPlace) -> String {
    match p {
        IrPlace::Local(id) => format!("%{id}"),
        IrPlace::Const(name) => format!("@{name}"),
        IrPlace::Deref(id) => format!("*%{id}"),
        IrPlace::Field {
            base, field_name, ..
        } => format!("{}.{field_name}", fmt_place(base)),
        IrPlace::Index {
            base,
            index,
            bounds_elided,
            ..
        } => {
            let tag = if *bounds_elided { "/*unchecked*/" } else { "" };
            format!("{}[%{index}{tag}]", fmt_place(base))
        }
    }
}

fn fmt_inst(inst: &IrInst) -> String {
    match inst {
        IrInst::Const { dst, value } => format!("%{dst} = const {value:?}"),
        IrInst::CopyLocal { dst, src } => format!("%{dst} = copy %{src}"),
        IrInst::SetFlag { flag, active } => format!("flag %{flag} = {active}"),
        IrInst::Unary { dst, op, val, .. } => format!("%{dst} = {}%{val}", op.as_str()),
        IrInst::SamePlace { dst, left, right } => format!("%{dst} = same_place(%{left}, %{right})"),
        IrInst::EqBehind {
            dst,
            negated,
            left,
            right,
            ..
        } => format!("%{dst} = *%{left} {} *%{right}", if *negated { "!=" } else { "==" }),
        IrInst::Binary {
            dst,
            op,
            left,
            right,
            ..
        } => format!("%{dst} = %{left} {} %{right}", op.as_str()),
        IrInst::Cast { dst, val, to } => format!("%{dst} = %{val} as {to}"),
        IrInst::AddrOf {
            dst,
            place,
            mutable,
        } => {
            let m = if *mutable { "&mut " } else { "&" };
            format!("%{dst} = {m}{}", fmt_place(place))
        }
        IrInst::LoadPlace { dst, place } => format!("%{dst} = load {}", fmt_place(place)),
        IrInst::StorePlace { place, val } => format!("store {} = %{val}", fmt_place(place)),
        IrInst::MakeStruct {
            dst,
            struct_name,
            fields,
            only,
        } => {
            let mut fs: Vec<String> = fields.iter().map(|f| format!("%{f}")).collect();
            fs.extend(only.iter().map(|only| format!("for {only:?}, zeros")));
            format!("%{dst} = struct {struct_name}({})", fs.join(", "))
        }
        IrInst::MakeEnum {
            dst,
            enum_name,
            variant_idx,
            fields,
        } => {
            let fs: Vec<String> = fields.iter().map(|f| format!("%{f}")).collect();
            format!(
                "%{dst} = enum {enum_name}#{variant_idx}({})",
                fs.join(", ")
            )
        }
        IrInst::EnumTag { dst, scrutinee, .. } => format!("%{dst} = tag %{scrutinee}"),
        IrInst::EnumField {
            dst,
            scrutinee,
            variant_idx,
            field_idx,
            ..
        } => format!("%{dst} = enum_field %{scrutinee}#{variant_idx}.{field_idx}"),
        IrInst::MakeSome { dst, val, .. } => format!("%{dst} = some %{val}"),
        IrInst::MakeNone { dst, opt_ty } => format!("%{dst} = none<{opt_ty}>"),
        IrInst::IsSome { dst, opt, .. } => format!("%{dst} = is_some %{opt}"),
        IrInst::UnwrapSome { dst, opt, .. } => format!("%{dst} = unwrap_some %{opt}"),
        IrInst::UnwrapSomeRef {
            dst,
            place,
            mutable,
            ..
        } => {
            let m = if *mutable { "&mut " } else { "&" };
            format!("%{dst} = unwrap_some_ref {m}{}", fmt_place(place))
        }
        IrInst::TakeOptional { dst, place, .. } => format!("%{dst} = take {}", fmt_place(place)),
        IrInst::MakeOk { dst, val, .. } => match val {
            Some(v) => format!("%{dst} = ok %{v}"),
            None => format!("%{dst} = ok void"),
        },
        IrInst::MakeErr { dst, err, .. } => format!("%{dst} = err %{err}"),
        IrInst::IsOk { dst, res, .. } => format!("%{dst} = is_ok %{res}"),
        IrInst::UnwrapOk { dst, res, .. } => format!("%{dst} = unwrap_ok %{res}"),
        IrInst::UnwrapErr { dst, res, .. } => format!("%{dst} = unwrap_err %{res}"),
        IrInst::ListNew { dst, elem_ty } => format!("%{dst} = list_new<{elem_ty}>()"),
        IrInst::KeepClosure { dst, function, taken } => {
            let taken: Vec<String> = taken.iter().map(|id| format!("%{id}")).collect();
            format!("%{dst} = keep closure `{function}`({})", taken.join(", "))
        }
        IrInst::MakeClosure { dst, function, captured } => {
            let captured: Vec<String> = captured.iter().map(|id| format!("%{id}")).collect();
            format!("%{dst} = closure `{function}`({})", captured.join(", "))
        }
        IrInst::ListConst {
            dst,
            elem_ty,
            values,
            fixed,
        } => {
            let kind = if *fixed { "fixed_list" } else { "list_const" };
            if values.len() <= 8 {
                let vs: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
                format!(
                    "%{dst} = {kind}<{elem_ty}; {}>([{}])",
                    values.len(),
                    vs.join(", ")
                )
            } else {
                format!("%{dst} = {kind}<{elem_ty}; {}>([...])", values.len())
            }
        }
        IrInst::ListInit {
            dst,
            elem_ty,
            elems,
        } => {
            let es: Vec<String> = elems.iter().map(|e| format!("%{e}")).collect();
            format!("%{dst} = list_init<{elem_ty}>([{}])", es.join(", "))
        }
        IrInst::ListPush { list, val, .. } => format!("list_push({}, %{val})", fmt_place(list)),
        IrInst::ListPop { dst, list, .. } => format!("%{dst} = list_pop({})", fmt_place(list)),
        IrInst::ListChange { op, dst, list, args, .. } => {
            let dst = dst.map_or(String::new(), |dst| format!("%{dst} = "));
            let args: String = args.iter().map(|a| format!(", %{a}")).collect();
            format!("{dst}list_{}({}{args})", op.name(), fmt_place(list))
        }
        IrInst::Reserve { object, more, .. } => format!("reserve({}, %{more})", fmt_place(object)),
        IrInst::ListLen { dst, list, .. } => format!("%{dst} = list_len(%{list})"),
        IrInst::ListEnd { dst, list, last, .. } => {
            let name = if *last { "last" } else { "first" };
            format!("%{dst} = list_{name}(%{list})")
        }
        IrInst::ListTotal { dst, op, list, .. } => format!("%{dst} = list_{}(%{list})", op.name()),
        IrInst::ListGet {
            dst, list, index, ..
        } => format!("%{dst} = list_get(%{list}, %{index})"),
        IrInst::ListContains { dst, position, list, val, .. } => {
            let name = if *position { "index_of" } else { "contains" };
            format!("%{dst} = list_{name}(%{list}, %{val})")
        }
        IrInst::ListJoin { dst, list, sep, .. } => {
            format!("%{dst} = list_join(%{list}, %{sep})")
        }
        IrInst::ReadNumber { dst, op, data, index, bounds_elided, .. } => {
            let tag = if *bounds_elided { "/*unchecked*/" } else { "" };
            format!("%{dst} = {}{tag}({}, %{index})", op.name(), fmt_place(data))
        }
        IrInst::WriteNumber { op, data, index, val, bounds_elided, .. } => {
            let tag = if *bounds_elided { "/*unchecked*/" } else { "" };
            format!("{}{tag}({}, %{index}, %{val})", op.name(), fmt_place(data))
        }
        IrInst::ListSwap { list, i, j, .. } => {
            format!("list_swap({}, %{i}, %{j})", fmt_place(list))
        }
        IrInst::ArrayInit {
            dst,
            elem_ty,
            elems,
        } => {
            let es: Vec<String> = elems.iter().map(|e| format!("%{e}")).collect();
            format!(
                "%{dst} = array_init<{elem_ty}; {}>([{}])",
                elems.len(),
                es.join(", ")
            )
        }
        IrInst::ArrayConst {
            dst,
            elem_ty,
            len,
            values,
        } => {
            if values.len() <= 8 {
                let vs: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
                format!("%{dst} = array_const<{elem_ty}; {len}>([{}])", vs.join(", "))
            } else {
                format!("%{dst} = array_const<{elem_ty}; {len}>([...])")
            }
        }
        IrInst::ArrayRepeat {
            dst,
            elem_ty,
            val,
            len,
        } => format!("%{dst} = array_repeat<{elem_ty}; {len}>(%{val})"),
        IrInst::ArrayGet {
            dst,
            arr_ptr,
            index,
            ..
        } => format!("%{dst} = array_get(%{arr_ptr}, %{index})"),
        IrInst::ArrayContains { dst, position, arr_ptr, val, .. } => {
            let name = if *position { "index_of" } else { "contains" };
            format!("%{dst} = array_{name}(%{arr_ptr}, %{val})")
        }
        IrInst::ArraySwap { arr, i, j, .. } => {
            format!("array_swap({}, %{i}, %{j})", fmt_place(arr))
        }
        IrInst::MapNew {
            dst,
            key_ty,
            val_ty,
            entries,
        } => format!("%{dst} = map_new<{key_ty}: {val_ty}>({entries})"),
        IrInst::MapSet { map, key, val, .. } => {
            format!("map_set({}, %{key}, %{val})", fmt_place(map))
        }
        IrInst::MapGetOrInsert { dst, map, key, val, .. } => {
            format!("%{dst} = map_get_or_insert({}, %{key}, %{val})", fmt_place(map))
        }
        IrInst::MapGet { dst, map, key, .. } => format!("%{dst} = map_get(%{map}, %{key})"),
        IrInst::MapContains { dst, map, key, .. } => {
            format!("%{dst} = map_contains(%{map}, %{key})")
        }
        IrInst::MapRemove { dst, map, key, .. } => {
            format!("%{dst} = map_remove({}, %{key})", fmt_place(map))
        }
        IrInst::MapLen { dst, map, .. } => format!("%{dst} = map_len(%{map})"),
        IrInst::MapNext { found, pos, map } => format!("%{found} = map_next(%{map}, %{pos})"),
        IrInst::MapEntry {
            dst,
            map,
            pos,
            is_key,
        } => {
            let part = if *is_key { "key" } else { "value" };
            format!("%{dst} = map_{part}(%{map}, %{pos})")
        }
        IrInst::TextNext { found, ch, pos, text } => format!("%{found}, %{ch} = text_next(%{text}, %{pos})"),
        IrInst::LinesNext { found, line, pos, text } => {
            format!("%{found}, %{line} = lines_next(%{text}, %{pos})")
        }
        IrInst::SplitNext { found, part, pos, text, separator } => {
            format!("%{found}, %{part} = split_next(%{text}, %{separator}, %{pos})")
        }
        IrInst::PartOf { dst, text, separator, index, .. } => {
            let what = index.map_or("count".to_string(), |index| format!("%{index}"));
            let separator = separator.map_or(String::new(), |separator| format!(", %{separator}"));
            format!("%{dst} = part_of(%{text}{separator})[{what}]")
        }
        IrInst::StrFromView { dst, view } => format!("%{dst} = str_from_view(%{view})"),
        IrInst::ViewAsStr { dst, view } => format!("%{dst} = view_as_str(%{view})"),
        IrInst::StrAsView { dst, str_val, .. } => format!("%{dst} = str_as_view(%{str_val})"),
        IrInst::StrLen { dst, s, .. } => format!("%{dst} = str_len(%{s})"),
        IrInst::StrTrim { dst, s, .. } => format!("%{dst} = str_trim(%{s})"),
        IrInst::StrLines { dst, s, .. } => format!("%{dst} = str_lines(%{s})"),
        IrInst::StrByte {
            dst,
            s,
            index,
            bounds_elided,
            ..
        } => {
            let tag = if *bounds_elided { "/*unchecked*/" } else { "" };
            format!("%{dst} = str_byte{tag}(%{s}, %{index})")
        }
        IrInst::StrSlice {
            dst,
            s,
            start,
            end,
            checked_opt,
            ..
        } => {
            let op = if *checked_opt {
                "str_slice_opt"
            } else {
                "str_slice"
            };
            format!("%{dst} = {op}(%{s}, %{start}, %{end})")
        }
        IrInst::ListSlice { dst, list, start, end, checked_opt, .. } => {
            let op = if *checked_opt { "list_slice_opt" } else { "list_slice" };
            let end = end.map_or("end".to_string(), |end| format!("%{end}"));
            format!("%{dst} = {op}(%{list}, %{start}, {end})")
        }
        IrInst::ReadFile { dst, path } => format!("%{dst} = read_file(%{path})"),
        IrInst::CloneVal { dst, src, .. } => format!("%{dst} = clone(%{src})"),
        IrInst::Is { dst, val, pred } => format!("%{dst} = {pred:?}(%{val})"),
        IrInst::FloatMathUnary { dst, val, op, .. } => format!("%{dst} = {op:?}(%{val})"),
        IrInst::FloatMathBinary {
            dst,
            left,
            right,
            op,
            ..
        } => format!("%{dst} = {op:?}(%{left}, %{right})"),
        IrInst::IntUnary { dst, val, op, .. } => format!("%{dst} = {op:?}(%{val})"),
        IrInst::Clamp { dst, val, low, high, .. } => format!("%{dst} = clamp(%{val}, %{low}, %{high})"),
        IrInst::IntMath {
            dst,
            left,
            right,
            op,
            ..
        } => format!("%{dst} = {op:?}(%{left}, %{right})"),
        IrInst::NullFail { function, .. } => format!("null_fail({function})"),
        IrInst::AssertFail { msg, .. } => match msg {
            Some(m) => format!("assert_fail(%{m})"),
            None => "assert_fail()".to_string(),
        },
        IrInst::Call {
            dst,
            callee,
            args,
            ..
        } => {
            let parts: Vec<String> = args.iter().map(|a| format!("%{a}")).collect();
            let callee = match callee {
                IrCallee::Function(name) => name.clone(),
                IrCallee::Value(f) => format!("%{f}"),
                IrCallee::Closure { function, closure } => format!("%{closure} `{function}`"),
                IrCallee::Text(op) => op.sig().name,
                IrCallee::List { op, function, .. } => format!("{} `{}`", op.name(), function.as_deref().unwrap_or("?")),
            };
            match dst {
                Some(d) => format!("%{d} = call {callee}({})", parts.join(", ")),
                None => format!("call {callee}({})", parts.join(", ")),
            }
        }
        IrInst::Print { args } => {
            let ps: Vec<String> = args.iter().map(|(a, _)| format!("%{a}")).collect();
            format!("print({})", ps.join(", "))
        }
        IrInst::Format { dst: text, parts } | IrInst::AddFormat { text, parts, .. } => {
            let show = |part: &IrFormatPart| match part {
                IrFormatPart::Text(text) => format!("{text:?}"),
                IrFormatPart::Value(id, _, Some(spec)) => format!("%{id}{spec}"),
                IrFormatPart::Value(id, _, None) => format!("%{id}"),
                IrFormatPart::Item(id, _) => format!("item %{id}"),
            };
            let parts: Vec<String> = parts.iter().map(show).collect();
            let sign = if matches!(inst, IrInst::Format { .. }) { "=" } else { "+=" };
            format!("%{text} {sign} format({})", parts.join(", "))
        }
        IrInst::Drop { local, flag } => match flag {
            Some(f) => format!("drop %{local} if %{f}"),
            None => format!("drop %{local}"),
        },
        IrInst::DropPlace { place, .. } => format!("drop_place {}", fmt_place(place)),
        IrInst::DropParts { flag, parts } => {
            let show = |part: &DropPart| {
                let unless: String = part.unless.iter().map(|flag| format!(" unless %{flag}")).collect();
                format!("{}{unless}", fmt_place(&part.place))
            };
            let parts: Vec<String> = parts.iter().map(show).collect();
            let flag = flag.map_or(String::new(), |flag| format!(" if %{flag}"));
            format!("drop_parts [{}]{flag}", parts.join(", "))
        }
    }
}

fn fmt_term(term: &IrTerm) -> String {
    match term {
        IrTerm::Jump(bb) => format!("jump bb{bb}"),
        IrTerm::Branch {
            cond,
            then_bb,
            else_bb,
        } => format!("branch %{cond} ? bb{then_bb} : bb{else_bb}"),
        IrTerm::BranchLikely {
            cond,
            then_bb,
            else_bb,
        } => format!("branch_likely %{cond} ? bb{then_bb} : bb{else_bb}"),
        IrTerm::SwitchTag {
            scrutinee,
            cases,
            default_bb,
        } => {
            let cs: Vec<String> = cases.iter().map(|(v, bb)| format!("{v} => bb{bb}")).collect();
            format!(
                "switch %{scrutinee} [{} | _ => bb{default_bb}]",
                cs.join(", ")
            )
        }
        IrTerm::Return(Some(v)) => format!("return %{v}"),
        IrTerm::Return(None) => "return".into(),
        IrTerm::Unreachable => "unreachable".into(),
    }
}

// =============================================================================
// AST -> kIR Lowerer
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndexPattern {
    Direct(LocalId),
    SubConst(LocalId, u128),
    AddConst(LocalId, u128),
    AddLocals(LocalId, LocalId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SafeIndexKind {
    /// `xs[i]` is safe (`0 <= i < xs.len()`), and `xs[i - k]` is safe for `0 <= k <= max_sub`.
    Direct { max_sub: u128 },
    /// `xs[i - k]` is safe for `min_sub <= k <= max_sub`.
    SubRange { min_sub: u128, max_sub: u128 },
    /// `xs[i + k]` is safe for exact constant `k`.
    AddConst(u128),
    /// `xs[base + i]` or `xs[i + base]` is safe for loop-invariant local `base`.
    AddLocal(LocalId),
    /// So many bytes from `i` on are in `xs`.
    Window { bytes: u128 },
    /// The `reach` bytes from `base + i * step` on are in `xs`.
    Scaled { base: Option<LocalId>, step: u128, reach: u128 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SafeIndexRule {
    idx_var: LocalId,
    list_local: LocalId,
    kind: SafeIndexKind,
}

/// What is before `else`: a place that keeps its value, or a value that nothing else has.
#[derive(Clone)]
enum BeforeElse {
    Place(IrPlace, Type),
    Value(LocalId),
}

/// When the new values made for `f(..)` in `f(..) else ..` close, if the part after `else` runs.
#[derive(Clone, Copy, PartialEq)]
enum Closes {
    /// Nothing in the part can point into them.
    BeforeElse,
    /// The error can point into them, and nothing after the part does.
    AfterElse,
    /// With everything else in the statement.
    Later,
}

/// A field of an enum's variant, and the variable that a `when` arm has for it.
struct BoundField {
    variant: usize,
    field: usize,
    ty: Type,
    is_borrowed: bool,
    local: LocalId,
    flag: Option<LocalId>,
}

#[derive(Debug, Clone)]
struct LowerScope {
    vars: HashMap<String, (LocalId, Option<LocalId>)>, // name -> (local_id, optional drop_flag)
    drops: Vec<(LocalId, Option<LocalId>)>,
    /// Tracks loop induction index rules proven in-bounds for bounds-check elision.
    safe_indices: Vec<SafeIndexRule>,
    /// Tracks immutable locals bound directly to `xs.len()` while `xs` cannot change length.
    len_aliases: HashMap<LocalId, (String, LocalId)>, // len_local -> (list_var_name, list_local)
    /// The variables that need no list, because a single loop goes over them. They aren't in `vars`.
    parts: HashMap<String, TextParts>,
    /// The lists that were looked up before this loop.
    rows: Vec<Row>,
}

/// The parts of a text that `split` or `lines` gives, before there is a list of them.
#[derive(Debug, Clone, Copy)]
struct TextParts {
    text: LocalId,
    /// None for `lines`.
    separator: Option<LocalId>,
    /// Whether the parts are a `&[u8]`, and not a `&str`.
    of_bytes: bool,
}

/// A loop that counts up, as in `for i in 0..n`.
struct Counted<'a> {
    binding: &'a Ident,
    /// The variable for `binding`. It has the first number already.
    idx_var: LocalId,
    start_id: LocalId,
    end_id: LocalId,
    /// Whether the loop also runs for `end_id` itself, as in `for i in 1..=n`.
    with_last: bool,
    /// The first number, if it is known.
    start: Option<u128>,
    rules: Vec<SafeIndexRule>,
    /// The second variable in `for i, x in list`.
    item: Option<ListItem<'a>>,
    /// Which letters `for c in 'a'..='z'` goes over. Its `idx_var` has their numbers.
    letters: Option<Letters>,
}

/// No letter has a number from 0xd800 to 0xdfff.
#[derive(Clone, Copy, PartialEq)]
enum Letters {
    /// All of them are on one side of that gap.
    OneSide,
    /// There can be some on both sides. The numbers after the gap are 0x800 smaller, so that they follow the ones before.
    All,
}

/// The variable of a loop that is an item of a list or an array.
struct ListItem<'a> {
    name: &'a Ident,
    list: LocalId,
    /// True if `list` is a pointer to it.
    is_ref: bool,
    is_mut_ref: bool,
    elem_ty: Type,
    /// The length of an array.
    arr_len: Option<usize>,
    /// Where the checker decided whether the item is copied.
    site: Span,
}

#[derive(Debug, Clone, Copy)]
struct LoopTargets {
    continue_bb: BlockId,
    break_bb: BlockId,
    scope_idx: usize,
    /// True once a `break` leaves this loop.
    is_left: bool,
}

/// See `lower_mut_optional`.
struct MutOptional {
    pointer: LocalId,
    /// Where the code goes on if there is a value. `pointer` is only set here.
    some_bb: BlockId,
    none_bb: BlockId,
}

struct FnLowerer<'a> {
    registry: &'a TypeRegistry,
    /// The name this function is stored under.
    key: String,
    name: String,
    params: Vec<(LocalId, String, Type)>,
    return_type: Type,
    error_type: Option<Type>,
    locals: Vec<IrLocal>,
    blocks: Vec<IrBlock>,
    cur_bb: BlockId,
    terminated: bool,
    /// How many instructions there are so far.
    emitted: usize,
    scopes: Vec<LowerScope>,
    /// What the scopes that are over had to close.
    left: Vec<(LocalId, Option<LocalId>)>,
    loops: Vec<LoopTargets>,
    /// Tracks drop flags for owned temporary locals so unconsumed temporaries are always freed
    /// at statement/branch exit or early divergence (`try` / `return` / `fail` / `break` / `continue`).
    temp_flags: HashMap<LocalId, LocalId>,
    /// Set for an `&&` or `||` that is faster with a branch: inside another one that has one, or see `counts_bytes`.
    needs_branch: bool,
    /// The block of the `let .. else` that is being lowered.
    let_else: Option<Span>,
    /// The start of a method's object, like `mk()` in `mk().leaf.get()`, once it was worked out.
    lowered: Vec<(Span, LocalId)>,
    /// The `self` of an `auto fn close(self)`. It is closed already, so only its fields are freed.
    closing_self: Option<LocalId>,
    /// The fields that were moved out of a local.
    moved_parts: MovedParts,
    /// In the second version of a type's own `string`: the text that it adds to.
    shows_to: Option<LocalId>,
    /// Whether that one is printed.
    printed: Printed,
    /// In the first version of a `string` of the library: the text that `show` adds to, and a pointer to it.
    shown: Option<(LocalId, LocalId)>,
    /// True once a text was added to that one without making it first.
    adds_directly: bool,
    /// Recorded innermost loop regions for loop-preheader data-pointer hoisting in codegen.
    loop_regions: Vec<IrLoopRegion>,
    /// Set in the body of a closure.
    closure: Option<IrClosure>,
    /// The functions of the closures in this function, and how many there are directly in it.
    closures: Vec<IrFunction>,
    closure_count: usize,
    declared_at: Option<usize>,
    task_count: usize,
    catch_count: usize,
}

impl<'a> FnLowerer<'a> {
    fn new(registry: &'a TypeRegistry, decl: &FnDecl) -> Self {
        let sig = registry.functions.get(&decl.key()).cloned().unwrap_or_else(|| FnSig {
            name: decl.name.name.clone(),
            has_self: false,
            params: Vec::new(),
            param_from: Vec::new(),
            return_type: Type::Void,
            return_from: None,
            error_type: None,
            error_from: None,
            gives_held: Vec::new(),
            is_closure: false,
            span: decl.span,
            places: SigPlaces::default(),
        });
        let mut lowerer = Self::empty(registry, decl.key(), sig.name.clone(), &sig.return_type, &sig.error_type);

        for (pname, pty, _) in &sig.params {
            let id = lowerer.new_local(pname, pty.clone());
            lowerer.params.push((id, pname.clone(), pty.clone()));
            let drop_flag = if decl.is_auto {
                lowerer.closing_self = Some(id);
                let flag = lowerer.new_local("_open", Type::Bool);
                lowerer.emit(IrInst::SetFlag { flag, active: true });
                lowerer.scopes[0].drops.push((id, Some(flag)));
                None
            } else {
                lowerer.closes_param(pname, id)
            };
            lowerer.scopes[0].vars.insert(pname.clone(), (id, drop_flag));
        }
        lowerer
    }

    /// The flag that says whether a parameter still has to be freed, if it ever has to.
    fn closes_param(&mut self, name: &str, id: LocalId) -> Option<LocalId> {
        let ty = self.locals[id].ty.clone();
        self.needs_drop(&ty).then(|| {
            let flag = self.new_local(format!("_drop_{name}"), Type::Bool);
            self.emit(IrInst::SetFlag { flag, active: true });
            self.scopes[0].drops.push((id, Some(flag)));
            flag
        })
    }

    /// A function without parameters or code.
    fn empty(registry: &'a TypeRegistry, key: String, name: String, returns: &Type, fails: &Option<Type>) -> Self {
        let mut lowerer = Self {
            registry,
            key,
            name,
            params: Vec::new(),
            return_type: returns.clone(),
            error_type: fails.clone(),
            locals: Vec::new(),
            blocks: Vec::new(),
            cur_bb: 0,
            terminated: false,
            emitted: 0,
            scopes: Vec::new(),
            left: Vec::new(),
            loops: Vec::new(),
            temp_flags: HashMap::new(),
            needs_branch: false,
            let_else: None,
            lowered: Vec::new(),
            closing_self: None,
            moved_parts: MovedParts::default(),
            shows_to: None,
            printed: Printed::No,
            shown: None,
            adds_directly: false,
            loop_regions: Vec::new(),
            closure: None,
            closures: Vec::new(),
            closure_count: 0,
            declared_at: None,
            task_count: 0,
            catch_count: 0,
        };

        let entry = lowerer.new_block();
        lowerer.cur_bb = entry;

        let root_scope = LowerScope {
            vars: HashMap::new(),
            drops: Vec::new(),
            safe_indices: Vec::new(),
            len_aliases: HashMap::new(),
            parts: HashMap::new(),
            rows: Vec::new(),
        };

        lowerer.scopes.push(root_scope);
        lowerer
    }

    /// The second version of a type's own `string`. It adds the parts of `return f"..."` to a text that is there
    /// already, so that no other text is made. The functions of the closures in it come first. Empty if that is no better
    /// than the first one.
    fn lower_show(registry: &'a TypeRegistry, decl: &FnDecl) -> Vec<IrFunction> {
        let mut me = Self::new(registry, decl);
        me.name.push_str(SHOW);
        me.return_type = Type::Void;
        let text = Type::Ref { mutable: true, inner: Box::new(Type::Str) };
        let mut param = |name: &str, ty: Type| {
            let id = me.new_local(name, ty.clone());
            me.params.push((id, name.to_string(), ty));
            id
        };
        let (to, prints) = (param("_to", text), param("_prints", Type::Bool));
        (me.shows_to, me.printed) = (Some(to), Printed::If(prints));
        me.lower_fn(decl);
        // What a `close` prints comes before the text, so that one has to be ready first.
        let closes = |local: &IrLocal| !registry.closers(&local.ty).is_empty();
        if !me.adds_directly || me.locals.iter().any(closes) {
            return Vec::new();
        }
        let mut functions = std::mem::take(&mut me.closures);
        functions.push(me.finish());
        functions
    }

    /// Makes the empty text that `show` adds to.
    fn start_text(&mut self) {
        let made = self.new_text();
        self.shown = Some((made, self.pointer_to_text(made)));
    }

    fn new_text(&mut self) -> LocalId {
        let made = self.new_local("_format", Type::Str);
        self.emit(IrInst::Format { dst: made, parts: Vec::new() });
        self.register_temp(made);
        made
    }

    fn pointer_to_text(&mut self, made: LocalId) -> LocalId {
        let pointer = self.new_local("_to", Type::Ref { mutable: true, inner: Box::new(Type::Str) });
        self.emit(IrInst::AddrOf { dst: pointer, place: IrPlace::Local(made), mutable: true });
        pointer
    }

    /// A call of `show`, `show_item` or `shown` in a `string` of the library. The checker allows them nowhere else.
    fn lower_show_call(&mut self, name: &str, args: &[CallArg]) -> Option<LocalId> {
        let to = self.shows_to.or(self.shown.map(|(_, pointer)| pointer));
        let (Some(text), Some(arg)) = (to, args.first()) else { return self.shown.map(|(made, _)| made) };
        let part = match &arg.value.kind {
            ExprKind::Literal(Literal::Str(text)) => IrFormatPart::Text(text.clone()),
            _ => {
                let value = self.lower_expr(&arg.value, None)?;
                let ty = self.locals[value].ty.clone();
                if name == SHOW_TEXT { IrFormatPart::Value(value, ty, None) } else { IrFormatPart::Item(value, ty) }
            }
        };
        self.emit(IrInst::AddFormat { text, parts: vec![part], printed: self.printed });
        None
    }

    /// Adds the text that `string` gives back to the one that it is for.
    fn lower_shown_text(&mut self, expr: &Expr, text: LocalId) {
        let span = expr.span;
        let give = |value: &Expr| Stmt { kind: StmtKind::Return(Some(value.clone())), span };
        let block = |value: &Expr| Block { stmts: vec![give(value)], span };
        // Each branch gives its own text back, so each one can add it.
        let branches = match &expr.kind {
            ExprKind::Ternary { cond, then_expr, else_expr } => Some(ExprKind::If {
                cond: cond.clone(),
                then_branch: block(then_expr),
                else_branch: Some(Box::new(ElseBranch::Block(block(else_expr)))),
            }),
            ExprKind::If { .. } | ExprKind::When { .. } | ExprKind::Block(_) => {
                let mut kind = expr.kind.clone();
                gives_back(&mut kind).then_some(kind)
            }
            _ => None,
        };
        if let Some(kind) = branches {
            self.lower_stmt(&Stmt { kind: StmtKind::Expr { expr: Expr { kind, span }, has_semi: true }, span }, &[]);
            return;
        }
        let (parts, made) = match &expr.kind {
            ExprKind::Format(parts) => (self.lower_format_parts(parts), None),
            // Everything was added already.
            ExprKind::Call { callee, .. } if matches!(&callee.kind, ExprKind::Ident(name) if name == SHOWN) => {
                (vec![], None)
            }
            _ => {
                let Some(value) = self.lower_expr_move(expr, Some(&Type::Str)) else { return };
                let value = self.coerce_if_needed(value, &Type::Str);
                (vec![IrFormatPart::Value(value, Type::Str, None)], Some(value))
            }
        };
        self.adds_directly |= made.is_none();
        if !parts.is_empty() {
            self.emit(IrInst::AddFormat { text, parts, printed: self.printed });
        }
        if let Some(made) = made.filter(|made| !self.temp_flags.contains_key(made)) {
            self.emit(IrInst::Drop { local: made, flag: None });
        }
        self.emit_cleanups_down_to(0);
        self.terminate(IrTerm::Return(None));
    }

    fn finish(mut self) -> IrFunction {
        self.close_what_stays_open();
        let type_of = |id: LocalId| self.locals[id].ty.clone();
        self.moved_parts.split_drops(self.registry, type_of, &mut self.blocks);
        let mut f = IrFunction {
            name: self.name,
            params: self.params,
            return_type: self.return_type,
            error_type: self.error_type,
            locals: self.locals,
            blocks: self.blocks,
            loop_regions: self.loop_regions,
            with_next: self.closure.is_some(),
            declared_at: self.declared_at,
            closure: self.closure,
            starts: None,
            in_registers: HashSet::new(),
        };
        reassociate_loop_carried_minmax(&mut f);
        f
    }

    fn needs_drop(&self, ty: &Type) -> bool {
        self.registry.needs_drop(ty)
    }

    fn new_local(&mut self, name: impl Into<String>, ty: Type) -> LocalId {
        let id = self.locals.len();
        self.locals.push(IrLocal {
            id,
            name: name.into(),
            ty,
        });
        id
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.blocks.len();
        self.blocks.push(IrBlock {
            id,
            insts: Vec::new(),
            term: IrTerm::Unreachable,
        });
        id
    }

    fn switch_to(&mut self, bb: BlockId) {
        self.cur_bb = bb;
        self.terminated = false;
    }

    fn emit(&mut self, inst: IrInst) {
        if !self.terminated {
            self.emitted += 1;
            self.blocks[self.cur_bb].insts.push(inst);
        }
    }

    fn terminate(&mut self, term: IrTerm) {
        if !self.terminated {
            self.blocks[self.cur_bb].term = term;
            self.terminated = true;
        }
    }

    fn lookup_var(&self, name: &str) -> Option<(LocalId, Option<LocalId>)> {
        for s in self.scopes.iter().rev() {
            if let Some(&pair) = s.vars.get(name) {
                return Some(pair);
            }
        }
        None
    }

    fn extract_index_pattern(&self, index: &Expr) -> Option<IndexPattern> {
        match &index.kind {
            ExprKind::Ident(iname) => self
                .lookup_var(iname)
                .map(|(id, _)| IndexPattern::Direct(id)),
            ExprKind::Binary {
                op: BinaryOp::Sub,
                left,
                right,
            } => {
                if let ExprKind::Ident(iname) = &left.kind
                    && let ExprKind::Literal(Literal::Int { value, .. }) = &right.kind
                {
                    self.lookup_var(iname)
                        .map(|(id, _)| IndexPattern::SubConst(id, *value))
                } else {
                    None
                }
            }
            ExprKind::Binary {
                op: BinaryOp::Add,
                left,
                right,
            } => match (&left.kind, &right.kind) {
                (ExprKind::Ident(iname), ExprKind::Literal(Literal::Int { value, .. }))
                | (ExprKind::Literal(Literal::Int { value, .. }), ExprKind::Ident(iname)) => self
                    .lookup_var(iname)
                    .map(|(id, _)| IndexPattern::AddConst(id, *value)),
                (ExprKind::Ident(a), ExprKind::Ident(b)) => {
                    let (aid, _) = self.lookup_var(a)?;
                    let (bid, _) = self.lookup_var(b)?;
                    Some(IndexPattern::AddLocals(aid, bid))
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn rule_matches(rule: SafeIndexRule, list_local: LocalId, pattern: IndexPattern) -> bool {
        if rule.list_local != list_local {
            return false;
        }
        match (rule.kind, pattern) {
            (SafeIndexKind::Direct { .. }, IndexPattern::Direct(i)) => i == rule.idx_var,
            (SafeIndexKind::Direct { max_sub }, IndexPattern::SubConst(i, k)) => {
                i == rule.idx_var && k <= max_sub
            }
            (SafeIndexKind::Direct { .. }, IndexPattern::AddConst(i, 0)) => i == rule.idx_var,
            (SafeIndexKind::SubRange { min_sub, max_sub }, IndexPattern::SubConst(i, k)) => {
                i == rule.idx_var && k >= min_sub && k <= max_sub
            }
            (SafeIndexKind::AddConst(rk), IndexPattern::AddConst(i, k)) => {
                i == rule.idx_var && k == rk
            }
            (SafeIndexKind::AddLocal(base), IndexPattern::AddLocals(a, b)) => {
                (a == rule.idx_var && b == base) || (b == rule.idx_var && a == base)
            }
            _ => false,
        }
    }

    fn is_bounds_elided(&self, list_local: LocalId, pattern: IndexPattern) -> bool {
        for s in self.scopes.iter().rev() {
            if s.safe_indices
                .iter()
                .any(|&rule| Self::rule_matches(rule, list_local, pattern))
            {
                return true;
            }
        }
        false
    }

    fn lookup_len_alias(&self, len_local: LocalId) -> Option<(String, LocalId)> {
        for s in self.scopes.iter().rev() {
            if let Some(pair) = s.len_aliases.get(&len_local) {
                return Some(pair.clone());
            }
        }
        None
    }

    fn invalidate_len_aliases_for_stmt(&mut self, stmt: &Stmt) {
        let shadowed = match &stmt.kind {
            StmtKind::Let { name, .. } => Some(name.name.as_str()),
            _ => None,
        };
        for scope in &mut self.scopes {
            scope.len_aliases.retain(|_, (lname, _)| {
                shadowed != Some(lname.as_str()) && !stmt_may_mutate_var(stmt, lname)
            });
        }
    }

    fn invalidate_len_aliases_for_expr(&mut self, expr: &Expr) {
        for scope in &mut self.scopes {
            scope
                .len_aliases
                .retain(|_, (lname, _)| !expr_may_mutate_var(expr, lname));
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(LowerScope {
            vars: HashMap::new(),
            drops: Vec::new(),
            safe_indices: Vec::new(),
            len_aliases: HashMap::new(),
            parts: HashMap::new(),
            rows: Vec::new(),
        });
    }

    fn emit_scope_cleanup(&mut self, scope_idx: usize) {
        self.emit_drops(self.scopes[scope_idx].drops.clone());
    }

    fn emit_drops(&mut self, drops: Vec<(LocalId, Option<LocalId>)>) {
        for (local, flag) in drops.into_iter().rev() {
            if self.closing_self == Some(local) {
                self.drop_fields(local, flag);
            } else {
                self.emit(IrInst::Drop { local, flag });
            }
        }
    }

    /// Frees each field of the struct in `local`, but doesn't close the struct itself.
    fn drop_fields(&mut self, local: LocalId, flag: Option<LocalId>) {
        let Type::Struct(name) = &self.locals[local].ty else {
            return;
        };
        let fields = self.registry.structs[name].fields.iter().enumerate();
        let parts = fields.filter(|(_, (_, ty, _))| self.needs_drop(ty)).map(|(i, (field, ty, _))| {
            let place = IrPlace::Field {
                base: Box::new(IrPlace::Local(local)),
                struct_name: name.clone(),
                field_name: field.clone(),
                field_idx: i,
                auto_deref_count: 0,
            };
            DropPart { place, ty: ty.clone(), unless: Vec::new() }
        });
        let parts: Vec<DropPart> = parts.collect();
        if !parts.is_empty() {
            self.emit(IrInst::DropParts { flag, parts });
        }
    }

    fn pop_scope(&mut self) {
        let idx = self.scopes.len() - 1;
        if !self.terminated {
            self.emit_scope_cleanup(idx);
        }
        self.left.extend(self.scopes.pop().unwrap().drops);
    }

    /// A function with a loop that never ends has no place where it closes its values. But a crash has to close them, and
    /// `Crashes::guards` finds them by where they are closed. So that is in a block that nothing jumps to.
    fn close_what_stays_open(&mut self) {
        let mut open = std::mem::take(&mut self.left);
        open.extend(self.scopes.drain(..).flat_map(|scope| scope.drops));
        if open.is_empty() {
            return;
        }
        let insts = self.blocks.iter().flat_map(|block| &block.insts);
        let closed: HashSet<LocalId> = insts
            .filter_map(|inst| match inst {
                IrInst::Drop { flag, .. } | IrInst::DropParts { flag, .. } => *flag,
                _ => None,
            })
            .collect();
        open.retain(|(_, flag)| flag.is_some_and(|flag| !closed.contains(&flag)));
        if !open.is_empty() {
            let nowhere = self.new_block();
            self.switch_to(nowhere);
            self.emit_drops(open);
            self.terminate(IrTerm::Unreachable);
        }
    }

    fn emit_cleanups_down_to(&mut self, stop_exclusive: usize) {
        for idx in (stop_exclusive..self.scopes.len()).rev() {
            self.emit_scope_cleanup(idx);
        }
    }

    fn fn_result_type(&self) -> Type {
        match &self.error_type {
            Some(err_ty) => Type::Fallible {
                ok: Box::new(self.return_type.clone()),
                err: Box::new(err_ty.clone()),
            },
            None => self.return_type.clone(),
        }
    }

    fn register_temp(&mut self, local: LocalId) {
        let ty = self.locals[local].ty.clone();
        if !self.needs_drop(&ty) {
            return;
        }
        let fl = self.new_local("_tdrop", Type::Bool);
        self.emit(IrInst::SetFlag {
            flag: fl,
            active: true,
        });
        self.scopes
            .last_mut()
            .unwrap()
            .drops
            .push((local, Some(fl)));
        self.temp_flags.insert(local, fl);
    }

    /// A value that is about to be kept. Most values that are copied by themselves are only bits, but a function value can
    /// be a closure that all its copies share, and that counts them. So a copy out of a variable or a field is one more.
    fn own_copy(&mut self, value: LocalId) -> LocalId {
        let ty = &self.locals[value].ty;
        if self.temp_flags.contains_key(&value) || !self.registry.counts_copies(ty) {
            return value;
        }
        // The address of a function, or `none`. There is nothing to count.
        if let Some(IrInst::Const { dst, .. } | IrInst::MakeNone { dst, .. }) = self.blocks[self.cur_bb].insts.last()
            && *dst == value
        {
            return value;
        }
        let ty = ty.clone();
        let dst = self.new_local("_shared", ty.clone());
        self.emit(IrInst::CloneVal { dst, src: value, src_ty: ty.clone(), dst_ty: ty });
        self.register_temp(dst);
        dst
    }

    fn consume_temp(&mut self, local: LocalId) {
        if let Some(&fl) = self.temp_flags.get(&local) {
            self.emit(IrInst::SetFlag {
                flag: fl,
                active: false,
            });
        }
    }

    fn drop_temp_now(&mut self, local: LocalId) {
        if let Some(&fl) = self.temp_flags.get(&local) {
            self.emit(IrInst::Drop {
                local,
                flag: Some(fl),
            });
        }
    }

    fn lower_fn(&mut self, decl: &FnDecl) {
        self.declared_at = Some(decl.name.span.start);
        self.lower_body(&decl.body);
    }

    fn lower_body(&mut self, body: &Block) {
        self.lower_block_stmts(body, None, false);
        if !self.terminated {
            self.emit_cleanups_down_to(0);
            if self.error_type.is_some() && self.return_type == Type::Void {
                let res_ty = self.fn_result_type();
                let ok = self.new_local("_ok_void", res_ty.clone());
                self.emit(IrInst::MakeOk {
                    dst: ok,
                    val: None,
                    res_ty,
                });
                self.terminate(IrTerm::Return(Some(ok)));
            } else {
                self.terminate(IrTerm::Return(None));
            }
        }
    }

    fn lower_stmts(&mut self, stmts: &[Stmt]) {
        for (i, stmt) in stmts.iter().enumerate() {
            if self.terminated {
                break;
            }
            self.lower_stmt(stmt, &stmts[i + 1..]);
        }
    }

    fn lower_block_stmts(
        &mut self,
        block: &Block,
        expected_tail: Option<&Type>,
        expect_value: bool,
    ) -> Option<LocalId> {
        self.push_scope();
        let mut tail_val = None;
        let len = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            if self.terminated {
                break;
            }
            if expect_value
                && i + 1 == len
                && let StmtKind::Expr {
                    expr,
                    has_semi: false,
                } = &stmt.kind
            {
                self.invalidate_len_aliases_for_expr(expr);
                let v = self.lower_expr_move(expr, expected_tail);
                if let Some(id) = v {
                    // Transfer ownership out of this block before popping its scope.
                    self.consume_temp(id);
                }
                tail_val = v;
                continue;
            }
            self.lower_stmt(stmt, &block.stmts[i + 1..]);
        }
        self.pop_scope();
        tail_val
    }

    /// Moves `value` into a new variable, which isn't in a scope yet.
    fn keep_value(&mut self, name: &Ident, ty: Type, value: LocalId) -> LocalId {
        let value = self.coerce_if_needed(value, &ty);
        self.consume_temp(value);
        let is_struct = matches!(ty, Type::Struct(_));
        let variable = self.new_local(&name.name, ty);
        match self.blocks[self.cur_bb].insts.last_mut() {
            // C can write a struct right into the variable.
            Some(IrInst::Call { dst: Some(dst), callee: IrCallee::Function(function), .. })
                if is_struct && *dst == value && self.registry.calls_itself(function) =>
            {
                *dst = variable;
            }
            _ => self.emit(IrInst::CopyLocal { dst: variable, src: value }),
        }
        variable
    }

    /// Ends the scope of `let name = text.split(..)`. The variable stands for `parts`, and `value` is a copy of the
    /// separator or nothing.
    fn keep_parts(&mut self, name: &Ident, value: LocalId, mut parts: TextParts) {
        if self.locals[value].ty == Type::Str {
            // No name in a program can have spaces in it.
            let own = Ident { name: format!("separator of {}", name.name), span: name.span };
            let separator = self.keep_value(&own, Type::Str, value);
            self.pop_scope();
            self.add_variable(&own, separator);
            parts.separator = Some(self.lower_text_view_from_val(separator));
        } else {
            self.pop_scope();
        }
        self.scopes.last_mut().unwrap().parts.insert(name.name.clone(), parts);
    }

    /// Adds a variable to the current scope, so it is dropped at the end of it.
    fn add_variable(&mut self, name: &Ident, variable: LocalId) {
        let ty = self.locals[variable].ty.clone();
        let drop_flag = self.needs_drop(&ty).then(|| {
            let flag = self.new_local(format!("_drop_{}", name.name), Type::Bool);
            self.emit(IrInst::SetFlag { flag, active: true });
            flag
        });
        let scope = self.scopes.last_mut().unwrap();
        scope.drops.extend(drop_flag.map(|flag| (variable, Some(flag))));
        scope.vars.insert(name.name.clone(), (variable, drop_flag));
    }

    /// `rest` is what comes after it in the same block.
    fn lower_stmt(&mut self, stmt: &Stmt, rest: &[Stmt]) {
        self.invalidate_len_aliases_for_stmt(stmt);
        self.needs_branch = self.counts_bytes_later(stmt, rest);
        match &stmt.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                let mut dummy_diag = Vec::new();
                let annotated = ty.as_ref().map(|t| resolve_type_for_ir(self.registry, t, &mut dummy_diag));
                let len_source = if !*mutable
                    && (annotated.is_none() || annotated == Some(Type::Int(IntType::Usize)))
                    && let ExprKind::Call { callee, args } = &value.kind
                    && args.is_empty()
                    && let ExprKind::Field { object, field } = &callee.kind
                    && field.name == "len"
                    && let ExprKind::Ident(lname) = &object.kind
                {
                    self.lookup_var(lname).and_then(|(id, _)| {
                        let is_seq = matches!(
                            self.locals[id].ty.behind_pointers(),
                            Type::List(_) | Type::Array(_, _) | Type::Str | Type::StrView
                        );
                        is_seq.then(|| (lname.clone(), id))
                    })
                } else {
                    None
                };

                self.push_scope();
                let around = std::mem::replace(&mut self.let_else, value.let_else_block().map(|block| block.span));
                let lowered = self.lower_expr_move(value, annotated.as_ref());
                self.let_else = around;
                let Some(val_id) = lowered else {
                    self.pop_scope();
                    return;
                };
                if !*mutable
                    && ty.is_none()
                    && makes_parts(value)
                    && is_only_for_one_loop(&name.name, rest)
                    && let Some(parts) = self.take_back_parts(val_id, true)
                {
                    self.keep_parts(name, val_id, parts);
                    return;
                }

                let final_ty = annotated.unwrap_or_else(|| self.locals[val_id].ty.clone());
                let var_local = self.keep_value(name, final_ty, val_id);
                self.pop_scope();
                self.add_variable(name, var_local);
                if let Some(src) = len_source {
                    self.scopes.last_mut().unwrap().len_aliases.insert(var_local, src);
                }
            }

            StmtKind::Assign { target, op, value } => {
                self.push_scope();
                // An item has its own code, because `m[k] = v` can add a new item to a map.
                let item = match &target.kind {
                    ExprKind::Index { object, index } if *op == AssignOp::Assign => Some((object, index)),
                    _ => None,
                };
                let found = if let Some((object, index)) = item {
                    let Some((base, base_ty, _)) = self.lower_list_place(object) else {
                        self.pop_scope();
                        return;
                    };
                    if let Type::Map(k_ty, v_ty) = base_ty.behind_pointers().clone() {
                        let (map_place, map_ty) = self.place_behind_pointers(base, base_ty);
                        let (_, deref) = unwrap_ref_type(&map_ty);
                        let Some(k_id) = self.lower_expr_move(index, Some(&k_ty)) else {
                            self.pop_scope();
                            return;
                        };
                        let k_coerced = self.coerce_if_needed(k_id, &k_ty);
                        let Some(v_id) = self.lower_expr_move(value, Some(&v_ty)) else {
                            self.pop_scope();
                            return;
                        };
                        let v_coerced = self.coerce_if_needed(v_id, &v_ty);
                        self.emit(IrInst::MapSet {
                            map: map_place,
                            auto_deref: deref,
                            key: k_coerced,
                            val: v_coerced,
                            key_ty: *k_ty,
                            val_ty: *v_ty,
                        });
                        self.consume_temp(k_coerced);
                        self.consume_temp(v_coerced);
                        self.pop_scope();
                        return;
                    }
                    // The object isn't lowered again, so a call in it runs once.
                    self.lower_item_place(base, base_ty, index)
                } else {
                    self.lower_place_with_ty(target)
                };
                let Some((place, target_ty, _)) = found else {
                    self.pop_scope();
                    return;
                };

                if *op == AssignOp::Assign {
                    let Some(val_id) = self.lower_expr_move(value, Some(&target_ty)) else {
                        self.pop_scope();
                        return;
                    };
                    let coerced = self.coerce_if_needed(val_id, &target_ty);

                    // The value is given away after the store. If its index is wrong, the value is still here
                    // to be closed.
                    //
                    // Drop old owned value before overwriting a direct variable, then reactivate flag.
                    if let IrPlace::Local(lid) = place
                        && let ExprKind::Ident(vname) = &target.kind
                        && let Some((_, Some(flag))) = self.lookup_var(vname)
                    {
                        self.emit(IrInst::Drop {
                            local: lid,
                            flag: Some(flag),
                        });
                        self.emit(IrInst::StorePlace {
                            place,
                            val: coerced,
                        });
                        self.consume_temp(coerced);
                        self.emit(IrInst::SetFlag { flag, active: true });
                        self.pop_scope();
                        return;
                    }

                    if self.needs_drop(&target_ty) {
                        // Compute indexed slots (map/list/array) once before dropping and storing.
                        let place = if place.through_index() {
                            let slot =
                                self.new_local("_slot", Type::make_ref(true, target_ty.clone()));
                            self.emit(IrInst::AddrOf {
                                dst: slot,
                                place,
                                mutable: true,
                            });
                            IrPlace::Deref(slot)
                        } else {
                            place
                        };
                        self.emit(IrInst::DropPlace {
                            place: place.clone(),
                            ty: target_ty.clone(),
                        });
                        self.emit(IrInst::StorePlace {
                            place,
                            val: coerced,
                        });
                        self.consume_temp(coerced);
                        self.pop_scope();
                        return;
                    }
                    self.emit(IrInst::StorePlace {
                        place,
                        val: coerced,
                    });
                } else {
                    let place = if place.through_index() {
                        let slot =
                            self.new_local("_slot", Type::make_ref(true, target_ty.clone()));
                        self.emit(IrInst::AddrOf {
                            dst: slot,
                            place,
                            mutable: true,
                        });
                        IrPlace::Deref(slot)
                    } else {
                        place
                    };
                    let cur = self.new_local("_cur", target_ty.clone());
                    self.emit(IrInst::LoadPlace {
                        dst: cur,
                        place: place.clone(),
                    });
                    let Some(rhs) = self.lower_expr(value, Some(&target_ty)) else {
                        self.pop_scope();
                        return;
                    };
                    let bin_op = match op {
                        AssignOp::AddAssign => BinaryOp::Add,
                        AssignOp::SubAssign => BinaryOp::Sub,
                        AssignOp::MulAssign => BinaryOp::Mul,
                        AssignOp::DivAssign => BinaryOp::Div,
                        AssignOp::RemAssign => BinaryOp::Rem,
                        AssignOp::BitAndAssign => BinaryOp::BitAnd,
                        AssignOp::BitOrAssign => BinaryOp::BitOr,
                        AssignOp::BitXorAssign => BinaryOp::BitXor,
                        AssignOp::ShlAssign => BinaryOp::Shl,
                        AssignOp::ShrAssign => BinaryOp::Shr,
                        AssignOp::Assign => unreachable!(),
                    };
                    let res = self.new_local("_cmpd", target_ty);
                    self.emit(IrInst::Binary {
                        dst: res,
                        op: bin_op,
                        left: cur,
                        right: rhs,
                        at: operator_between(target, value),
                    });
                    self.emit(IrInst::StorePlace { place, val: res });
                }
                self.pop_scope();
            }

            StmtKind::Return(Some(expr)) if self.shows_to.is_some() => {
                self.shows_to.into_iter().for_each(|to| self.lower_shown_text(expr, to));
            }

            StmtKind::Return(expr_opt) => {
                let ret_val = if let Some(expr) = expr_opt {
                    let expected = self.return_type.clone();
                    let Some(v) = self.lower_expr_move(expr, Some(&expected)) else {
                        return;
                    };
                    let coerced = self.coerce_if_needed(v, &expected);
                    self.consume_temp(coerced);
                    if self.error_type.is_some() {
                        let res_ty = self.fn_result_type();
                        let wrapped = self.new_local("_ret_ok", res_ty.clone());
                        self.emit(IrInst::MakeOk {
                            dst: wrapped,
                            val: Some(coerced),
                            res_ty,
                        });
                        Some(wrapped)
                    } else {
                        Some(coerced)
                    }
                } else if self.error_type.is_some() {
                    let res_ty = self.fn_result_type();
                    let wrapped = self.new_local("_ret_ok", res_ty.clone());
                    self.emit(IrInst::MakeOk {
                        dst: wrapped,
                        val: None,
                        res_ty,
                    });
                    Some(wrapped)
                } else {
                    None
                };
                self.emit_cleanups_down_to(0);
                self.terminate(IrTerm::Return(ret_val));
            }

            StmtKind::Fail(expr) => {
                let err_ty = self.error_type.clone().unwrap_or(Type::Error);
                let Some(e_id) = self.lower_expr_move(expr, Some(&err_ty)) else {
                    return;
                };
                let coerced = self.coerce_if_needed(e_id, &err_ty);
                self.consume_temp(coerced);
                let res_ty = self.fn_result_type();
                let wrapped = self.new_local("_ret_err", res_ty.clone());
                self.emit(IrInst::MakeErr {
                    dst: wrapped,
                    err: coerced,
                    res_ty,
                });
                self.emit_cleanups_down_to(0);
                self.terminate(IrTerm::Return(Some(wrapped)));
            }

            StmtKind::Break => {
                if let Some(lt) = self.loops.last().copied() {
                    self.emit_cleanups_down_to(lt.scope_idx);
                    self.terminate(IrTerm::Jump(lt.break_bb));
                    self.loops.last_mut().unwrap().is_left = true;
                }
            }

            StmtKind::Continue => {
                if let Some(lt) = self.loops.last().copied() {
                    self.emit_cleanups_down_to(lt.scope_idx);
                    self.terminate(IrTerm::Jump(lt.continue_bb));
                }
            }

            StmtKind::While { cond, body } => {
                if !self.lower_window_loop(cond, body) {
                    self.lower_plain_while(cond, body, None);
                }
            }

            StmtKind::For {
                binding,
                value,
                iter,
                body,
            } => self.lower_for_stmt(binding, value.as_ref(), iter, body),

            StmtKind::Expr { expr, .. } => {
                self.push_scope();
                let _ = self.lower_expr_with_mode(expr, None, false);
                self.pop_scope();
            }
        }
    }

    /// A `while` with a check for everything in it. Afterwards the program goes on at `exit`, or at a new block.
    fn lower_plain_while(&mut self, cond: &Expr, body: &Block, exit: Option<BlockId>) {
        let cond_bb = self.new_block();
        let body_bb = self.new_block();
        let exit_bb = exit.unwrap_or_else(|| self.new_block());

        self.terminate(IrTerm::Jump(cond_bb));

        self.switch_to(cond_bb);
        self.push_scope();
        let Some(c) = self.lower_expr(cond, Some(&Type::Bool)) else {
            self.pop_scope();
            self.switch_to(exit_bb);
            return;
        };
        self.pop_scope();
        let is_endless = cond.is_true();
        self.terminate(if is_endless {
            IrTerm::Jump(body_bb)
        } else {
            IrTerm::Branch {
                cond: c,
                then_bb: body_bb,
                else_bb: exit_bb,
            }
        });

        self.switch_to(body_bb);
        let scope_idx = self.scopes.len();
        self.loops.push(LoopTargets {
            continue_bb: cond_bb,
            break_bb: exit_bb,
            scope_idx,
            is_left: false,
        });
        self.lower_block_stmts(body, None, false);
        let is_left = self.loops.pop().is_some_and(|l| l.is_left);
        if !self.terminated {
            self.terminate(IrTerm::Jump(cond_bb));
        }

        self.switch_to(exit_bb);
        if is_endless && !is_left {
            self.terminate(IrTerm::Unreachable);
        }
    }

    fn lower_for_stmt(&mut self, binding: &Ident, value: Option<&Ident>, iter: &Expr, body: &Block) {
        self.push_scope();

        // Case 1: Integer range `for i in start..end` (with static bounds-check elision,
        // offset elision `i - k`, and innermost-loop bounds-check versioning).
        if let ExprKind::Range { start, end, with_last } = &iter.kind {
            let mut with_last = *with_last;
            let (Some(start), Some(end)) = (start, end) else {
                unreachable!("only an index can leave out an end of its range");
            };
            let start_const_nonneg: Option<u128> = match &start.kind {
                ExprKind::Literal(Literal::Int { value, .. }) => Some(*value),
                _ => None,
            };

            // Also for `-3..n`.
            let (start_id, end_id) = if is_untyped_num(start) {
                let Some(e_id) = self.lower_expr(end, None) else {
                    self.pop_scope();
                    return;
                };
                let ety = self.locals[e_id].ty.clone();
                let Some(s_id) = self.lower_expr(start, Some(&ety)) else {
                    self.pop_scope();
                    return;
                };
                (s_id, e_id)
            } else {
                let Some(s_id) = self.lower_expr(start, None) else {
                    self.pop_scope();
                    return;
                };
                let sty = self.locals[s_id].ty.clone();
                let Some(e_id) = self.lower_expr(end, Some(&sty)) else {
                    self.pop_scope();
                    return;
                };
                (s_id, e_id)
            };

            let is_letter = self.locals[start_id].ty == Type::Char;
            let mut end_id = end_id;
            if with_last && let Some(next) = self.after_known(end, &self.locals[end_id].ty.clone(), start) {
                end_id = next;
                with_last = false;
            }
            let start_id = if is_letter { self.number_of_letter(start_id, !with_last) } else { start_id };
            let end_id = if is_letter { self.number_of_letter(end_id, !with_last) } else { end_id };
            let letters = is_letter.then_some(if with_last { Letters::All } else { Letters::OneSide });

            let idx_ty = self.locals[start_id].ty.clone();
            let int_t = match idx_ty {
                Type::Int(it) => it,
                _ => IntType::I64,
            };
            let idx_var = self.new_local(&binding.name, idx_ty.clone());
            self.emit(IrInst::CopyLocal {
                dst: idx_var,
                src: start_id,
            });

            let binding_shadowed = block_shadows_var(body, &binding.name);
            let mut static_rules: Vec<SafeIndexRule> = Vec::new();
            if let Some(s_val) = start_const_nonneg
                && !binding_shadowed
            {
                // `1..=xs.len()` is the same loop as `1..xs.len() + 1`.
                let after_len = if with_last { self.resolve_len_expr(end) } else { self.resolve_len_plus_one_expr(end) };
                if !with_last
                    && let Some((lname, id)) = self.resolve_len_expr(end)
                    && !block_shadows_var(body, &lname)
                {
                    let is_fixed_arr =
                        matches!(self.locals[id].ty.behind_pointers(), Type::Array(_, _));
                    if is_fixed_arr || !block_may_mutate_var(body, &lname) {
                        static_rules.push(SafeIndexRule {
                            idx_var,
                            list_local: id,
                            kind: SafeIndexKind::Direct { max_sub: s_val },
                        });
                    }
                } else if s_val >= 1
                    && int_t == IntType::Usize
                    && let Some((lname, id)) = after_len
                    && !block_shadows_var(body, &lname)
                {
                    let is_fixed_arr =
                        matches!(self.locals[id].ty.behind_pointers(), Type::Array(_, _));
                    if is_fixed_arr || !block_may_mutate_var(body, &lname) {
                        static_rules.push(SafeIndexRule {
                            idx_var,
                            list_local: id,
                            kind: SafeIndexKind::SubRange {
                                min_sub: 1,
                                max_sub: s_val,
                            },
                        });
                    }
                }
            }

            let start = start_const_nonneg;
            let rules = static_rules;
            let counted = Counted { binding, idx_var, start_id, end_id, with_last, start, rules, item: None, letters };
            self.lower_counted_loop(counted, body);
            self.pop_scope();
            return;
        }

        let names: Vec<&Ident> = std::iter::once(binding).chain(value).collect();
        if let Some(parts) = self.parts_in_variable(iter) {
            self.lower_parts_loop(&names, parts, body);
            self.pop_scope();
            return;
        }

        // Case 2: Iterating over a list `[T]`, fixed array `[T; N]`, map, text, or pointer to one.
        // Borrow place-rooted owned containers directly via `AddrOf` so we never shallow-copy
        // or drop a borrowed container.
        let (iter_id, iter_ty) = if is_place_expr(iter)
            && let Some((place, place_ty, _)) = self.lower_place_with_ty(iter)
        {
            if matches!(place_ty, Type::List(_) | Type::Array(..) | Type::Map(..) | Type::Str) {
                let ptr_ty = Type::Ref {
                    mutable: false,
                    inner: Box::new(place_ty),
                };
                let ptr = self.new_local("_iter_ref", ptr_ty.clone());
                self.emit(IrInst::AddrOf {
                    dst: ptr,
                    place,
                    mutable: false,
                });
                (ptr, ptr_ty)
            } else {
                let loaded = self.new_local("_iter_val", place_ty.clone());
                self.emit(IrInst::LoadPlace { dst: loaded, place });
                (loaded, place_ty)
            }
        } else {
            // `&text.split(",")` is the same loop as `text.split(",")`.
            let behind = Some(behind_borrow(iter)).filter(|behind| makes_parts(behind));
            let Some(mut id) = self.lower_expr(behind.unwrap_or(iter), None) else {
                self.pop_scope();
                return;
            };
            if let Some(parts) = self.take_back_parts(id, true) {
                self.lower_parts_loop(&names, parts, body);
                self.pop_scope();
                return;
            }
            if behind.is_some_and(|behind| behind.span != iter.span) {
                id = self.pointer_to_local(id);
            }
            let ty = self.locals[id].ty.clone();
            (id, ty)
        };

        let inside = match &iter_ty {
            Type::Ref { inner, .. } => &**inner,
            ty => ty,
        };
        if matches!(inside, Type::Map(..) | Type::Str | Type::StrView) {
            match inside {
                Type::Map(..) => self.lower_map_loop(&names, iter_id, &iter_ty, body),
                _ => self.lower_text_loop(binding, iter_id, body),
            }
            self.pop_scope();
            return;
        }

        let (is_ref, is_mut_ref, elem_ty, arr_len) = match &iter_ty {
            Type::Ref { mutable, inner } => match inner.as_ref() {
                Type::List(el) => (true, *mutable, (**el).clone(), None),
                Type::Array(el, n) => (true, *mutable, (**el).clone(), Some(*n)),
                _ => {
                    self.pop_scope();
                    return;
                }
            },
            Type::List(el) => (false, false, (**el).clone(), None),
            Type::Array(el, n) => (false, false, (**el).clone(), Some(*n)),
            _ => {
                self.pop_scope();
                return;
            }
        };

        let len_local = self.new_local("_len", Type::Int(IntType::Usize));
        if let Some(n) = arr_len {
            self.emit(IrInst::Const {
                dst: len_local,
                value: IrConst::Int(n as u128, false, IntType::Usize),
            });
        } else {
            self.emit(IrInst::ListLen {
                dst: len_local,
                list: iter_id,
                elem_ty: elem_ty.clone(),
                is_ref,
            });
        }

        let mut item = ListItem { name: binding, list: iter_id, is_ref, is_mut_ref, elem_ty, arr_len, site: iter.span };
        if let Some(value) = value {
            item.name = value;
            let start_id = self.zero("_start");
            let idx_var = self.new_local(&binding.name, Type::Int(IntType::Usize));
            self.emit(IrInst::CopyLocal { dst: idx_var, src: start_id });
            let rules = self.rule_for_whole_list(iter, &names, idx_var, body);
            let counted =
                Counted { binding, idx_var, start_id, end_id: len_local, with_last: false, start: Some(0), rules, item: Some(item), letters: None };
            self.lower_counted_loop(counted, body);
            self.pop_scope();
            return;
        }

        let idx_local = self.new_local("_idx", Type::Int(IntType::Usize));
        self.emit(IrInst::Const {
            dst: idx_local,
            value: IrConst::Int(0, false, IntType::Usize),
        });

        let exit_bb = self.new_block();
        let preheader_bb = if arr_len.is_none() && !block_has_loops(body) {
            Some(self.new_block())
        } else {
            None
        };
        if let Some(ph) = preheader_bb {
            self.terminate(IrTerm::Jump(ph));
            self.switch_to(ph);
        }

        let loop_blocks_start = self.blocks.len();
        let cond_bb = self.new_block();
        let body_bb = self.new_block();
        let step_bb = self.new_block();

        self.terminate(IrTerm::Jump(cond_bb));

        self.switch_to(cond_bb);
        let cmp = self.new_local("_cmp", Type::Bool);
        self.emit(IrInst::Binary {
            dst: cmp,
            op: BinaryOp::Lt,
            left: idx_local,
            right: len_local,            at: Span::default(),
        });
        self.terminate(IrTerm::Branch {
            cond: cmp,
            then_bb: body_bb,
            else_bb: exit_bb,
        });

        self.switch_to(body_bb);
        let scope_idx = self.scopes.len();
        self.push_scope();

        self.bind_item(&item, idx_local);

        self.loops.push(LoopTargets {
            continue_bb: step_bb,
            break_bb: exit_bb,
            scope_idx,
            is_left: false,
        });
        self.lower_stmts(&body.stmts);
        self.loops.pop();
        self.pop_scope();
        if !self.terminated {
            self.terminate(IrTerm::Jump(step_bb));
        }

        self.switch_to(step_bb);
        let one = self.new_local("_one", Type::Int(IntType::Usize));
        self.emit(IrInst::Const {
            dst: one,
            value: IrConst::Int(1, false, IntType::Usize),
        });
        let next = self.new_local("_next", Type::Int(IntType::Usize));
        self.emit(IrInst::Binary {
            dst: next,
            op: BinaryOp::Add,
            left: idx_local,
            right: one,            at: Span::default(),
        });
        self.emit(IrInst::CopyLocal {
            dst: idx_local,
            src: next,
        });
        self.terminate(IrTerm::Jump(cond_bb));
        let loop_blocks_end = self.blocks.len();
        if let Some(ph) = preheader_bb {
            self.loop_regions.push(IrLoopRegion {
                preheader: ph,
                body_blocks: (loop_blocks_start..loop_blocks_end).collect(),
                body_entry: body_bb,
                step_bb,
                exit_bb,
                idx_local,
            });
        }

        self.switch_to(exit_bb);
        self.pop_scope();
    }

    /// Makes the variable for the item at the place `idx`, which is always inside of the list.
    fn bind_item(&mut self, item: &ListItem, idx: LocalId) {
        let item_is_copy = !item.is_mut_ref && self.registry.copies_item(&item.elem_ty, item.site);
        let container_ty = match item.arr_len {
            Some(n) => Type::Array(Box::new(item.elem_ty.clone()), n),
            None => Type::List(Box::new(item.elem_ty.clone())),
        };
        let elem_place = IrPlace::Index {
            base: Box::new(IrPlace::Local(item.list)),
            index: idx,
            elem_ty: item.elem_ty.clone(),
            container_ty,
            auto_deref_count: usize::from(item.is_ref),
            bounds_elided: item.arr_len != Some(0),
            at: Span::default(),
        };
        let bind_ty = if item_is_copy {
            item.elem_ty.clone()
        } else {
            Type::make_ref(item.is_mut_ref, item.elem_ty.clone())
        };
        let bind_local = self.new_local(&item.name.name, bind_ty.clone());
        if item_is_copy {
            self.emit(IrInst::LoadPlace {
                dst: bind_local,
                place: elem_place,
            });
        } else if bind_ty == Type::StrView && item.elem_ty == Type::Str {
            let tmp_ptr = self.new_local(
                "_str_ptr",
                Type::Ref {
                    mutable: false,
                    inner: Box::new(Type::Str),
                },
            );
            self.emit(IrInst::AddrOf {
                dst: tmp_ptr,
                place: elem_place,
                mutable: false,
            });
            self.emit(IrInst::StrAsView {
                dst: bind_local,
                str_val: tmp_ptr,
                is_ref: true,
            });
        } else {
            self.emit(IrInst::AddrOf {
                dst: bind_local,
                place: elem_place,
                mutable: item.is_mut_ref,
            });
        }
        self.name_local(item.name, bind_local);
    }

    /// `list[i]` needs no check in `for i, x in list`: the list stays the same until the loop ends.
    fn rule_for_whole_list(&self, iter: &Expr, names: &[&Ident], idx_var: LocalId, body: &Block) -> Vec<SafeIndexRule> {
        let ExprKind::Ident(name) = &behind_borrow(iter).kind else { return Vec::new() };
        let Some((list, _)) = self.lookup_var(name) else { return Vec::new() };
        // A variable with a pointer to the list can get another list.
        let is_same = match &self.locals[list].ty {
            Type::List(_) | Type::Array(..) => true,
            ty => match ty.behind_pointers() {
                Type::Array(..) => true,
                Type::List(_) => !block_may_mutate_var(body, name),
                _ => false,
            },
        };
        let is_hidden = names.iter().any(|other| other.name == *name) || block_shadows_var(body, name);
        if !is_same || is_hidden || block_shadows_var(body, &names[0].name) {
            return Vec::new();
        }
        vec![SafeIndexRule { idx_var, list_local: list, kind: SafeIndexKind::Direct { max_sub: 0 } }]
    }

    /// The number after the end of `start..=end`, if the end is known and isn't the largest one of its type. Then the loop
    /// is the same as `start..end + 1`. A range of letters can't go over the gap between them.
    fn after_known(&mut self, end: &Expr, ty: &Type, start: &Expr) -> Option<LocalId> {
        let order = self.known_order(end, ty)?;
        if order == arm_numbers::all_of(ty)?.1 {
            return None;
        }
        let value = if *ty == Type::Char {
            if order >= NO_LETTERS.0 && self.known_order(start, ty).is_none_or(|start| start < NO_LETTERS.0) {
                return None;
            }
            IrConst::Int(order + 1, false, IntType::U32)
        } else {
            const_of(order + 1, ty)
        };
        let ty = if *ty == Type::Char { Type::Int(IntType::U32) } else { ty.clone() };
        let next = self.new_local("_end", ty);
        self.emit(IrInst::Const { dst: next, value });
        Some(next)
    }

    /// The value of a literal or a constant.
    fn known_order(&self, expr: &Expr, ty: &Type) -> Option<Order> {
        match &expr.kind {
            ExprKind::Literal(literal) => arm_numbers::order_of(false, literal, ty),
            ExprKind::Unary { op: UnaryOp::Neg, expr } => match &expr.kind {
                ExprKind::Literal(literal) => arm_numbers::order_of(true, literal, ty),
                _ => None,
            },
            ExprKind::Ident(name) if self.lookup_var(name).is_none() => {
                let (neg, literal) = self.registry.consts.get(name)?.value.as_literal()?;
                arm_numbers::order_of(neg, &literal, ty)
            }
            _ => None,
        }
    }

    /// The number of a letter for `Counted::idx_var`, see `Letters`.
    fn number_of_letter(&mut self, letter: LocalId, on_one_side: bool) -> LocalId {
        let u32_ty = Type::Int(IntType::U32);
        if self.locals[letter].ty == u32_ty {
            return letter;
        }
        let number = self.new_local("_number", u32_ty);
        self.emit(IrInst::Cast { dst: number, val: letter, to: Type::Int(IntType::U32) });
        if on_one_side { number } else { self.move_gap(number, NO_LETTERS.1 + 1, BinaryOp::Sub) }
    }

    /// The letter with a number of a loop, as a variable with this name.
    fn letter_with_number(&mut self, name: &str, number: LocalId, letters: Letters) -> LocalId {
        let number = match letters {
            Letters::OneSide => number,
            Letters::All => self.move_gap(number, NO_LETTERS.0, BinaryOp::Add),
        };
        let letter = self.new_local(name, Type::Char);
        self.emit(IrInst::Cast { dst: letter, val: number, to: Type::Char });
        letter
    }

    /// Adds the size of the gap between the letters to `number`, or takes it away, if `number` is `from` or larger.
    fn move_gap(&mut self, number: LocalId, from: Order, change: BinaryOp) -> LocalId {
        let ty = Type::Int(IntType::U32);
        let constant = |me: &mut Self, value| {
            let id = me.new_local("_gap", Type::Int(IntType::U32));
            me.emit(IrInst::Const { dst: id, value: IrConst::Int(value, false, IntType::U32) });
            id
        };
        let (from, size) = (constant(self, from), constant(self, NO_LETTERS.1 + 1 - NO_LETTERS.0));
        let after = self.new_local("_after_gap", Type::Bool);
        self.emit(IrInst::Binary { dst: after, op: BinaryOp::GtEq, left: number, right: from, at: Span::default() });
        let is_after = self.new_local("_is_after", ty.clone());
        self.emit(IrInst::Cast { dst: is_after, val: after, to: ty.clone() });
        let by = self.new_local("_by", ty.clone());
        self.emit(IrInst::Binary { dst: by, op: BinaryOp::Mul, left: is_after, right: size, at: Span::default() });
        let moved = self.new_local("_number", ty);
        self.emit(IrInst::Binary { dst: moved, op: change, left: number, right: by, at: Span::default() });
        moved
    }

    /// The number after `last`. Goes to `slow_bb` if there is none.
    fn after_last(&mut self, last: LocalId, int_t: IntType, slow_bb: BlockId) -> LocalId {
        let ty = Type::Int(int_t);
        let largest = self.new_local("_gmax", ty.clone());
        self.emit(IrInst::Const { dst: largest, value: IrConst::Int(int_t.max_unsigned(), false, int_t) });
        let ok = self.new_local("_gok", Type::Bool);
        self.emit(IrInst::Binary { dst: ok, op: BinaryOp::Lt, left: last, right: largest, at: Span::default() });
        self.emit_guard_check(ok, slow_bb);
        self.plus_one(last, &ty, int_t)
    }

    fn plus_one(&mut self, number: LocalId, ty: &Type, int_t: IntType) -> LocalId {
        let one = self.new_local("_one", ty.clone());
        self.emit(IrInst::Const { dst: one, value: IrConst::Int(1, false, int_t) });
        let next = self.new_local("_next", ty.clone());
        self.emit(IrInst::Binary { dst: next, op: BinaryOp::Add, left: number, right: one, at: Span::default() });
        next
    }

    /// Lowers a loop that counts from `start_id` up to `end_id`.
    fn lower_counted_loop(&mut self, counted: Counted, body: &Block) {
        let is_small = !block_shadows_var(body, &counted.binding.name) && !block_has_loops(body) && block_stmt_count(body) <= 32;
        let rows = if is_small { self.plan_rows(&counted, body) } else { Vec::new() };
        self.lower_loop_with_rows(&counted, body, &rows);
    }

    /// The same, and the loop can look up `rows` before it starts. If it can't use them, it goes as if there were none.
    fn lower_loop_with_rows(&mut self, counted: &Counted, body: &Block, rows: &[Row]) {
        let &Counted { binding, idx_var, start_id, end_id, with_last, start, .. } = counted;
        let enters = if with_last { BinaryOp::LtEq } else { BinaryOp::Lt };
        let idx_ty = self.locals[idx_var].ty.clone();
        let int_t = match idx_ty {
            Type::Int(it) => it,
            _ => IntType::I64,
        };
        let binding_shadowed = block_shadows_var(body, &binding.name);
        let is_innermost = !block_has_loops(body);
        let is_small = is_innermost && !binding_shadowed && block_stmt_count(body) <= 32;
        let version_plan = if is_small { self.plan_loop_versioning(counted, int_t, body, rows) } else { None };

        if let Some(plan) = version_plan {
            let exit_bb = self.new_block();
            let guard_bb = self.new_block();
            let slow_body_bb = self.new_block();

            let enter_cmp = self.new_local("_enter", Type::Bool);
            self.emit(IrInst::Binary {
                dst: enter_cmp,
                op: enters,
                left: idx_var,
                right: end_id,                    at: Span::default(),
            });
            self.terminate(IrTerm::Branch {
                cond: enter_cmp,
                then_bb: guard_bb,
                else_bb: exit_bb,
            });

            self.switch_to(guard_bb);
            let after_last = if with_last { self.after_last(end_id, int_t, slow_body_bb) } else { end_id };
            self.check_turns(rows, body, counted, (after_last, int_t), slow_body_bb);
            self.look_up_rows(rows, slow_body_bb);
            self.emit_loop_version_guards(
                &plan,
                start_id,
                after_last,
                int_t,
                start,
                slow_body_bb,
            );

            let fast_preheader_bb = self.new_block();
            self.terminate(IrTerm::Jump(fast_preheader_bb));

            let fast_blocks_start = self.blocks.len();
            let fast_body_bb = self.new_block();
            let fast_step_bb = self.new_block();

            self.switch_to(fast_preheader_bb);
            self.terminate(IrTerm::Jump(fast_body_bb));

            self.switch_to(fast_body_bb);
            let mut fast_rules = counted.rules.clone();
            fast_rules.extend(plan.fast_rules.iter().copied());
            self.lower_range_loop_body(counted, &fast_rules, rows, fast_step_bb, exit_bb, body);

            self.switch_to(fast_step_bb);
            self.emit_range_loop_post_step((idx_var, end_id, with_last), &idx_ty, int_t, fast_body_bb, exit_bb);
            let fast_blocks_end = self.blocks.len();
            self.loop_regions.push(IrLoopRegion {
                preheader: fast_preheader_bb,
                body_blocks: (fast_blocks_start..fast_blocks_end).collect(),
                body_entry: fast_body_bb,
                step_bb: fast_step_bb,
                exit_bb,
                idx_local: idx_var,
            });

            self.switch_to(slow_body_bb);
            if !rows.is_empty() {
                self.lower_loop_with_rows(counted, body, &[]);
                self.terminate(IrTerm::Jump(exit_bb));
                self.switch_to(exit_bb);
                return;
            }
            let slow_step_bb = self.new_block();
            self.lower_range_loop_body(counted, &counted.rules, &[], slow_step_bb, exit_bb, body);

            self.switch_to(slow_step_bb);
            self.emit_range_loop_post_step((idx_var, end_id, with_last), &idx_ty, int_t, slow_body_bb, exit_bb);

            self.switch_to(exit_bb);
            return;
        }

        if with_last {
            // The question comes after the body: `i < n` before the next round would never be false for the largest `n`.
            let (exit_bb, preheader) = (self.new_block(), self.new_block());
            let enter = self.new_local("_enter", Type::Bool);
            self.emit(IrInst::Binary { dst: enter, op: enters, left: idx_var, right: end_id, at: Span::default() });
            self.terminate(IrTerm::Branch { cond: enter, then_bb: preheader, else_bb: exit_bb });

            let blocks_start = self.blocks.len();
            let (body_entry, step_bb) = (self.new_block(), self.new_block());
            self.switch_to(preheader);
            self.terminate(IrTerm::Jump(body_entry));
            self.switch_to(body_entry);
            self.lower_range_loop_body(counted, &counted.rules, &[], step_bb, exit_bb, body);
            self.switch_to(step_bb);
            self.emit_range_loop_post_step((idx_var, end_id, with_last), &idx_ty, int_t, body_entry, exit_bb);
            if is_innermost {
                let body_blocks = (blocks_start..self.blocks.len()).collect();
                self.loop_regions.push(IrLoopRegion { preheader, body_blocks, body_entry, step_bb, exit_bb, idx_local: idx_var });
            }
            self.switch_to(exit_bb);
            return;
        }

        let exit_bb = self.new_block();
        let preheader_bb = if is_innermost {
            Some(self.new_block())
        } else {
            None
        };
        if let Some(ph) = preheader_bb {
            self.terminate(IrTerm::Jump(ph));
            self.switch_to(ph);
        }

        let loop_blocks_start = self.blocks.len();
        let cond_bb = self.new_block();
        let body_bb = self.new_block();
        let step_bb = self.new_block();

        self.terminate(IrTerm::Jump(cond_bb));

        self.switch_to(cond_bb);
        let cmp = self.new_local("_cmp", Type::Bool);
        self.emit(IrInst::Binary {
            dst: cmp,
            op: BinaryOp::Lt,
            left: idx_var,
            right: end_id,                at: Span::default(),
        });
        self.terminate(IrTerm::Branch {
            cond: cmp,
            then_bb: body_bb,
            else_bb: exit_bb,
        });

        self.switch_to(body_bb);
        self.lower_range_loop_body(counted, &counted.rules, &[], step_bb, exit_bb, body);

        self.switch_to(step_bb);
        let one = self.new_local("_one", idx_ty.clone());
        self.emit(IrInst::Const {
            dst: one,
            value: IrConst::Int(1, false, int_t),
        });
        let next = self.new_local("_next", idx_ty);
        self.emit(IrInst::Binary {
            dst: next,
            op: BinaryOp::Add,
            left: idx_var,
            right: one,                at: Span::default(),
        });
        self.emit(IrInst::CopyLocal {
            dst: idx_var,
            src: next,
        });
        self.terminate(IrTerm::Jump(cond_bb));
        let loop_blocks_end = self.blocks.len();
        if let Some(ph) = preheader_bb {
            self.loop_regions.push(IrLoopRegion {
                preheader: ph,
                body_blocks: (loop_blocks_start..loop_blocks_end).collect(),
                body_entry: body_bb,
                step_bb,
                exit_bb,
                idx_local: idx_var,
            });
        }

        self.switch_to(exit_bb);
    }

    /// True if `stmts` can give the variable `name` another value: with `name = ..`, with `&mut name`, or with a method that
    /// takes `&mut self`. A number can have one too, from an `impl` for it.
    fn may_change(&self, stmts: &[Stmt], name: &str) -> bool {
        let is_in_it = |place: &Expr| root_name(place) == Some(name);
        let mut found = false;
        let mut look = |node: Node| {
            found |= match node {
                Node::Stmt(Stmt { kind: StmtKind::Assign { target, .. }, .. }) => is_in_it(target),
                Node::Stmt(_) => false,
                Node::Expr(expr) => match &expr.kind {
                    ExprKind::Unary { op: UnaryOp::RefMut, expr } => is_in_it(expr),
                    ExprKind::Call { callee, .. } => {
                        method_of(callee).is_some_and(|(object, method)| is_in_it(object) && self.method_may_change(object, method))
                    }
                    _ => false,
                },
            };
        };
        stmts.iter().for_each(|stmt| in_stmt(stmt, &mut look));
        found
    }

    /// True if the method `name` can change `object`, whatever it is called.
    fn method_may_change(&self, object: &Expr, name: &str) -> bool {
        let Some(ty) = self.place_type(object) else { return true };
        match self.registry.method(&ty, name) {
            Some(sig) => match sig.params.first() {
                Some((_, Type::Ref { mutable, .. }, _)) if sig.has_self => *mutable,
                // `self` gets the value itself, and it is gone from the object if it can't be copied.
                _ => !self.registry.is_auto_copy(&ty),
            },
            None => !only_reads(&ty, name),
        }
    }

    fn resolve_len_expr(&self, expr: &Expr) -> Option<(String, LocalId)> {
        if let ExprKind::Call { callee, args } = &expr.kind
            && args.is_empty()
            && let ExprKind::Field { object, field } = &callee.kind
            && field.name == "len"
            && let ExprKind::Ident(lname) = &object.kind
        {
            return self.lookup_var(lname).and_then(|(id, _)| {
                let is_seq = matches!(
                    self.locals[id].ty.behind_pointers(),
                    Type::List(_) | Type::Array(_, _) | Type::Str | Type::StrView
                );
                is_seq.then(|| (lname.clone(), id))
            });
        }
        if let ExprKind::Ident(nname) = &expr.kind {
            return self
                .lookup_var(nname)
                .and_then(|(nid, _)| self.lookup_len_alias(nid));
        }
        None
    }

    fn resolve_len_plus_one_expr(&self, expr: &Expr) -> Option<(String, LocalId)> {
        let ExprKind::Binary {
            op: BinaryOp::Add,
            left,
            right,
        } = &expr.kind
        else {
            return None;
        };
        if matches!(
            right.kind,
            ExprKind::Literal(Literal::Int { value: 1, .. })
        ) {
            return self.resolve_len_expr(left);
        }
        if matches!(
            left.kind,
            ExprKind::Literal(Literal::Int { value: 1, .. })
        ) {
            return self.resolve_len_expr(right);
        }
        None
    }

    fn plan_loop_versioning(
        &self,
        counted: &Counted,
        int_t: IntType,
        body: &Block,
        rows: &[Row],
    ) -> Option<LoopVersionPlan> {
        let Counted { idx_var, start: start_const_nonneg, rules: static_rules, .. } = counted;
        let (idx_var, start_const_nonneg) = (*idx_var, *start_const_nonneg);
        let item_name = counted.item.as_ref().map(|item| item.name.name.as_str());
        let int_max = int_type_max_u128(int_t)?;
        let idx_ty = Type::Int(int_t);
        let mut raw_accesses = Vec::new();
        collect_loop_index_accesses(body, &counted.binding.name, &mut raw_accesses);
        // In the body, this name is the item and not what it was before the loop.
        raw_accesses.retain(|access| item_name != Some(access.var_name.as_str()));
        let scaled = self.scaled_reqs(counted, int_t, body);
        if raw_accesses.is_empty() && scaled.is_empty() && rows.is_empty() {
            return None;
        }
        let in_row = |(pat, row): (&RawLoopIdxPat, LocalId)| {
            (RawLoopAccess { var_name: String::new(), is_str_byte: false, pat: pat.clone() }, Some(row))
        };
        let in_rows = rows.iter().flat_map(|row| row.patterns.iter().map(move |pat| (pat, row.local))).map(in_row);
        let accesses = raw_accesses.into_iter().map(|access| (access, None)).chain(in_rows);

        let mut reqs: Vec<VersionReq> = Vec::new();
        let mut req_pos: HashMap<LocalId, usize> = HashMap::new();
        let mut extra_checks: usize = 0;

        for (access, row) in accesses {
            let Some(list_local) = row.or_else(|| self.lookup_var(&access.var_name).map(|(id, _)| id)) else {
                continue;
            };
            if row.is_none() && block_shadows_var(body, &access.var_name) {
                continue;
            }
            let local_ty = &self.locals[list_local].ty;
            let (is_ref, inner_ty) = match local_ty {
                Type::Ref { inner, .. } => (true, inner.as_ref()),
                other => (false, other),
            };
            let (is_str, is_owned_str, arr_len, elem_ty) = if access.is_str_byte {
                match inner_ty {
                    Type::Str => (true, true, None, Type::Int(IntType::U8)),
                    Type::StrView => (true, false, None, Type::Int(IntType::U8)),
                    _ => continue,
                }
            } else {
                match inner_ty {
                    Type::List(el) => (false, false, None, (**el).clone()),
                    Type::Array(el, n) if *n > 0 => (false, false, Some(*n), (**el).clone()),
                    _ => continue,
                }
            };
            if row.is_none() && arr_len.is_none() && block_may_mutate_var(body, &access.var_name) {
                continue;
            }

            let pattern = match &access.pat {
                RawLoopIdxPat::Direct => IndexPattern::Direct(idx_var),
                RawLoopIdxPat::SubConst(k) => {
                    if *k > int_max {
                        continue;
                    }
                    IndexPattern::SubConst(idx_var, *k)
                }
                RawLoopIdxPat::AddConst(k) => {
                    if *k > int_max {
                        continue;
                    }
                    IndexPattern::AddConst(idx_var, *k)
                }
                RawLoopIdxPat::AddVar(base_name) => {
                    let Some((base_local, _)) = self.lookup_var(base_name) else {
                        continue;
                    };
                    if self.locals[base_local].ty != idx_ty
                        || block_shadows_var(body, base_name)
                        || self.may_change(&body.stmts, base_name)
                    {
                        continue;
                    }
                    IndexPattern::AddLocals(idx_var, base_local)
                }
            };

            if static_rules
                .iter()
                .any(|&r| Self::rule_matches(r, list_local, pattern))
            {
                continue;
            }

            let slot = match req_pos.get(&list_local).copied() {
                Some(i) => i,
                None => {
                    if reqs.len() >= 8 {
                        continue;
                    }
                    let i = reqs.len();
                    req_pos.insert(list_local, i);
                    reqs.push(VersionReq {
                        list_local,
                        is_str,
                        is_owned_str,
                        is_ref,
                        arr_len,
                        elem_ty,
                        need_direct: false,
                        min_sub: None,
                        max_sub: None,
                        add_consts: Vec::new(),
                        add_locals: Vec::new(),
                    });
                    i
                }
            };
            let req = &mut reqs[slot];
            match pattern {
                IndexPattern::Direct(_) => req.need_direct = true,
                IndexPattern::SubConst(_, 0) => req.need_direct = true,
                IndexPattern::SubConst(_, k) => {
                    req.min_sub = Some(req.min_sub.map_or(k, |m| m.min(k)));
                    req.max_sub = Some(req.max_sub.map_or(k, |m| m.max(k)));
                }
                IndexPattern::AddConst(_, 0) => req.need_direct = true,
                IndexPattern::AddConst(_, k) => {
                    if !req.add_consts.contains(&k) && extra_checks < 8 {
                        req.add_consts.push(k);
                        extra_checks += 1;
                    }
                }
                IndexPattern::AddLocals(_, base_local) => {
                    if !req.add_locals.contains(&base_local) && extra_checks < 8 {
                        req.add_locals.push(base_local);
                        extra_checks += 1;
                    }
                }
            }
        }

        // Drop any requirement entry that ended up with no rules (e.g. cap hit).
        reqs.retain(|r| {
            r.need_direct
                || r.min_sub.is_some()
                || !r.add_consts.is_empty()
                || !r.add_locals.is_empty()
        });
        if reqs.is_empty() && scaled.is_empty() {
            return None;
        }

        let mut min_start: u128 = 0;
        for r in &reqs {
            if let Some(ms) = r.max_sub {
                min_start = min_start.max(ms);
            }
        }
        if min_start > int_max {
            return None;
        }
        if let Some(s_val) = start_const_nonneg
            && s_val < min_start
        {
            return None;
        }

        let mut fast_rules = Vec::new();
        for r in &reqs {
            if r.need_direct {
                fast_rules.push(SafeIndexRule {
                    idx_var,
                    list_local: r.list_local,
                    kind: SafeIndexKind::Direct {
                        max_sub: r.max_sub.unwrap_or(0),
                    },
                });
            } else if let (Some(min_s), Some(max_s)) = (r.min_sub, r.max_sub) {
                fast_rules.push(SafeIndexRule {
                    idx_var,
                    list_local: r.list_local,
                    kind: SafeIndexKind::SubRange {
                        min_sub: min_s,
                        max_sub: max_s,
                    },
                });
            }
            for &k in &r.add_consts {
                fast_rules.push(SafeIndexRule {
                    idx_var,
                    list_local: r.list_local,
                    kind: SafeIndexKind::AddConst(k),
                });
            }
            for &base_local in &r.add_locals {
                fast_rules.push(SafeIndexRule {
                    idx_var,
                    list_local: r.list_local,
                    kind: SafeIndexKind::AddLocal(base_local),
                });
            }
        }

        fast_rules.extend(Self::scaled_rules(idx_var, &scaled));

        Some(LoopVersionPlan {
            reqs,
            scaled,
            min_start,
            fast_rules,
        })
    }

    fn emit_guard_check(&mut self, cond: LocalId, slow_bb: BlockId) {
        let next_bb = self.new_block();
        self.terminate(IrTerm::BranchLikely {
            cond,
            then_bb: next_bb,
            else_bb: slow_bb,
        });
        self.switch_to(next_bb);
    }

    fn emit_loop_version_guards(
        &mut self,
        plan: &LoopVersionPlan,
        start_id: LocalId,
        end_id: LocalId,
        int_t: IntType,
        start_const_nonneg: Option<u128>,
        slow_bb: BlockId,
    ) {
        let idx_ty = Type::Int(int_t);
        let usize_ty = Type::Int(IntType::Usize);

        // Step 1: Ensure `start_id >= plan.min_start` (and `>= 0` for signed types).
        let start_already_ok = start_const_nonneg.is_some_and(|s| s >= plan.min_start);
        if !start_already_ok && (int_t.is_signed() || plan.min_start > 0) {
            let min_c = self.new_local("_gmin", idx_ty.clone());
            self.emit(IrInst::Const {
                dst: min_c,
                value: IrConst::Int(plan.min_start, false, int_t),
            });
            let ok = self.new_local("_gok", Type::Bool);
            self.emit(IrInst::Binary {
                dst: ok,
                op: BinaryOp::GtEq,
                left: start_id,
                right: min_c,                at: Span::default(),
            });
            self.emit_guard_check(ok, slow_bb);
        }

        // At this point `0 <= plan.min_start <= start_id < end_id`, so `end_id > 0`
        // and casting to `usize` is exact and positive.
        let end_usize = if int_t == IntType::Usize {
            end_id
        } else {
            let eu = self.new_local("_gend", usize_ty.clone());
            self.emit(IrInst::Cast {
                dst: eu,
                val: end_id,
                to: usize_ty.clone(),
            });
            eu
        };

        self.check_scaled(&plan.scaled, int_t, end_usize, slow_bb);

        let int_max = int_type_max_u128(int_t).unwrap_or(u64::MAX as u128);
        let needs_type_max_guard = int_max < (u64::MAX as u128);

        for req in &plan.reqs {
            let len_local = self.new_local("_glen", usize_ty.clone());
            if let Some(n) = req.arr_len {
                self.emit(IrInst::Const {
                    dst: len_local,
                    value: IrConst::Int(n as u128, false, IntType::Usize),
                });
            } else if req.is_str {
                self.emit(IrInst::StrLen {
                    dst: len_local,
                    s: req.list_local,
                    is_owned: req.is_owned_str,
                    is_ref: req.is_ref,
                });
            } else {
                self.emit(IrInst::ListLen {
                    dst: len_local,
                    list: req.list_local,
                    elem_ty: req.elem_ty.clone(),
                    is_ref: req.is_ref,
                });
            }

            let mut end_le_len_checked = false;
            if req.need_direct || !req.add_consts.is_empty() || !req.add_locals.is_empty() {
                let ok = self.new_local("_gok", Type::Bool);
                self.emit(IrInst::Binary {
                    dst: ok,
                    op: BinaryOp::LtEq,
                    left: end_usize,
                    right: len_local,                    at: Span::default(),
                });
                self.emit_guard_check(ok, slow_bb);
                end_le_len_checked = true;
            } else if let Some(min_s) = req.min_sub {
                // `end_usize > start >= min_start >= min_s`, so `end_usize - min_s` cannot underflow.
                let sub_c = self.new_local("_gsub", usize_ty.clone());
                self.emit(IrInst::Const {
                    dst: sub_c,
                    value: IrConst::Int(min_s, false, IntType::Usize),
                });
                let adj_end = self.new_local("_gaend", usize_ty.clone());
                self.emit(IrInst::Binary {
                    dst: adj_end,
                    op: BinaryOp::Sub,
                    left: end_usize,
                    right: sub_c,                    at: Span::default(),
                });
                let ok = self.new_local("_gok", Type::Bool);
                self.emit(IrInst::Binary {
                    dst: ok,
                    op: BinaryOp::LtEq,
                    left: adj_end,
                    right: len_local,                    at: Span::default(),
                });
                self.emit_guard_check(ok, slow_bb);
            }

            if !req.add_consts.is_empty() || !req.add_locals.is_empty() {
                debug_assert!(end_le_len_checked);
                // `end_usize <= len_local` is proven, so `len_local - end_usize` cannot underflow.
                let avail_len = self.new_local("_gavail", usize_ty.clone());
                self.emit(IrInst::Binary {
                    dst: avail_len,
                    op: BinaryOp::Sub,
                    left: len_local,
                    right: end_usize,                    at: Span::default(),
                });
                let avail_ty = if needs_type_max_guard {
                    let imax_c = self.new_local("_gimax", usize_ty.clone());
                    self.emit(IrInst::Const {
                        dst: imax_c,
                        value: IrConst::Int(int_max, false, IntType::Usize),
                    });
                    let rem = self.new_local("_grem", usize_ty.clone());
                    self.emit(IrInst::Binary {
                        dst: rem,
                        op: BinaryOp::Sub,
                        left: imax_c,
                        right: end_usize,                        at: Span::default(),
                    });
                    Some(rem)
                } else {
                    None
                };

                for &k in &req.add_consts {
                    let kc = self.new_local("_gk", usize_ty.clone());
                    self.emit(IrInst::Const {
                        dst: kc,
                        value: IrConst::Int(k, false, IntType::Usize),
                    });
                    let ok = self.new_local("_gok", Type::Bool);
                    self.emit(IrInst::Binary {
                        dst: ok,
                        op: BinaryOp::LtEq,
                        left: kc,
                        right: avail_len,                        at: Span::default(),
                    });
                    self.emit_guard_check(ok, slow_bb);
                    if let Some(rem) = avail_ty {
                        let ok2 = self.new_local("_gok", Type::Bool);
                        self.emit(IrInst::Binary {
                            dst: ok2,
                            op: BinaryOp::LtEq,
                            left: kc,
                            right: rem,                            at: Span::default(),
                        });
                        self.emit_guard_check(ok2, slow_bb);
                    }
                }

                for &base_local in &req.add_locals {
                    if int_t.is_signed() {
                        let zero_c = self.new_local("_gz", idx_ty.clone());
                        self.emit(IrInst::Const {
                            dst: zero_c,
                            value: IrConst::Int(0, false, int_t),
                        });
                        let nonneg = self.new_local("_gok", Type::Bool);
                        self.emit(IrInst::Binary {
                            dst: nonneg,
                            op: BinaryOp::GtEq,
                            left: base_local,
                            right: zero_c,                            at: Span::default(),
                        });
                        self.emit_guard_check(nonneg, slow_bb);
                    }
                    let base_usize = if int_t == IntType::Usize {
                        base_local
                    } else {
                        let bu = self.new_local("_gbase", usize_ty.clone());
                        self.emit(IrInst::Cast {
                            dst: bu,
                            val: base_local,
                            to: usize_ty.clone(),
                        });
                        bu
                    };
                    let ok = self.new_local("_gok", Type::Bool);
                    self.emit(IrInst::Binary {
                        dst: ok,
                        op: BinaryOp::LtEq,
                        left: base_usize,
                        right: avail_len,                        at: Span::default(),
                    });
                    self.emit_guard_check(ok, slow_bb);
                    if let Some(rem) = avail_ty {
                        let ok2 = self.new_local("_gok", Type::Bool);
                        self.emit(IrInst::Binary {
                            dst: ok2,
                            op: BinaryOp::LtEq,
                            left: base_usize,
                            right: rem,                            at: Span::default(),
                        });
                        self.emit_guard_check(ok2, slow_bb);
                    }
                }
            }
        }
    }

    fn lower_range_loop_body(
        &mut self,
        counted: &Counted,
        rules: &[SafeIndexRule],
        rows: &[Row],
        step_bb: BlockId,
        exit_bb: BlockId,
        body: &Block,
    ) {
        let scope_idx = self.scopes.len();
        self.push_scope();
        let top = self.scopes.last_mut().unwrap();
        top.vars.insert(counted.binding.name.clone(), (counted.idx_var, None));
        top.safe_indices.extend(rules.iter().copied());
        top.rows = rows.to_vec();
        if let Some(item) = &counted.item {
            self.bind_item(item, counted.idx_var);
        }
        if let Some(letters) = counted.letters {
            let letter = self.letter_with_number(&counted.binding.name, counted.idx_var, letters);
            self.scopes.last_mut().unwrap().vars.insert(counted.binding.name.clone(), (letter, None));
        }
        self.loops.push(LoopTargets {
            continue_bb: step_bb,
            break_bb: exit_bb,
            scope_idx,
            is_left: false,
        });
        self.lower_stmts(&body.stmts);
        self.loops.pop();
        self.pop_scope();
        if !self.terminated {
            self.terminate(IrTerm::Jump(step_bb));
        }
    }

    fn emit_range_loop_post_step(
        &mut self,
        (idx_var, end_id, with_last): (LocalId, LocalId, bool),
        idx_ty: &Type,
        int_t: IntType,
        body_bb: BlockId,
        exit_bb: BlockId,
    ) {
        let cmp = self.new_local("_cmp", Type::Bool);
        let ask = IrInst::Binary { dst: cmp, op: BinaryOp::Lt, left: idx_var, right: end_id, at: Span::default() };
        if with_last {
            // Before the next number, which can be too large for the type.
            self.emit(ask.clone());
        }
        let one = self.new_local("_one", idx_ty.clone());
        self.emit(IrInst::Const {
            dst: one,
            value: IrConst::Int(1, false, int_t),
        });
        let next = self.new_local("_next", idx_ty.clone());
        self.emit(IrInst::Binary {
            dst: next,
            op: BinaryOp::Add,
            left: idx_var,
            right: one,            at: Span::default(),
        });
        self.emit(IrInst::CopyLocal {
            dst: idx_var,
            src: next,
        });
        if !with_last {
            self.emit(ask);
        }
        self.terminate(IrTerm::Branch {
            cond: cmp,
            then_bb: body_bb,
            else_bb: exit_bb,
        });
    }

    // -------------------------------------------------------------------------
    // Expressions
    // -------------------------------------------------------------------------

    /// Lowers `for key, value in map`. The entries come in the order of the hash table.
    fn lower_map_loop(&mut self, names: &[&Ident], iter: LocalId, iter_ty: &Type, body: &Block) {
        let (map, map_ty, mutable) = match iter_ty {
            Type::Ref { mutable, inner } => (iter, &**inner, *mutable),
            ty => (self.pointer_to_local(iter), ty, false),
        };
        let Type::Map(key_ty, val_ty) = map_ty else {
            return;
        };
        let pos = self.zero("_pos");
        let next = |me: &mut Self| {
            let found = me.new_local("_found", Type::Bool);
            me.emit(IrInst::MapNext { found, pos, map });
            found
        };
        self.lower_loop(body, next, |me| {
            for (name, (ty, is_key)) in names.iter().zip([(key_ty, true), (val_ty, false)]) {
                let mutable = mutable && !is_key;
                let entry_ty = Type::Ref {
                    mutable,
                    inner: ty.clone(),
                };
                let entry = me.new_local("_entry", entry_ty);
                me.emit(IrInst::MapEntry {
                    dst: entry,
                    map,
                    pos,
                    is_key,
                });
                let item = if !mutable && me.registry.copies_item(ty, name.span) {
                    let dst = me.new_local(&name.name, (**ty).clone());
                    me.emit(IrInst::LoadPlace {
                        dst,
                        place: IrPlace::Deref(entry),
                    });
                    dst
                } else if !mutable && **ty == Type::Str {
                    let dst = me.new_local(&name.name, Type::StrView);
                    me.emit(IrInst::StrAsView {
                        dst,
                        str_val: entry,
                        is_ref: true,
                    });
                    dst
                } else {
                    entry
                };
                me.name_local(name, item);
            }
        });
    }

    /// Lowers `for c in text`.
    fn lower_text_loop(&mut self, binding: &Ident, iter: LocalId, body: &Block) {
        let text = self.lower_text_view_from_val(iter);
        let pos = self.zero("_pos");
        let ch = self.new_local(&binding.name, Type::Char);
        let next = |me: &mut Self| {
            let found = me.new_local("_found", Type::Bool);
            me.emit(IrInst::TextNext { found, ch, pos, text });
            found
        };
        self.lower_loop(body, next, |me| me.name_local(binding, ch));
    }

    /// If `list` is what `text.split(..)` or `text.lines()` just gave, that call goes away again. The parts only point
    /// into the text, so the program can change the separator before it is used. If that `can_change`, `list` becomes a
    /// copy of the separator, and is freed where the list was.
    fn take_back_parts(&mut self, list: LocalId, can_change: bool) -> Option<TextParts> {
        let insts = &mut self.blocks[self.cur_bb].insts;
        let at = insts.len().checked_sub(2)?;
        let (dst, text, separator) = match &insts[at] {
            IrInst::Call { dst: Some(dst), callee: IrCallee::Text(TextOp::Split), args, .. } => (*dst, args[0], Some(args[1])),
            IrInst::StrLines { dst, s, .. } => (*dst, *s, None),
            _ => return None,
        };
        if self.terminated || dst != list {
            return None;
        }
        let of_bytes = matches!(&self.locals[list].ty, Type::List(part) if **part == bytes_view());
        let is_fixed = |separator| {
            let before = at.checked_sub(1).map(|before| &insts[before]);
            matches!(before, Some(IrInst::Const { dst, .. }) if *dst == separator)
        };
        if let Some(separator) = separator.filter(|separator| can_change && !is_fixed(*separator)) {
            insts[at] = IrInst::StrFromView { dst: list, view: separator };
            self.locals[list].ty = Type::Str;
            let copy = self.lower_text_view_from_val(list);
            return Some(TextParts { text, separator: Some(copy), of_bytes });
        }
        insts.truncate(at);
        self.locals[list].ty = Type::StrView;
        self.temp_flags.remove(&list);
        self.scopes.last_mut()?.drops.pop();
        Some(TextParts { text: self.lower_text_view_from_val(text), separator, of_bytes })
    }

    /// Lowers `for part in text.split(",")` and `for line in text.lines()`, which need no list.
    /// With two names, the first one is the number of the part.
    fn lower_parts_loop(&mut self, names: &[&Ident], parts: TextParts, body: &Block) {
        let pos = self.zero("_pos");
        let count = (names.len() > 1).then(|| self.zero("_count"));
        let name = names[names.len() - 1];
        let part = self.new_local(&name.name, Type::StrView);
        let next = |me: &mut Self| {
            let found = me.new_local("_found", Type::Bool);
            me.emit(match parts {
                TextParts { text, separator: Some(separator), .. } => IrInst::SplitNext { found, part, pos, text, separator },
                TextParts { text, separator: None, .. } => IrInst::LinesNext { found, line: part, pos, text },
            });
            found
        };
        self.lower_loop(body, next, |me| {
            if let Some(count) = count {
                me.name_number(names[0], count);
            }
            let part = if parts.of_bytes { me.lower_as_bytes(part) } else { part };
            me.name_local(name, part);
        });
    }

    /// The parts that the variable in `for part in words` or `for part in &words` stands for.
    fn parts_in_variable(&mut self, iter: &Expr) -> Option<TextParts> {
        let ExprKind::Ident(name) = &behind_borrow(iter).kind else { return None };
        let scope = self.scopes.iter_mut().rev().find(|s| s.parts.contains_key(name) || s.vars.contains_key(name))?;
        scope.parts.remove(name)
    }

    /// Converts an already-lowered text value (`str`, `&str`, or refs to one) into a `StrView`.
    fn lower_text_view_from_val(&mut self, val: LocalId) -> LocalId {
        let val = self.value_behind_pointers(val);
        match self.locals[val].ty.clone() {
            Type::StrView => val,
            Type::Ref { inner, .. } if *inner == Type::StrView => {
                let view = self.new_local("_ltext", Type::StrView);
                self.emit(IrInst::LoadPlace {
                    dst: view,
                    place: IrPlace::Deref(val),
                });
                view
            }
            ty => {
                let is_ref = ty != Type::Str;
                let view = self.new_local("_ltext", Type::StrView);
                self.emit(IrInst::StrAsView {
                    dst: view,
                    str_val: val,
                    is_ref,
                });
                view
            }
        }
    }

    /// Lowers a loop that goes on for as long as `next` gives true. `bind` makes its variables.
    fn lower_loop(&mut self, body: &Block, next: impl FnOnce(&mut Self) -> LocalId, bind: impl FnOnce(&mut Self)) {
        let next_bb = self.new_block();
        let body_bb = self.new_block();
        let exit_bb = self.new_block();
        self.terminate(IrTerm::Jump(next_bb));
        self.switch_to(next_bb);
        let found = next(self);
        self.terminate(IrTerm::Branch {
            cond: found,
            then_bb: body_bb,
            else_bb: exit_bb,
        });

        self.switch_to(body_bb);
        let scope_idx = self.scopes.len();
        self.push_scope();
        bind(self);
        self.loops.push(LoopTargets {
            continue_bb: next_bb,
            break_bb: exit_bb,
            scope_idx,
            is_left: false,
        });
        self.lower_stmts(&body.stmts);
        self.loops.pop();
        self.pop_scope();
        if !self.terminated {
            self.terminate(IrTerm::Jump(next_bb));
        }
        self.switch_to(exit_bb);
    }

    /// Makes a variable with the number of this round, and counts it.
    fn name_number(&mut self, name: &Ident, count: LocalId) {
        let number = self.new_local(&name.name, Type::Int(IntType::Usize));
        self.emit(IrInst::CopyLocal { dst: number, src: count });
        self.name_local(name, number);
        let one = self.new_local("_one", Type::Int(IntType::Usize));
        self.emit(IrInst::Const { dst: one, value: IrConst::Int(1, false, IntType::Usize) });
        let next = self.new_local("_next", Type::Int(IntType::Usize));
        self.emit(IrInst::Binary { dst: next, op: BinaryOp::Add, left: count, right: one, at: Span::default() });
        self.emit(IrInst::CopyLocal { dst: count, src: next });
    }

    /// Makes `local` the variable that `name` stands for in this scope.
    fn name_local(&mut self, name: &Ident, local: LocalId) {
        let scope = self.scopes.last_mut().unwrap();
        scope.vars.insert(name.name.clone(), (local, None));
    }

    fn pointer_to_local(&mut self, local: LocalId) -> LocalId {
        let ty = Type::Ref {
            mutable: false,
            inner: Box::new(self.locals[local].ty.clone()),
        };
        let dst = self.new_local("_ref", ty);
        self.emit(IrInst::AddrOf {
            dst,
            place: IrPlace::Local(local),
            mutable: false,
        });
        dst
    }

    fn zero(&mut self, name: &str) -> LocalId {
        let dst = self.new_local(name, Type::Int(IntType::Usize));
        self.emit(IrInst::Const {
            dst,
            value: IrConst::Int(0, false, IntType::Usize),
        });
        dst
    }

    fn lower_expr(&mut self, expr: &Expr, expected: Option<&Type>) -> Option<LocalId> {
        self.lower_expr_inner(expr, expected, true, false)
    }

    fn lower_expr_move(&mut self, expr: &Expr, expected: Option<&Type>) -> Option<LocalId> {
        self.lower_expr_inner(expr, expected, true, true)
    }

    fn lower_expr_with_mode(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
    ) -> Option<LocalId> {
        self.lower_expr_inner(expr, expected, in_value_pos, false)
    }

    fn lower_usize(&mut self, number: usize) -> LocalId {
        let dst = self.new_local("_z", Type::Int(IntType::Usize));
        self.emit(IrInst::Const { dst, value: IrConst::Int(number as u128, false, IntType::Usize) });
        dst
    }

    /// The position that `get(i)`, `first()` or `last()` of an array with `len` items wants. In an empty one, there is none
    /// at 0 either.
    fn lower_position_in_array(&mut self, method: &Ident, args: &[CallArg], len: usize) -> Option<LocalId> {
        match method.name.as_str() {
            "first" => Some(self.lower_usize(0)),
            "last" => Some(self.lower_usize(len.saturating_sub(1))),
            _ => self.lower_index_value(&args[0].value),
        }
    }

    /// Lowers the index in `xs[index]` or `xs.remove(index)`. It can have any integer type. In
    /// `xs[last else 0]`, that is the type of `last`.
    fn lower_index_value(&mut self, index: &Expr) -> Option<LocalId> {
        let expected = (!index_has_parts(index)).then_some(&Type::Int(IntType::Usize));
        self.lower_expr(index, expected)
    }

    fn lower_expr_inner(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
        move_ident: bool,
    ) -> Option<LocalId> {
        // The map makes this copy itself, and only for a new key.
        let is_late = self.registry.late_copies.get(&self.key).is_some_and(|copies| copies.contains(&expr.span));
        let expr = copied_by(expr).filter(|_| is_late).unwrap_or(expr);
        if let Some(value) = self.already_lowered(expr) {
            return Some(value);
        }
        if self.is_text_copy(expr) {
            let text = self.lower_expr_uncopied(expr, None, true, false)?;
            let view = self.value_to_compare(text);
            return Some(self.lower_own_text(view));
        }
        self.lower_expr_uncopied(expr, expected, in_value_pos, move_ident)
    }

    /// Whether `expr` is a `word.copy()` that gives a `str`, although `word` is a pointer to a `&str` or a `&mut str`.
    fn is_text_copy(&self, expr: &Expr) -> bool {
        self.registry.text_copies.get(&self.key).is_some_and(|copies| copies.contains(&expr.span))
    }

    fn lower_expr_uncopied(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
        move_ident: bool,
    ) -> Option<LocalId> {
        // The branches of an `if`, `when` or `? :` all give the type that the checker found.
        let of_branches = match expected {
            None => self.registry.expr_types.get(&self.key).and_then(|t| t.get(&expr.span)),
            Some(_) => None,
        };
        let expected = expected.or(of_branches);
        let before = self.emitted;
        let mut out = self.lower_expr_kind(expr, expected, in_value_pos, move_ident);
        if move_ident && !self.terminated {
            out = out.map(|value| self.own_copy(value));
        }
        // The checker accepted this program, so a plain value must always lower to something, and a
        // call that gives nothing must at least do something. Without this, a gap here would silently
        // leave code out of the compiled program.
        let lacks_code = match expr.kind {
            ExprKind::Literal(_)
            | ExprKind::Ident(_)
            | ExprKind::List(_)
            | ExprKind::ArrayRepeat { .. }
            | ExprKind::Map(_)
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Cast { .. }
            | ExprKind::Field { .. }
            | ExprKind::Index { .. } => out.is_none(),
            ExprKind::Call { .. } => out.is_none() && self.emitted == before,
            _ => false,
        };
        if lacks_code && !self.terminated {
            no_code(expr.span);
        }
        out
    }

    fn lower_expr_kind(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
        move_ident: bool,
    ) -> Option<LocalId> {
        match &expr.kind {
            ExprKind::Format(parts) => Some(self.lower_format(parts, expected)),
            ExprKind::Literal(lit @ Literal::Str(text)) => match self.type_of_quoted(expr) {
                None => Some(self.lower_literal(lit, false, expected)),
                Some(Type::Str) => {
                    let view = self.lower_literal(lit, false, None);
                    Some(self.lower_own_text(view))
                }
                Some(ty) if ty == bytes_view() => {
                    let text = self.lower_literal(lit, false, None);
                    Some(self.lower_as_bytes(text))
                }
                Some(ty) => {
                    let dst = self.new_local("_quoted", ty);
                    self.emit(IrInst::Const { dst, value: IrConst::StrViewPlace(text.clone()) });
                    Some(dst)
                }
            },
            // The checker knows if the letter is a `u8`.
            ExprKind::Literal(lit @ Literal::Char(_)) => {
                let ty = self.type_of_quoted(expr);
                Some(self.lower_literal(lit, false, ty.as_ref()))
            }
            ExprKind::Literal(lit) => Some(self.lower_literal(lit, false, expected)),

            ExprKind::Ident(name) => {
                if let Some((id, drop_flag)) = self.lookup_var(name) {
                    let ty = self.locals[id].ty.clone();
                    if move_ident && !self.registry.is_auto_copy(&ty) {
                        let tmp = self.new_local("_mv", ty);
                        self.emit(IrInst::CopyLocal { dst: tmp, src: id });
                        if let Some(flag) = drop_flag {
                            self.emit(IrInst::SetFlag {
                                flag,
                                active: false,
                            });
                        }
                        self.register_temp(tmp);
                        Some(tmp)
                    } else {
                        let tmp = self.new_local("_val", ty);
                        self.emit(IrInst::CopyLocal { dst: tmp, src: id });
                        Some(tmp)
                    }
                } else if let Some(cdef) = self.registry.consts.get(name) {
                    let ty = cdef.ty.clone();
                    let dst = self.new_local("_const", ty);
                    match &cdef.value {
                        ConstVal::Int(mag, neg, it) => {
                            self.emit(IrInst::Const {
                                dst,
                                value: IrConst::Int(*mag, *neg, *it),
                            });
                        }
                        ConstVal::Float(v, ft) => {
                            self.emit(IrInst::Const {
                                dst,
                                value: IrConst::Float(*v, *ft),
                            });
                        }
                        ConstVal::Char(c) => {
                            self.emit(IrInst::Const {
                                dst,
                                value: IrConst::Char(*c),
                            });
                        }
                        ConstVal::Bool(b) => {
                            self.emit(IrInst::Const {
                                dst,
                                value: IrConst::Bool(*b),
                            });
                        }
                        ConstVal::InC => unreachable!("clang has given the value of `{name}`"),
                        ConstVal::StrView(_)
                        | ConstVal::Array { .. }
                        | ConstVal::ArrayRepeat { .. } => {
                            self.emit(IrInst::LoadPlace {
                                dst,
                                place: IrPlace::Const(cdef.name.clone()),
                            });
                        }
                    }
                    Some(dst)
                } else {
                    self.lower_function(name)
                }
            }

            ExprKind::Closure(closure) => match expected.map(Type::in_sum).filter(|ty| ty.as_closure().is_some()) {
                Some(ty) => self.lower_closure(closure, ty),
                None => self.lower_kept_closure(closure, expr.span),
            },

            ExprKind::List(elems) => self.lower_list_literal(elems, expected),
            ExprKind::ArrayRepeat { value, len } => self.lower_array_repeat(value, len.checked(), expected),
            ExprKind::Map(entries) => self.lower_map_literal(entries, expected),

            ExprKind::Unary { op, expr: inner } => self.lower_unary(*op, inner, expected, expr.span),

            ExprKind::Binary { left, op, right } => {
                self.lower_binary(left, *op, right, expected)
            }

            ExprKind::Cast { expr: inner, ty } => {
                let mut dummy = Vec::new();
                let dst_ty = resolve_type_for_ir(self.registry, ty, &mut dummy);
                let val = self.lower_expr(inner, inner.cast_expects(&dst_ty))?;
                let dst = self.new_local("_cast", dst_ty.clone());
                self.emit(IrInst::Cast {
                    dst,
                    val,
                    to: dst_ty,
                });
                Some(dst)
            }

            ExprKind::Range { .. } => None,

            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.push_scope();
                let Some(c) = self.lower_expr(cond, Some(&Type::Bool)) else {
                    self.pop_scope();
                    return None;
                };
                self.pop_scope();
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.terminate(IrTerm::Branch {
                    cond: c,
                    then_bb,
                    else_bb,
                });

                self.switch_to(then_bb);
                let t_val = self.lower_expr_move(then_expr, expected);
                let t_term = self.terminated;
                let t_end_bb = self.cur_bb;

                self.switch_to(else_bb);
                let e_val = self.lower_expr_move(else_expr, expected);
                let e_term = self.terminated;
                let e_end_bb = self.cur_bb;

                let res_ty = expected.cloned().unwrap_or(Type::Void);
                if t_term && e_term {
                    self.switch_to(merge_bb);
                    self.terminate(IrTerm::Unreachable);
                    return None;
                }

                // Two calls without a result.
                if t_val.is_none() && e_val.is_none() {
                    for (end, _) in [(t_end_bb, t_term), (e_end_bb, e_term)].iter().filter(|(_, term)| !term) {
                        self.switch_to(*end);
                        self.terminate(IrTerm::Jump(merge_bb));
                    }
                    self.switch_to(merge_bb);
                    return None;
                }

                let dst = self.new_local("_tern", res_ty.clone());
                if !t_term {
                    self.switch_to(t_end_bb);
                    if let Some(tv) = t_val {
                        let tc = self.coerce_if_needed(tv, &res_ty);
                        self.consume_temp(tc);
                        self.emit(IrInst::CopyLocal { dst, src: tc });
                    }
                    self.terminate(IrTerm::Jump(merge_bb));
                }
                if !e_term {
                    self.switch_to(e_end_bb);
                    if let Some(ev) = e_val {
                        let ec = self.coerce_if_needed(ev, &res_ty);
                        self.consume_temp(ec);
                        self.emit(IrInst::CopyLocal { dst, src: ec });
                    }
                    self.terminate(IrTerm::Jump(merge_bb));
                }
                self.switch_to(merge_bb);
                self.register_temp(dst);
                Some(dst)
            }

            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => self.lower_if(cond, then_branch, else_branch.as_deref(), expected, in_value_pos),

            ExprKind::When { scrutinee, arms } => {
                self.lower_when(scrutinee, arms, expected, in_value_pos)
            }

            ExprKind::Let { .. } => unreachable!("`lower_if` lowers the `let` of an `if`"),

            ExprKind::Call { callee, args } => self.lower_call(callee, args, expected),

            ExprKind::Field { object, field } => self.lower_field(object, field, expr.span),

            ExprKind::Index { object, index } => self.lower_index(object, index),

            // The checker took these out.
            ExprKind::TypeArgs { object, .. } => self.lower_expr(object, expected),

            ExprKind::Try(inner) => {
                let res_id = self.lower_expr_move(inner, None)?;
                let res_ty = self.locals[res_id].ty.clone();
                let Type::Fallible { ok, err } = res_ty.clone() else {
                    return Some(res_id);
                };
                let is_ok = self.new_local("_is_ok", Type::Bool);
                self.emit(IrInst::IsOk {
                    dst: is_ok,
                    res: res_id,
                    res_ty: res_ty.clone(),
                });
                let ok_bb = self.new_block();
                let err_bb = self.new_block();
                self.terminate(IrTerm::Branch {
                    cond: is_ok,
                    then_bb: ok_bb,
                    else_bb: err_bb,
                });

                self.switch_to(err_bb);
                self.consume_temp(res_id);
                let of_fn = self.error_type.clone();
                // The checker allows this for the lines of an example.
                let as_text = |to: &Type| (*to == Type::Str).then_some(Conversion::Shown);
                let conversion = of_fn.filter(|to| *to != *err).and_then(|to| self.registry.conversion(&err, &to).or_else(|| as_text(&to)));
                let err_val = self.new_local("_err", *err);
                self.emit(IrInst::UnwrapErr {
                    dst: err_val,
                    res: res_id,
                    res_ty: res_ty.clone(),
                });
                if let Some(conversion) = conversion {
                    self.fail_with(err_val, conversion, expr.span);
                } else {
                    let fn_res_ty = self.fn_result_type();
                    let out_err = self.new_local("_prop_err", fn_res_ty.clone());
                    self.emit(IrInst::MakeErr { dst: out_err, err: err_val, res_ty: fn_res_ty });
                    self.emit_cleanups_down_to(0);
                    self.terminate(IrTerm::Return(Some(out_err)));
                }

                self.switch_to(ok_bb);
                self.consume_temp(res_id);
                if *ok == Type::Void {
                    None
                } else {
                    let ok_val = self.new_local("_ok", *ok);
                    self.emit(IrInst::UnwrapOk {
                        dst: ok_val,
                        res: res_id,
                        res_ty,
                    });
                    self.register_temp(ok_val);
                    Some(ok_val)
                }
            }

            ExprKind::ElseValue { expr: inner, fallback } => {
                // The checker notes the type if the value is a pointer to a number, and the fallback a number.
                let types = self.registry.expr_types.get(&self.key);
                let number = types.and_then(|types| types.get(&expr.span)).cloned();
                self.lower_else_value(inner, fallback, number.as_ref().or(expected))
            }

            ExprKind::ElseBlock {
                expr: inner,
                binding,
                block,
            } => {
                let types = self.registry.expr_types.get(&self.key);
                let going_on = types.and_then(|types| types.get(&expr.span)).cloned();
                self.lower_else_block(inner, binding.as_ref(), block, going_on)
            }

            ExprKind::Block(block) => {
                let v = self.lower_block_stmts(block, expected, in_value_pos);
                if in_value_pos && let Some(id) = v {
                    self.register_temp(id);
                }
                v
            }
        }
    }

    fn lower_format_parts(&mut self, parts: &[FormatPart]) -> Vec<IrFormatPart> {
        let mut out = Vec::with_capacity(parts.len());
        for part in parts {
            match part {
                // Only a line break that isn't part of the text, as before the last `"""`.
                FormatPart::Text(text) if text.is_empty() => {}
                FormatPart::Text(text) => out.push(IrFormatPart::Text(text.clone())),
                FormatPart::Value { expr: value, spec } => {
                    if let Some(id) = self.lower_expr(value, None) {
                        out.push(IrFormatPart::Value(
                            id,
                            self.locals[id].ty.clone(),
                            spec.map(|(s, _)| s),
                        ));
                    }
                }
            }
        }
        out
    }

    /// Makes a new text of these parts one after the other. A part can call a function of the program that crashes,
    /// so the text has an owner from the start.
    fn lower_steps(&mut self, parts: Vec<IrFormatPart>, printed: Printed) -> LocalId {
        let made = self.new_text();
        let text = self.pointer_to_text(made);
        self.emit(IrInst::AddFormat { text, parts, printed });
        made
    }

    fn lower_format(&mut self, parts: &[FormatPart], expected: Option<&Type>) -> LocalId {
        let parts = self.lower_format_parts(parts);
        let dst = if has_steps(&parts) {
            self.lower_steps(parts, Printed::No)
        } else {
            let dst = self.new_local("_format", Type::Str);
            self.emit(IrInst::Format { dst, parts });
            self.register_temp(dst);
            dst
        };
        if !wants_view(expected) {
            return dst;
        }
        let view = self.new_local("_sview", Type::StrView);
        self.emit(IrInst::StrAsView {
            dst: view,
            str_val: dst,
            is_ref: false,
        });
        view
    }

    /// The type that the checker found for the text in quotes `expr`, if it isn't a `&str`: a `str` in `return "none"`,
    /// or a `&&str`. For a letter in quotes, a `u8` if it isn't a `char`.
    fn type_of_quoted(&self, expr: &Expr) -> Option<Type> {
        self.registry.expr_types.get(&self.key)?.get(&expr.span).cloned()
    }

    /// A `str` of its own with the text of `view`, for `str(view)` and for `"none"` where a `str` is needed.
    fn lower_own_text(&mut self, view: LocalId) -> LocalId {
        let dst = self.new_local("_str", Type::Str);
        self.emit(IrInst::StrFromView { dst, view });
        self.register_temp(dst);
        dst
    }

    fn lower_literal(&mut self, lit: &Literal, neg: bool, expected: Option<&Type>) -> LocalId {
        let unwrapped = match expected {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };
        match lit {
            Literal::Int { value, suffix } => {
                let it = if let Some(s) = suffix {
                    IntType::from_suffix(*s)
                } else if let Some(Type::Int(it)) = unwrapped {
                    *it
                } else {
                    IntType::I64
                };
                let dst = self.new_local("_i", Type::Int(it));
                self.emit(IrInst::Const {
                    dst,
                    value: IrConst::Int(*value, neg, it),
                });
                dst
            }
            Literal::Float { value, single, suffix } => {
                let ft = if let Some(s) = suffix {
                    FloatType::from_suffix(*s)
                } else if let Some(Type::Float(ft)) = unwrapped {
                    *ft
                } else {
                    FloatType::F64
                };
                let dst = self.new_local("_f", Type::Float(ft));
                let v = ft.of_literal(*value, *single, neg);
                self.emit(IrInst::Const {
                    dst,
                    value: IrConst::Float(v, ft),
                });
                dst
            }
            Literal::Char(c) if unwrapped == Some(&Type::Int(IntType::U8)) => {
                let dst = self.new_local("_i", Type::Int(IntType::U8));
                self.emit(IrInst::Const {
                    dst,
                    value: IrConst::Int(*c as u128, false, IntType::U8),
                });
                dst
            }
            Literal::Char(c) => {
                let dst = self.new_local("_ch", Type::Char);
                self.emit(IrInst::Const {
                    dst,
                    value: IrConst::Char(*c),
                });
                dst
            }
            Literal::Str(s) => {
                let dst = self.new_local("_s", Type::StrView);
                self.emit(IrInst::Const {
                    dst,
                    value: IrConst::StrView(s.clone()),
                });
                dst
            }
            Literal::Bool(b) => {
                let dst = self.new_local("_b", Type::Bool);
                self.emit(IrInst::Const {
                    dst,
                    value: IrConst::Bool(*b),
                });
                dst
            }
            Literal::None => {
                let opt_ty = match expected {
                    Some(t @ Type::Optional(_)) => t.clone(),
                    Some(other) if !other.is_error() && *other != Type::Unknown => {
                        Type::Optional(Box::new(other.clone()))
                    }
                    _ => Type::Optional(Box::new(Type::Unknown)),
                };
                let dst = self.new_local("_none", opt_ty.clone());
                self.emit(IrInst::MakeNone { dst, opt_ty });
                dst
            }
        }
    }

    fn eval_scalar_literal(
        &self,
        lit: &Literal,
        neg: bool,
        expected: Option<&Type>,
    ) -> Option<(Type, IrConst)> {
        match lit {
            Literal::Int { value, suffix } => {
                let it = if let Some(s) = suffix {
                    IntType::from_suffix(*s)
                } else if let Some(Type::Int(it)) = expected {
                    *it
                } else {
                    IntType::I64
                };
                Some((Type::Int(it), IrConst::Int(*value, neg, it)))
            }
            Literal::Float { value, single, suffix } => {
                let ft = if let Some(s) = suffix {
                    FloatType::from_suffix(*s)
                } else if let Some(Type::Float(ft)) = expected {
                    *ft
                } else {
                    FloatType::F64
                };
                Some((Type::Float(ft), IrConst::Float(ft.of_literal(*value, *single, neg), ft)))
            }
            Literal::Char(c) if expected == Some(&Type::Int(IntType::U8)) => {
                Some((Type::Int(IntType::U8), IrConst::Int(*c as u128, false, IntType::U8)))
            }
            Literal::Char(c) => Some((Type::Char, IrConst::Char(*c))),
            Literal::Str(s) => Some((Type::StrView, IrConst::StrView(s.clone()))),
            Literal::Bool(b) => Some((Type::Bool, IrConst::Bool(*b))),
            Literal::None => None,
        }
    }

    fn try_eval_scalar_const(
        &self,
        expr: &Expr,
        expected: Option<&Type>,
    ) -> Option<(Type, IrConst)> {
        if self.already_lowered(expr).is_some() || self.is_text_copy(expr) {
            return None;
        }
        let of_branches = match expected {
            None => self
                .registry
                .expr_types
                .get(&self.key)
                .and_then(|t| t.get(&expr.span)),
            Some(_) => None,
        };
        let expected = expected.or(of_branches);
        if let Some(et) = expected
            && !is_const_scalar_elem_ty(et)
        {
            return None;
        }
        match &expr.kind {
            ExprKind::Literal(Literal::Str(_)) if self.type_of_quoted(expr).is_some() => None,
            ExprKind::Literal(lit @ Literal::Char(_)) => {
                self.eval_scalar_literal(lit, false, self.type_of_quoted(expr).as_ref())
            }
            ExprKind::Literal(lit) => self.eval_scalar_literal(lit, false, expected),
            ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: inner,
            } => match &inner.kind {
                ExprKind::Literal(lit @ (Literal::Int { .. } | Literal::Float { .. })) => {
                    self.eval_scalar_literal(lit, true, expected)
                }
                ExprKind::Field { object, field } if field.name == "inf" => {
                    if let ExprKind::Ident(tname) = &object.kind
                        && self.lookup_var(tname).is_none()
                        && let Some(ft) = FloatType::from_name(tname)
                    {
                        Some((Type::Float(ft), IrConst::Float(f64::NEG_INFINITY, ft)))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            ExprKind::Field { object, field } => {
                let ExprKind::Ident(tname) = &object.kind else {
                    return None;
                };
                if self.lookup_var(tname).is_some() {
                    return None;
                }
                if let Some(it) = IntType::from_name(tname) {
                    let ty = Type::Int(it);
                    let val = match field.name.as_str() {
                        "min" => IrConst::NumericMin(ty.clone()),
                        "max" => IrConst::NumericMax(ty.clone()),
                        _ => return None,
                    };
                    return Some((ty, val));
                }
                if let Some(ft) = FloatType::from_name(tname) {
                    let ty = Type::Float(ft);
                    let val = match field.name.as_str() {
                        "min" => IrConst::NumericMin(ty.clone()),
                        "max" => IrConst::NumericMax(ty.clone()),
                        "inf" => IrConst::FloatInf(ft),
                        "nan" => IrConst::FloatNan(ft),
                        _ => return None,
                    };
                    return Some((ty, val));
                }
                None
            }
            ExprKind::Ident(name) => {
                if self.lookup_var(name).is_some() {
                    return None;
                }
                let cdef = self.registry.consts.get(name)?;
                match &cdef.value {
                    ConstVal::Int(mag, neg, it) => {
                        Some((Type::Int(*it), IrConst::Int(*mag, *neg, *it)))
                    }
                    ConstVal::Float(v, ft) => Some((Type::Float(*ft), IrConst::Float(*v, *ft))),
                    ConstVal::Char(c) => Some((Type::Char, IrConst::Char(*c))),
                    ConstVal::Bool(b) => Some((Type::Bool, IrConst::Bool(*b))),
                    ConstVal::StrView(s) => Some((Type::StrView, IrConst::StrView(s.clone()))),
                    ConstVal::Array { .. } | ConstVal::ArrayRepeat { .. } => None,
                    ConstVal::InC => unreachable!("clang has given the value of `{name}`"),
                }
            }
            _ => None,
        }
    }

    fn try_collect_scalar_consts(
        &self,
        elems: &[Expr],
        exp_elem: Option<&Type>,
    ) -> Option<(Type, Vec<IrConst>)> {
        if elems.is_empty() {
            return None;
        }
        if let Some(et) = exp_elem
            && !is_const_scalar_elem_ty(et)
        {
            return None;
        }
        let mut elem_ty: Option<Type> = exp_elem.cloned();
        let mut values = Vec::with_capacity(elems.len());
        for el in elems {
            let (ty, val) = self.try_eval_scalar_const(el, elem_ty.as_ref())?;
            if !is_const_scalar_elem_ty(&ty) {
                return None;
            }
            if let Some(et) = &elem_ty {
                if *et != ty {
                    return None;
                }
            } else {
                elem_ty = Some(ty);
            }
            values.push(val);
        }
        Some((elem_ty?, values))
    }

    fn lower_list_literal(&mut self, elems: &[Expr], expected: Option<&Type>) -> Option<LocalId> {
        let exp_array = match expected {
            Some(Type::Array(inner, len)) => Some((inner.as_ref().clone(), *len)),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::Array(inner, len) => Some((inner.as_ref().clone(), *len)),
                _ => None,
            },
            _ => None,
        };
        if let Some((ety, len)) = exp_array {
            return self.lower_array_literal(elems, ety, len);
        }

        let exp_elem = match expected {
            Some(Type::List(inner)) => Some(inner.as_ref().clone()),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::List(inner) => Some(inner.as_ref().clone()),
                _ => None,
            },
            _ => None,
        };

        if elems.is_empty() {
            let ety = exp_elem.unwrap_or(Type::Int(IntType::I64));
            let list_ty = Type::List(Box::new(ety.clone()));
            let dst = self.new_local("_list", list_ty);
            self.emit(IrInst::ListNew { dst, elem_ty: ety });
            self.register_temp(dst);
            return Some(dst);
        }

        if let Some((ety, values)) = self.try_collect_scalar_consts(elems, exp_elem.as_ref()) {
            let list_ty = Type::List(Box::new(ety.clone()));
            let dst = self.new_local("_list", list_ty);
            self.emit(IrInst::ListConst {
                dst,
                elem_ty: ety,
                values,
                fixed: false,
            });
            self.register_temp(dst);
            return Some(dst);
        }

        let mut lowered = Vec::with_capacity(elems.len());
        let mut elem_ty = exp_elem;
        for el in elems {
            let v = self.lower_expr_move(el, elem_ty.as_ref())?;
            if elem_ty.is_none() {
                elem_ty = Some(self.locals[v].ty.clone());
            }
            lowered.push(v);
        }
        let ety = elem_ty.unwrap_or(Type::Int(IntType::I64));
        let mut coerced = Vec::with_capacity(lowered.len());
        for v in lowered {
            let cv = self.coerce_if_needed(v, &ety);
            self.consume_temp(cv);
            coerced.push(cv);
        }
        let list_ty = Type::List(Box::new(ety.clone()));
        let dst = self.new_local("_list", list_ty);
        self.emit(IrInst::ListInit {
            dst,
            elem_ty: ety,
            elems: coerced,
        });
        self.register_temp(dst);
        Some(dst)
    }

    fn lower_array_literal(
        &mut self,
        elems: &[Expr],
        ety: Type,
        len: usize,
    ) -> Option<LocalId> {
        if !elems.is_empty()
            && elems.len() == len
            && let Some((const_ty, values)) = self.try_collect_scalar_consts(elems, Some(&ety))
            && const_ty == ety
        {
            let arr_ty = Type::Array(Box::new(ety.clone()), len);
            let dst = self.new_local("_arr", arr_ty);
            self.emit(IrInst::ArrayConst {
                dst,
                elem_ty: ety,
                len,
                values,
            });
            self.register_temp(dst);
            return Some(dst);
        }

        let mut lowered = Vec::with_capacity(elems.len());
        for el in elems {
            let v = self.lower_expr_move(el, Some(&ety))?;
            let cv = self.coerce_if_needed(v, &ety);
            lowered.push(cv);
        }
        for &cv in &lowered {
            self.consume_temp(cv);
        }
        let arr_ty = Type::Array(Box::new(ety.clone()), len);
        let dst = self.new_local("_arr", arr_ty);
        self.emit(IrInst::ArrayInit {
            dst,
            elem_ty: ety,
            elems: lowered,
        });
        self.register_temp(dst);
        Some(dst)
    }

    fn lower_array_repeat(
        &mut self,
        value: &Expr,
        len: usize,
        expected: Option<&Type>,
    ) -> Option<LocalId> {
        let exp_elem = match expected {
            Some(Type::Array(inner, _)) => Some(inner.as_ref().clone()),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::Array(inner, _) => Some(inner.as_ref().clone()),
                _ => None,
            },
            _ => None,
        };
        let v = self.lower_expr(value, exp_elem.as_ref())?;
        let ety = exp_elem.unwrap_or_else(|| self.locals[v].ty.clone());
        let cv = self.coerce_if_needed(v, &ety);
        let arr_ty = Type::Array(Box::new(ety.clone()), len);
        let dst = self.new_local("_arr", arr_ty);
        self.emit(IrInst::ArrayRepeat {
            dst,
            elem_ty: ety,
            val: cv,
            len,
        });
        // Its items can only be ones that are copied by themselves, but each copy can count.
        self.register_temp(dst);
        Some(dst)
    }

    fn lower_map_literal(
        &mut self,
        entries: &[(Expr, Expr)],
        expected: Option<&Type>,
    ) -> Option<LocalId> {
        let wanted = match expected {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };
        let (mut k_ty, mut v_ty) = match wanted {
            Some(Type::Map(k, v)) => (Some((**k).clone()), Some((**v).clone())),
            _ => (None, None),
        };
        let mut lowered = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            let ki = self.lower_expr_move(k, k_ty.as_ref())?;
            if k_ty.is_none() {
                k_ty = Some(self.locals[ki].ty.clone());
            }
            let vi = self.lower_expr_move(v, v_ty.as_ref())?;
            if v_ty.is_none() {
                v_ty = Some(self.locals[vi].ty.clone());
            }
            lowered.push((ki, vi));
        }
        let kt = k_ty.unwrap_or(Type::StrView);
        let vt = v_ty.unwrap_or(Type::Int(IntType::I64));
        let map_ty = Type::Map(Box::new(kt.clone()), Box::new(vt.clone()));
        let dst = self.new_local("_map", map_ty);
        self.emit(IrInst::MapNew {
            dst,
            key_ty: kt.clone(),
            val_ty: vt.clone(),
            entries: lowered.len(),
        });
        // Adding an entry can crash in a `key`. Then the map and the entries that aren't in it yet still have to be closed.
        self.register_temp(dst);
        for (ki, vi) in lowered {
            let kc = self.coerce_if_needed(ki, &kt);
            let vc = self.coerce_if_needed(vi, &vt);
            self.emit(IrInst::MapSet {
                map: IrPlace::Local(dst),
                auto_deref: false,
                key: kc,
                val: vc,
                key_ty: kt.clone(),
                val_ty: vt.clone(),
            });
            self.consume_temp(kc);
            self.consume_temp(vc);
        }
        Some(dst)
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        expected: Option<&Type>,
        at: Span,
    ) -> Option<LocalId> {
        match op {
            UnaryOp::Neg => {
                if let ExprKind::Literal(lit @ (Literal::Int { .. } | Literal::Float { .. })) =
                    &inner.kind
                {
                    return Some(self.lower_literal(lit, true, expected));
                }
                let val = self.lower_expr(inner, expected.map(Type::in_sum))?;
                let ty = self.locals[val].ty.clone();
                let dst = self.new_local("_neg", ty);
                self.emit(IrInst::Unary {
                    dst,
                    op: UnaryOp::Neg,
                    val,
                    at,
                });
                Some(dst)
            }
            UnaryOp::Not => {
                let val = self.lower_expr(inner, Some(&Type::Bool))?;
                let dst = self.new_local("_not", Type::Bool);
                self.emit(IrInst::Unary {
                    dst,
                    op: UnaryOp::Not,
                    val,                    at: Span::default(),
                });
                Some(dst)
            }
            UnaryOp::BitNot => {
                let val = self.lower_expr(inner, expected.map(Type::in_sum))?;
                let ty = self.locals[val].ty.clone();
                let dst = self.new_local("_bnot", ty);
                self.emit(IrInst::Unary {
                    dst,
                    op: UnaryOp::BitNot,
                    val,                    at: Span::default(),
                });
                Some(dst)
            }
            UnaryOp::Deref => {
                let val = self.lower_expr(inner, None)?;
                let pointee = match &self.locals[val].ty {
                    Type::StrView => return Some(self.text_behind(val)),
                    Type::Ref { inner, .. } => (**inner).clone(),
                    other => other.clone(),
                };
                let dst = self.new_local("_deref", pointee);
                self.emit(IrInst::LoadPlace {
                    dst,
                    place: IrPlace::Deref(val),
                });
                Some(dst)
            }
            UnaryOp::Ref | UnaryOp::RefMut => {
                let mutable = op == UnaryOp::RefMut;
                let (place, place_ty) = match pointee_expected(inner, expected) {
                    Some(ty) => {
                        let made = self.lower_expr(inner, Some(&ty))?;
                        (IrPlace::Local(made), self.locals[made].ty.clone())
                    }
                    None => {
                        let (place, ty, _) = self.lower_place_with_ty(inner)?;
                        (place, ty)
                    }
                };
                if !mutable && place_ty == Type::Str {
                    let str_val = match place {
                        IrPlace::Local(id) => id,
                        other => {
                            let tmp = self.new_local("_str_tmp", Type::Str);
                            self.emit(IrInst::LoadPlace {
                                dst: tmp,
                                place: other,
                            });
                            tmp
                        }
                    };
                    let dst = self.new_local("_sview", Type::StrView);
                    self.emit(IrInst::StrAsView {
                        dst,
                        str_val,
                        is_ref: false,
                    });
                    return Some(dst);
                }
                let ptr_ty = Type::Ref {
                    mutable,
                    inner: Box::new(place_ty),
                };
                let dst = self.new_local("_ref", ptr_ty);
                self.emit(IrInst::AddrOf {
                    dst,
                    place,
                    mutable,
                });
                Some(dst)
            }
        }
    }

    /// Follows a pointer to a pointer until at most one pointer is left: `&&&[T]` gives `&[T]`. Most
    /// instructions follow one pointer by themselves.
    fn value_behind_pointers(&mut self, mut val: LocalId) -> LocalId {
        while let Type::Ref { inner, .. } = &self.locals[val].ty
            && matches!(**inner, Type::Ref { .. })
        {
            let next = self.new_local("_deref", (**inner).clone());
            self.emit(IrInst::LoadPlace {
                dst: next,
                place: IrPlace::Deref(val),
            });
            val = next;
        }
        val
    }

    /// `data.read_u32_le(at)` and `data.write_u32_le(at, n)`.
    fn lower_number_op(
        &mut self,
        op: NumberOp,
        data: IrPlace,
        auto_deref: bool,
        data_ty: Type,
        args: &[CallArg],
    ) -> Option<LocalId> {
        let (first, at) = (&args[0].value, args[0].value.span);
        let index = self.lower_index_value(first)?;
        let bounds_elided = match (&data_ty, &first.kind) {
            (Type::Array(_, len), ExprKind::Literal(Literal::Int { value, .. })) => {
                *len >= op.bytes() && *value <= (len - op.bytes()) as u128
            }
            _ => false,
        } || place_root_local(&data).is_some_and(|id| self.is_checked_before(id, first, op.bytes()));
        let number = Type::Int(op.number);
        if !op.writes {
            let dst = self.new_local("_number", number);
            self.emit(IrInst::ReadNumber { dst, op, data, auto_deref, data_ty, index, bounds_elided, at });
            return Some(dst);
        }
        let given = self.lower_expr(&args[1].value, Some(&number))?;
        let val = self.coerce_if_needed(given, &number);
        self.emit(IrInst::WriteNumber { op, data, auto_deref, data_ty, index, val, bounds_elided, at });
        None
    }

    /// Like `value_behind_pointers`, for a place.
    fn place_behind_pointers(&mut self, mut place: IrPlace, mut ty: Type) -> (IrPlace, Type) {
        while let Type::Ref { inner, .. } = &ty
            && matches!(**inner, Type::Ref { .. })
        {
            let next = (**inner).clone();
            let pointer = self.new_local("_mref", ty);
            self.emit(IrInst::LoadPlace { dst: pointer, place });
            place = IrPlace::Deref(pointer);
            ty = next;
        }
        (place, ty)
    }

    /// Points `dst` at the value inside the optional at `place`, which isn't `none`.
    fn point_at_some(&mut self, dst: LocalId, place: IrPlace, opt_ty: Type, mutable: bool) {
        self.emit(if is_nullable_pointer(&opt_ty) {
            // The optional is the pointer itself, so its own address is the one to use.
            IrInst::AddrOf { dst, place, mutable }
        } else {
            IrInst::UnwrapSomeRef {
                dst,
                place,
                opt_ty,
                mutable,
            }
        });
    }

    /// A `&str` for the text in `text`, which stays where it is.
    fn view_of_text(&mut self, text: LocalId) -> LocalId {
        let dst = self.new_local("_sview", Type::StrView);
        self.emit(IrInst::StrAsView {
            dst,
            str_val: text,
            is_ref: false,
        });
        dst
    }

    /// The `str` that a `&str` points at, for `*x`. It is only read, so it is never dropped.
    fn text_behind(&mut self, view: LocalId) -> LocalId {
        let dst = self.new_local("_deref", Type::Str);
        self.emit(IrInst::ViewAsStr { dst, view });
        dst
    }

    fn lower_binary(
        &mut self,
        left: &Expr,
        op: BinaryOp,
        right: &Expr,
        expected: Option<&Type>,
    ) -> Option<LocalId> {
        // Short-circuiting `&&` and `||`.
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let needs_branch = std::mem::take(&mut self.needs_branch) || self.steps_of_both(left, right, true, &mut Vec::new()).is_none();
            self.needs_branch = needs_branch && is_logic(left);
            let l = self.lower_expr(left, Some(&Type::Bool))?;
            if !needs_branch {
                let r = self.lower_expr(right, Some(&Type::Bool))?;
                let dst = self.new_local("_logic", Type::Bool);
                let op = if op == BinaryOp::And { BinaryOp::BitAnd } else { BinaryOp::BitOr };
                self.emit(IrInst::Binary { dst, op, left: l, right: r, at: Span::default() });
                return Some(dst);
            }
            let rhs_bb = self.new_block();
            let short_bb = self.new_block();
            let merge_bb = self.new_block();
            let dst = self.new_local("_logic", Type::Bool);

            if op == BinaryOp::And {
                self.terminate(IrTerm::Branch {
                    cond: l,
                    then_bb: rhs_bb,
                    else_bb: short_bb,
                });
            } else {
                self.terminate(IrTerm::Branch {
                    cond: l,
                    then_bb: short_bb,
                    else_bb: rhs_bb,
                });
            }

            self.switch_to(short_bb);
            self.emit(IrInst::Const {
                dst,
                value: IrConst::Bool(op == BinaryOp::Or),
            });
            self.terminate(IrTerm::Jump(merge_bb));

            self.switch_to(rhs_bb);
            self.push_scope();
            self.needs_branch = is_logic(right);
            if let Some(r) = self.lower_expr(right, Some(&Type::Bool)) {
                self.emit(IrInst::CopyLocal { dst, src: r });
                self.pop_scope();
                self.terminate(IrTerm::Jump(merge_bb));
            } else {
                self.pop_scope();
            }
            self.needs_branch = false;
            self.switch_to(merge_bb);
            return Some(dst);
        }

        let is_arith = matches!(
            op,
            BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr
        );
        let left_exp = if is_arith { expected.map(Type::in_sum) } else { None };
        let (l, r) = if left_exp.is_none()
            && (is_untyped_num(left) || matches!(left.kind, ExprKind::Literal(Literal::None)))
            && !is_untyped_num(right)
        {
            let r = self.lower_expr(right, None)?;
            let rty = self.locals[r].ty.clone();
            let l = self.lower_expr(left, Some(&rty))?;
            (l, r)
        } else {
            if matches!(op, BinaryOp::Eq | BinaryOp::NotEq) && !self.registry.own_equals.is_empty() {
                return self.lower_equality(left, op, right);
            }
            let l = self.lower_expr(left, left_exp)?;
            let lty = self.locals[l].ty.clone();
            let r = self.lower_expr(right, like_the_left(&lty, right))?;
            (l, r)
        };
        Some(self.lower_binary_op(l, op, r, operator_between(left, right)))
    }

    /// How many steps it takes to calculate both sides of an `&&` or `||` without a branch. `None` if the right side can crash
    /// or do something, or costs too much when the left one was already enough. Clang moves what the right side needs behind
    /// the branch too, and then it can't work on many items of a list at once (a step of life: 104 -> 21 M cycles).
    ///
    /// The limits are measured: `x == 77 && (y == 5 || z == 7)` takes 1.7 times as long without a branch if `x` is hardly ever 77.
    fn steps_of_both<'e>(&self, left: &'e Expr, right: &'e Expr, is_first: bool, variables: &mut Vec<&'e str>) -> Option<usize> {
        let first = self.steps(left, is_first, variables)?;
        let known = variables.len();
        let second = self.steps(right, false, variables)?;
        (second <= 2 && first + second <= 5 && variables.len() <= known + 1).then_some(first + second)
    }

    /// The same for one part of the condition. The first one is always calculated, so it can be anything.
    fn steps<'e>(&self, expr: &'e Expr, is_first: bool, variables: &mut Vec<&'e str>) -> Option<usize> {
        use BinaryOp::{And, BitAnd, BitOr, BitXor, Eq, Gt, GtEq, Lt, LtEq, NotEq, Or};
        match &expr.kind {
            ExprKind::Binary { left, op: And | Or, right } => return self.steps_of_both(left, right, is_first, variables),
            ExprKind::Binary { left, op: Eq | NotEq | Lt | LtEq | Gt | GtEq | BitAnd | BitOr | BitXor, right } => {
                return Some(1 + self.steps(left, is_first, variables)? + self.steps(right, is_first, variables)?);
            }
            ExprKind::Unary { op: UnaryOp::Not, expr } => return self.steps(expr, is_first, variables),
            ExprKind::Literal(Literal::Int { .. } | Literal::Float { .. } | Literal::Char(_) | Literal::Bool(_)) => return Some(0),
            ExprKind::Ident(name) => match self.lookup_var(name) {
                // x86-64 has no instruction that compares two pairs of 64-bit numbers. Clang takes six others and expects
                // them to be fast, but then counting such numbers takes twice as long as with a branch.
                Some((id, _)) if cfg!(target_arch = "x86_64") && matches!(self.locals[id].ty, Type::Int(int) if int.bits() >= 64) => {
                    return None;
                }
                Some((id, _)) if matches!(self.locals[id].ty, Type::Bool | Type::Char | Type::Int(_) | Type::Float(_)) => {
                    if !variables.contains(&name.as_str()) {
                        variables.push(name);
                    }
                    return Some(0);
                }
                // Comparing two texts or lists is a call.
                None => {
                    use ConstVal::{Bool, Char, Float, Int};
                    let value = self.registry.consts.get(name).map(|def| &def.value);
                    if matches!(value, Some(Int(..) | Float(..) | Char(_) | Bool(_))) {
                        return Some(0);
                    }
                }
                _ => {}
            },
            _ if is_untyped_num(expr) => return Some(0),
            _ => {}
        }
        is_first.then_some(0)
    }

    /// Whether `sums` only add to numbers of 64 bits, and `cond` compares bytes: `if x >= 1 && y < 50 { count += 1 }` with
    /// two `u8`. Without a branch, clang does that for many items of a list at once. x86-64 has no fast way to make each byte
    /// 8 times as wide, so it takes 1.2 to 1.8 times as long as with a branch. With a `u16` it is faster without one.
    fn counts_bytes(&self, cond: &Expr, sums: &[Stmt]) -> bool {
        let bits_of = |expr: &Expr| match &expr.kind {
            ExprKind::Ident(name) => match self.locals[self.lookup_var(name)?.0].ty {
                Type::Int(int) => Some(int.bits()),
                _ => None,
            },
            _ => None,
        };
        let is_wide_sum = |stmt: &Stmt| match &stmt.kind {
            StmtKind::Assign { target, op: AssignOp::AddAssign | AssignOp::SubAssign, .. } => bits_of(target) >= Some(64),
            _ => false,
        };
        if cfg!(not(target_arch = "x86_64")) || !is_logic(cond) || sums.is_empty() || !sums.iter().all(is_wide_sum) {
            return false;
        }
        let mut open = vec![cond];
        while let Some(expr) = open.pop() {
            match &expr.kind {
                ExprKind::Binary { left, right, .. } => open.extend([&**left, &**right]),
                ExprKind::Unary { expr, .. } => open.push(expr),
                _ if bits_of(expr) == Some(8) => return true,
                _ => {}
            }
        }
        false
    }

    /// The same for a condition that isn't in the `if` itself: `count += (x >= 1 && y < 50) ? 1 : 0`, or `let hit = x >= 1 && y < 50`
    /// with `if hit { count += 1 }` as the next statement.
    fn counts_bytes_later(&self, stmt: &Stmt, rest: &[Stmt]) -> bool {
        match (&stmt.kind, rest) {
            (StmtKind::Assign { value, .. }, _) => match &value.kind {
                ExprKind::Ternary { cond, .. } | ExprKind::Cast { expr: cond, .. } => {
                    self.counts_bytes(cond, std::slice::from_ref(stmt))
                }
                _ => false,
            },
            (StmtKind::Let { name, value, .. }, [Stmt { kind: StmtKind::Expr { expr, .. }, .. }, ..]) => match &expr.kind {
                ExprKind::If { cond, then_branch, else_branch: None } => {
                    matches!(&cond.kind, ExprKind::Ident(hit) if *hit == name.name) && self.counts_bytes(value, &then_branch.stmts)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Like `lower_binary`, for `==` and `!=` in a program that has an `equals`. The `equals` gets
    /// pointers to the values themselves, and not to copies.
    fn lower_equality(&mut self, left: &Expr, op: BinaryOp, right: &Expr) -> Option<LocalId> {
        let (l, l_pointer) = self.lower_compared(left, None)?;
        let ty = match (&self.locals[l].ty, l_pointer) {
            (Type::Ref { inner, .. }, true) => (**inner).clone(),
            (ty, _) => ty.clone(),
        };
        let (r, r_pointer) = self.lower_compared(right, like_the_left(&ty, right))?;
        let (l, ty) = match &self.locals[r].ty {
            // `none == x` only gets its type from the right side.
            Type::Ref { inner, .. } if r_pointer && has_unknown_ty(&ty) => {
                let ty = (**inner).clone();
                (self.coerce_if_needed(l, &ty), ty)
            }
            _ => (l, ty),
        };
        if !l_pointer && !r_pointer {
            return Some(self.lower_binary_op(l, op, r, Span::default()));
        }
        let mut pointer_to = |value: LocalId, is_pointer: bool| {
            if is_pointer {
                return value;
            }
            let dst = self.new_local("_cmp_ref", Type::make_ref(false, self.locals[value].ty.clone()));
            self.emit(IrInst::AddrOf {
                dst,
                place: IrPlace::Local(value),
                mutable: false,
            });
            dst
        };
        let (left, right) = (pointer_to(l, l_pointer), pointer_to(r, r_pointer));
        let dst = self.new_local("_bin", Type::Bool);
        self.emit(IrInst::EqBehind {
            dst,
            negated: op == BinaryOp::NotEq,
            left,
            right,
            ty,
        });
        Some(dst)
    }

    /// One side of a comparison. True means that the local is a pointer to the value.
    fn lower_compared(&mut self, expr: &Expr, expected: Option<&Type>) -> Option<(LocalId, bool)> {
        if !is_place_expr(expr) {
            return Some((self.lower_expr(expr, expected)?, false));
        }
        let (place, ty, _) = self.lower_place_with_ty(expr)?;
        // Copying a pointer doesn't copy the value, so `equals` still gets the value itself.
        let by_equals = !matches!(ty, Type::Ref { .. }) && self.registry.compares_by_equals(&ty);
        if let (IrPlace::Local(id), false) = (&place, by_equals) {
            return Some((*id, false));
        }
        if by_equals {
            let dst = self.new_local("_cmp_ref", Type::make_ref(false, ty));
            self.emit(IrInst::AddrOf {
                dst,
                place,
                mutable: false,
            });
            return Some((dst, true));
        }
        let dst = self.new_local("_load", ty);
        self.emit(IrInst::LoadPlace { dst, place });
        Some((dst, false))
    }

    fn lower_binary_op(&mut self, l: LocalId, op: BinaryOp, r: LocalId, at: Span) -> LocalId {
        let out_ty = match op {
            BinaryOp::Eq
            | BinaryOp::NotEq
            | BinaryOp::Lt
            | BinaryOp::LtEq
            | BinaryOp::Gt
            | BinaryOp::GtEq => Type::Bool,
            _ => self.locals[l].ty.clone(),
        };
        let (l, r) = match (&self.locals[l].ty, &self.locals[r].ty) {
            (Type::Str, Type::StrView) => (self.view_of_text(l), r),
            (Type::StrView, Type::Str) => (l, self.view_of_text(r)),
            // Bytes are compared as text is, also with `<`.
            (a, b) if *a == bytes_view() && a == b => (self.lower_bytes_as_text(l), self.lower_bytes_as_text(r)),
            _ => (l, r),
        };
        let dst = self.new_local("_bin", out_ty);
        self.emit(IrInst::Binary {
            dst,
            op,
            left: l,
            right: r,
            at,
        });
        dst
    }

    fn lower_if(
        &mut self,
        cond: &Expr,
        then_branch: &Block,
        else_branch: Option<&ElseBranch>,
        expected: Option<&Type>,
        in_value_pos: bool,
    ) -> Option<LocalId> {
        self.push_scope();
        let other = |me: &mut Self| {
            let value = match else_branch {
                Some(ElseBranch::Block(b) | ElseBranch::Named(_, b)) => me.lower_block_stmts(b, expected, in_value_pos),
                Some(ElseBranch::If(nested)) => me.lower_expr_with_mode(nested, expected, in_value_pos),
                None => None,
            };
            (value, me.terminated, me.cur_bb)
        };
        let (then, other, merge_bb) = if let ExprKind::Let { name, ty, value, .. } = &cond.kind {
            let mut of_else = None;
            let empty = self.flag_of_variable(value, |_| true);
            let (error, closes) = match else_branch {
                Some(ElseBranch::Named(name, _)) => (Some(name), Closes::AfterElse),
                _ => (None, Closes::BeforeElse),
            };
            let found = self.lower_or_else(value, error, closes, |me| {
                if let Some(flag) = empty {
                    me.emit(IrInst::SetFlag { flag, active: true });
                }
                me.push_scope();
                let (value, is_over, end) = other(me);
                // The value goes on to what comes after the `if`.
                if let Some(value) = value.filter(|_| !is_over) {
                    me.consume_temp(value);
                }
                me.pop_scope();
                of_else = Some((value, is_over, end));
            });
            // In this version of a generic function, `value` can fail but gives nothing, or it can't fail.
            let gives_nothing = found.is_none() && of_else.is_some();
            if found.is_none() && !gives_nothing {
                self.pop_scope();
                return None;
            }
            self.push_scope();
            if let Some(found) = found {
                let mut dummy_diag = Vec::new();
                let annotated = ty.as_ref().map(|t| resolve_type_for_ir(self.registry, t, &mut dummy_diag));
                let ty = annotated.unwrap_or_else(|| self.locals[found].ty.clone());
                let variable = self.keep_value(name, ty, found);
                self.add_variable(name, variable);
            }
            let value = self.lower_block_stmts(then_branch, expected, in_value_pos);
            self.pop_scope();
            self.pop_scope();
            let never = (None, true, self.cur_bb);
            ((value, self.terminated, self.cur_bb), of_else.unwrap_or(never), self.new_block())
        } else {
            self.needs_branch = else_branch.is_none() && self.counts_bytes(cond, &then_branch.stmts);
            let Some(c) = self.lower_expr(cond, Some(&Type::Bool)) else {
                self.pop_scope();
                return None;
            };
            self.pop_scope();
            let then_bb = self.new_block();
            let else_bb = self.new_block();
            let merge_bb = self.new_block();
            self.terminate(IrTerm::Branch {
                cond: c,
                then_bb,
                else_bb,
            });
            self.switch_to(then_bb);
            let value = self.lower_block_stmts(then_branch, expected, in_value_pos);
            let then = (value, self.terminated, self.cur_bb);
            self.switch_to(else_bb);
            (then, other(self), merge_bb)
        };
        let (t_val, t_term, t_end) = then;
        let (e_val, e_term, e_end) = other;

        if t_term && e_term {
            self.switch_to(merge_bb);
            self.terminate(IrTerm::Unreachable);
            return None;
        }

        if in_value_pos {
            let res_ty = expected.cloned().unwrap_or(Type::Void);
            let dst = self.new_local("_if", res_ty.clone());
            if !t_term {
                self.switch_to(t_end);
                if let Some(tv) = t_val {
                    let tc = self.coerce_if_needed(tv, &res_ty);
                    self.consume_temp(tc);
                    self.emit(IrInst::CopyLocal { dst, src: tc });
                }
                self.terminate(IrTerm::Jump(merge_bb));
            }
            if !e_term {
                self.switch_to(e_end);
                if let Some(ev) = e_val {
                    let ec = self.coerce_if_needed(ev, &res_ty);
                    self.consume_temp(ec);
                    self.emit(IrInst::CopyLocal { dst, src: ec });
                }
                self.terminate(IrTerm::Jump(merge_bb));
            }
            self.switch_to(merge_bb);
            self.register_temp(dst);
            Some(dst)
        } else {
            if !t_term {
                self.switch_to(t_end);
                self.terminate(IrTerm::Jump(merge_bb));
            }
            if !e_term {
                self.switch_to(e_end);
                self.terminate(IrTerm::Jump(merge_bb));
            }
            self.switch_to(merge_bb);
            None
        }
    }

    fn lower_when(
        &mut self,
        scrutinee: &Expr,
        arms: &[WhenArm],
        expected: Option<&Type>,
        in_value_pos: bool,
    ) -> Option<LocalId> {
        let variable = match &scrutinee.kind {
            ExprKind::Ident(name) => self.lookup_var(name),
            _ => None,
        };
        let scr_moves = variable.is_some_and(|(id, _)| match &self.locals[id].ty {
            Type::Enum(ename) => arms.iter().any(|arm| self.takes(arm, ename)),
            _ => false,
        });
        let scr_id = if scr_moves {
            self.lower_expr_move(scrutinee, None)?
        } else {
            self.lower_expr(scrutinee, None)?
        };
        let scr_id = self.behind_optional_pointer(scr_id);
        let has_values = || arms.iter().flat_map(WhenArm::patterns).any(|p| match p {
            Pattern::Literal { lit, .. } => *lit != Literal::None,
            Pattern::Range { .. } => true,
            _ => p.constant().is_some_and(|name| self.registry.consts.contains_key(name)),
        });
        let scr_id = match self.locals[scr_id].ty.clone() {
            Type::Optional(inner) if has_values() => self.optional_to_compare(scr_id, *inner),
            _ => self.value_to_compare(scr_id),
        };
        let scr_ty = self.locals[scr_id].ty.clone();
        let merge_bb = self.new_block();

        let (enum_name, is_ref, is_mut_ref) = match &scr_ty {
            Type::Enum(n) => (Some(n.clone()), false, false),
            Type::Ref { mutable, inner } => match inner.as_ref() {
                Type::Enum(n) => (Some(n.clone()), true, *mutable),
                _ => (None, true, *mutable),
            },
            _ => (None, false, false),
        };

        // An arm that takes nothing out of a variable or a field leaves the value there.
        let mut come_back = None;
        if scr_moves {
            come_back = variable.and_then(|(_, flag)| flag).map(|flag| (flag, true));
        } else if let Some((local, path)) = self.moved_field(scrutinee) {
            come_back = self.moved_parts.known_flag(local, &path).map(|flag| (flag, false));
        }

        // The value to compare with, for a literal and for a constant.
        let consts = &self.registry.consts;
        let value_in = |pattern: &Pattern| match pattern {
            Pattern::Literal { neg, lit, .. } => Some((*neg, lit.clone())),
            _ if enum_name.is_none() => consts.get(pattern.constant()?)?.value.as_literal(),
            _ => None,
        };
        let values: Vec<Option<(bool, Literal)>> = arms.iter().flat_map(WhenArm::patterns).map(value_in).collect();

        // Enum or integer switch uses `SwitchTag`; float/string/optional uses sequential `if` chain.
        let use_switch = enum_name.is_some() || scr_ty.is_int() || scr_ty == Type::Bool || scr_ty == Type::Char;

        let mut arm_bbs = Vec::with_capacity(arms.len());
        // Where each value of an arm goes: to a block that sets the arm's variables first, if its values
        // set them differently.
        let mut entries: Vec<Vec<BlockId>> = Vec::with_capacity(arms.len());
        for arm in arms {
            let body = self.new_block();
            arm_bbs.push(body);
            let has_names = arm.patterns().any(|p| matches!(p, Pattern::Variant { bindings, .. } if !bindings.is_empty()));
            entries.push(if arm.others.is_empty() || !has_names {
                vec![body; 1 + arm.others.len()]
            } else {
                arm.patterns().map(|_| self.new_block()).collect()
            });
        }
        let unreachable_bb = self.new_block();

        if use_switch {
            let tag_local = if let Some(ename) = &enum_name {
                let t = self.new_local("_tag", Type::Int(IntType::I32));
                self.emit(IrInst::EnumTag {
                    dst: t,
                    scrutinee: scr_id,
                    enum_name: ename.clone(),
                    is_ref,
                });
                t
            } else {
                scr_id
            };

            let mut cases = Vec::new();
            let mut default_bb = unreachable_bb;
            let mut covered = Covered::default();
            for ((pattern, value), &bb) in
                arms.iter().flat_map(WhenArm::patterns).zip(&values).zip(entries.iter().flatten())
            {
                if let Some(ends) = arm_numbers::ends_of(pattern, &scr_ty, consts) {
                    if !covered.add(ends, pattern.span()).is_empty() {
                        let [first, last] = [ends.0, ends.1].map(|order| arm_numbers::as_number(order, &scr_ty));
                        cases.push((Case { first, last }, bb));
                    }
                    continue;
                }
                if let Some((_, Literal::Bool(value))) = value {
                    cases.push((Case::one(i128::from(*value)), bb));
                    continue;
                }
                match pattern {
                    // The arms after it never run, as with texts.
                    Pattern::Wildcard(_) => {
                        default_bb = bb;
                        break;
                    }
                    Pattern::Variant { name, .. } => {
                        if let Some(ename) = &enum_name
                            && let Some(edef) = self.registry.enums.get(ename)
                            && let Some(vidx) = edef.variants.iter().position(|v| v.name == name.name)
                        {
                            cases.push((Case::one(vidx as i128), bb));
                        }
                    }
                    Pattern::Literal { .. } | Pattern::Range { .. } => unreachable!("it has a value"),
                }
            }
            if default_bb == unreachable_bb
                && covered.is_all(&scr_ty)
                && let Some(&(_, last)) = cases.last()
            {
                // Nothing else is left after the other arms, so the last one needs no question.
                cases.retain(|(_, bb)| *bb != last);
                default_bb = last;
            }
            self.terminate(IrTerm::SwitchTag {
                scrutinee: tag_local,
                cases,
                default_bb,
            });
        } else {
            // Sequential comparison dispatch for floats, strings, optionals.
            let patterns = arms.iter().flat_map(WhenArm::patterns).zip(&values);
            for ((pattern, value), &arm_bb) in patterns.zip(entries.iter().flatten()) {
                match (pattern, value) {
                    (Pattern::Wildcard(_), _) => {
                        self.terminate(IrTerm::Jump(arm_bb));
                        break;
                    }
                    (_, Some((neg, lit))) => {
                        let next_test_bb = self.new_block();
                        let cond = if matches!(lit, Literal::None) {
                            let is_some = self.new_local("_is_some", Type::Bool);
                            self.emit(IrInst::IsSome {
                                dst: is_some,
                                opt: scr_id,
                                opt_ty: scr_ty.clone(),
                            });
                            let is_none = self.new_local("_is_none", Type::Bool);
                            self.emit(IrInst::Unary {
                                dst: is_none,
                                op: UnaryOp::Not,
                                val: is_some,                                at: Span::default(),
                            });
                            is_none
                        } else {
                            let lit_id = self.lower_literal(lit, *neg, Some(&scr_ty));
                            let coerced_lit = self.coerce_if_needed(lit_id, &scr_ty);
                            let eq = self.new_local("_peq", Type::Bool);
                            self.emit(IrInst::Binary {
                                dst: eq,
                                op: BinaryOp::Eq,
                                left: scr_id,
                                right: coerced_lit,                                at: Span::default(),
                            });
                            eq
                        };
                        self.terminate(IrTerm::Branch {
                            cond,
                            then_bb: arm_bb,
                            else_bb: next_test_bb,
                        });
                        self.switch_to(next_test_bb);
                    }
                    (Pattern::Range { .. }, None) => self.lower_range_test(pattern, scr_id, arm_bb),
                    (_, None) => self.terminate(IrTerm::Jump(arm_bb)),
                }
            }
            if !self.terminated {
                self.terminate(IrTerm::Jump(unreachable_bb));
            }
        }

        self.switch_to(unreachable_bb);
        self.terminate(IrTerm::Unreachable);

        let mut arm_results: Vec<(BlockId, Option<LocalId>, bool)> = Vec::new();
        for ((arm, &bb), entries) in arms.iter().zip(&arm_bbs).zip(&entries) {
            self.push_scope();
            let leaves = !is_ref && enum_name.as_ref().is_some_and(|name| !self.takes(arm, name));

            // The names in `A(n) | B(n)` are the same variables, filled in differently for each side. A
            // `_` only stands for a value in one of them, so its flag is off when another one matches.
            let mut variables: Vec<(&str, Type, bool)> = Vec::new();
            // The variables close in the reverse of the order in which they are made, also in a crash. So each `_` goes
            // between the names of its own side: `A(_, n) | B(_, n)` closes `n` before the `_`, like two separate arms.
            let mut order: Vec<usize> = Vec::new();
            let mut sides = Vec::new();
            for pattern in arm.patterns() {
                let Pattern::Variant { name, bindings, .. } = pattern else { continue };
                let Some(edef) = enum_name.as_ref().and_then(|n| self.registry.enums.get(n)) else { continue };
                let Some(variant) = edef.variants.iter().position(|v| v.name == name.name) else { continue };
                let (known, mut next) = (variables.len(), 0);
                let mut side = Vec::new();
                for (field, (b, (_, ty, _))) in bindings.iter().zip(&edef.variants[variant].fields).enumerate() {
                    if leaves && b.name == "_" {
                        continue;
                    }
                    let is_borrowed = is_ref && (is_mut_ref || !self.registry.copies_item(ty, b.span));
                    let number = variables[..known].iter().position(|(name, ..)| *name == b.name && b.name != "_");
                    let number = number.unwrap_or_else(|| {
                        let bind_ty = if is_borrowed { Type::make_ref(is_mut_ref, ty.clone()) } else { ty.clone() };
                        let closes = !is_borrowed && self.needs_drop(&bind_ty);
                        variables.push((&b.name, bind_ty, closes));
                        order.insert(next, variables.len() - 1);
                        variables.len() - 1
                    });
                    next = order.iter().take_while(|other| **other != number).count() + 1;
                    side.push((variant, field, ty, is_borrowed, number));
                }
                sides.push(side);
            }
            let mut made = vec![(0, None); variables.len()];
            for number in order {
                let (name, ty, closes) = &variables[number];
                let local = self.new_local(*name, ty.clone());
                let flag = closes.then(|| self.new_local(format!("_drop_{name}"), Type::Bool));
                let scope = self.scopes.last_mut().unwrap();
                scope.vars.insert(name.to_string(), (local, flag));
                if flag.is_some() {
                    scope.drops.push((local, flag));
                }
                made[number] = (local, flag);
            }
            let bound = |(variant, field, ty, is_borrowed, number): (usize, usize, &Type, bool, usize)| {
                let (local, flag) = made[number];
                BoundField { variant, field, ty: ty.clone(), is_borrowed, local, flag }
            };
            let fields: Vec<Vec<BoundField>> = sides.into_iter().map(|side| side.into_iter().map(bound).collect()).collect();
            let flags: Vec<LocalId> = fields.iter().flatten().filter_map(|f| f.flag).collect();
            for (side, &entry) in fields.iter().zip(entries) {
                self.switch_to(entry);
                // When moving non-copy payload out of an owned enum, mark the scrutinee temp consumed
                // so ownership transfers to the extracted payload bindings instead of double-freeing.
                let is_moved = !is_ref && side.iter().any(|f| !self.registry.is_auto_copy(&f.ty));
                if is_moved {
                    self.consume_temp(scr_id);
                }
                for f in side {
                    self.lower_bound_field(f, scr_id, enum_name.as_ref().unwrap(), is_ref, is_mut_ref, !is_moved);
                }
                for &flag in flags.iter().filter(|fl| side.iter().all(|f| f.flag != Some(**fl))) {
                    self.emit(IrInst::SetFlag { flag, active: false });
                }
                if entry != bb {
                    self.terminate(IrTerm::Jump(bb));
                }
            }
            self.switch_to(bb);
            if leaves && let Some((flag, active)) = come_back {
                self.consume_temp(scr_id);
                self.emit(IrInst::SetFlag { flag, active });
            }

            let val = self.lower_block_stmts(&arm.body, expected, in_value_pos);
            let ended_term = self.terminated;
            let end_bb = self.cur_bb;
            self.pop_scope();
            arm_results.push((end_bb, val, ended_term));
        }

        if arm_results.iter().all(|(_, _, t)| *t) {
            self.switch_to(merge_bb);
            self.terminate(IrTerm::Unreachable);
            return None;
        }

        if in_value_pos {
            let res_ty = expected.cloned().unwrap_or(Type::Void);
            let dst = self.new_local("_when", res_ty.clone());
            for (end_bb, val, term) in arm_results {
                if !term {
                    self.switch_to(end_bb);
                    if let Some(v) = val {
                        let cv = self.coerce_if_needed(v, &res_ty);
                        self.consume_temp(cv);
                        self.emit(IrInst::CopyLocal { dst, src: cv });
                    }
                    self.terminate(IrTerm::Jump(merge_bb));
                }
            }
            self.switch_to(merge_bb);
            self.register_temp(dst);
            Some(dst)
        } else {
            for (end_bb, _, term) in arm_results {
                if !term {
                    self.switch_to(end_bb);
                    self.terminate(IrTerm::Jump(merge_bb));
                }
            }
            self.switch_to(merge_bb);
            None
        }
    }

    /// True if `arm` takes something out of a value of the enum `name`.
    fn takes(&self, arm: &WhenArm, name: &str) -> bool {
        let variants = self.registry.enums.get(name).map_or(&[][..], |def| &def.variants);
        arm.takes(|variant, i| {
            let field = variants.iter().find(|v| v.name == variant).and_then(|v| v.fields.get(i));
            field.is_some_and(|(_, ty, _)| !self.registry.is_auto_copy(ty))
        })
    }

    /// Where the field `expr` is, if it is moved out of its variable.
    fn moved_field(&self, expr: &Expr) -> Option<(LocalId, Vec<String>)> {
        if !self.registry.moved_fields.get(&self.key)?.contains(&expr.span) {
            return None;
        }
        let (mut expr, mut path) = (expr, Vec::new());
        while let ExprKind::Field { object, field } = &expr.kind {
            path.insert(0, field.name.clone());
            expr = object;
        }
        let ExprKind::Ident(name) = &expr.kind else {
            return None;
        };
        Some((self.lookup_var(name)?.0, path))
    }

    /// The optional that `id` points at. It is only looked at, so nothing frees this copy.
    fn behind_optional_pointer(&mut self, mut id: LocalId) -> LocalId {
        while self.locals[id].ty.points_at_optional()
            && let Type::Ref { inner, .. } = self.locals[id].ty.clone()
        {
            let dst = self.new_local("_opt_load", *inner);
            self.emit(IrInst::LoadPlace { dst, place: IrPlace::Deref(id) });
            id = dst;
        }
        id
    }

    /// What the arms of a `when` are compared with: a text as a `&str`, and otherwise the number, `bool` or `char`
    /// itself, however many pointers lead to it.
    fn value_to_compare(&mut self, mut id: LocalId) -> LocalId {
        match self.locals[id].ty.behind_pointers() {
            Type::Str if self.locals[id].ty == Type::Str => return self.view_of_text(id),
            Type::Str => return self.view_behind_pointers(id),
            ty if is_bytes(ty) => {
                let ty = self.locals[id].ty.clone();
                if !matches!(ty, Type::Ref { .. }) {
                    let pointer = self.new_local("_when_ref", Type::make_ref(false, ty));
                    self.emit(IrInst::AddrOf { dst: pointer, place: IrPlace::Local(id), mutable: false });
                    id = pointer;
                }
                let id = self.value_behind_pointers(id);
                return self.lower_bytes_as_text(id);
            }
            ty if is_const_scalar_elem_ty(ty) => {}
            _ => return id,
        }
        while let Type::Ref { inner, .. } = self.locals[id].ty.clone() {
            let dst = self.new_local("_when_load", *inner);
            self.emit(IrInst::LoadPlace { dst, place: IrPlace::Deref(id) });
            id = dst;
        }
        id
    }

    /// The text that `id` leads to, however many pointers there are: a `&mut &mut str` too.
    fn view_behind_pointers(&mut self, mut id: LocalId) -> LocalId {
        while let Type::Ref { inner, .. } = self.locals[id].ty.clone()
            && matches!(*inner, Type::Ref { .. })
        {
            let dst = self.new_local("_text_load", *inner);
            self.emit(IrInst::LoadPlace { dst, place: IrPlace::Deref(id) });
            id = dst;
        }
        self.coerce_if_needed(id, &Type::StrView)
    }

    /// Goes to `arm_bb` if the optional `opt` has a value in the range of `pattern`.
    fn lower_range_test(&mut self, pattern: &Pattern, opt: LocalId, arm_bb: BlockId) {
        let opt_ty = self.locals[opt].ty.clone();
        let ty = opt_ty.compared_in_when().clone();
        let ends = arm_numbers::ends_of(pattern, &ty, &self.registry.consts);
        let (Some((first, last)), Some((smallest, largest))) = (ends, arm_numbers::all_of(&ty)) else { return };
        let (some_bb, next_bb) = (self.new_block(), self.new_block());
        let is_some = self.new_local("_is_some", Type::Bool);
        self.emit(IrInst::IsSome { dst: is_some, opt, opt_ty: opt_ty.clone() });
        self.terminate(IrTerm::Branch { cond: is_some, then_bb: some_bb, else_bb: next_bb });
        self.switch_to(some_bb);
        let value = self.new_local("_when_value", ty.clone());
        self.emit(IrInst::UnwrapSome { dst: value, opt, opt_ty });
        let tests = [(BinaryOp::GtEq, first, smallest), (BinaryOp::LtEq, last, largest)];
        for (op, end, _) in tests.into_iter().filter(|(_, end, of_type)| end != of_type) {
            let end_id = self.new_local("_end", ty.clone());
            self.emit(IrInst::Const { dst: end_id, value: const_of(end, &ty) });
            let cond = self.new_local("_in_range", Type::Bool);
            self.emit(IrInst::Binary { dst: cond, op, left: value, right: end_id, at: Span::default() });
            let inside_bb = self.new_block();
            self.terminate(IrTerm::Branch { cond, then_bb: inside_bb, else_bb: next_bb });
            self.switch_to(inside_bb);
        }
        self.terminate(IrTerm::Jump(arm_bb));
        self.switch_to(next_bb);
    }

    /// The same for an optional: a `&str?` for a `str?`, and an `int?` for a `&int?`.
    fn optional_to_compare(&mut self, opt: LocalId, inner: Type) -> LocalId {
        let compared = match inner.behind_pointers() {
            Type::Str => Type::StrView,
            ty if is_bytes(ty) => Type::StrView,
            ty if is_const_scalar_elem_ty(ty) => ty.clone(),
            _ => return opt,
        };
        if compared == inner {
            return opt;
        }
        let (opt_ty, new_ty) = (Type::Optional(Box::new(inner.clone())), Type::Optional(Box::new(compared)));
        let dst = self.new_local("_when_opt", new_ty.clone());
        let (some_bb, none_bb, done_bb) = (self.new_block(), self.new_block(), self.new_block());
        let is_some = self.new_local("_is_some", Type::Bool);
        self.emit(IrInst::IsSome { dst: is_some, opt, opt_ty: opt_ty.clone() });
        self.terminate(IrTerm::Branch { cond: is_some, then_bb: some_bb, else_bb: none_bb });
        self.switch_to(some_bb);
        let value = self.new_local("_when_value", inner);
        self.emit(IrInst::UnwrapSome { dst: value, opt, opt_ty });
        let value = self.value_to_compare(value);
        self.emit(IrInst::MakeSome { dst, val: value, opt_ty: new_ty.clone() });
        self.terminate(IrTerm::Jump(done_bb));
        self.switch_to(none_bb);
        self.emit(IrInst::MakeNone { dst, opt_ty: new_ty });
        self.terminate(IrTerm::Jump(done_bb));
        self.switch_to(done_bb);
        dst
    }

    /// Copies one field of a variant into the variable that a `when` arm has for it. If the enum keeps the field, and the
    /// field counts its copies, this is one more.
    fn lower_bound_field(
        &mut self,
        f: &BoundField,
        scrutinee: LocalId,
        enum_name: &str,
        is_ref: bool,
        is_mut_ref: bool,
        is_kept: bool,
    ) {
        let is_view = f.is_borrowed && self.locals[f.local].ty == Type::StrView && f.ty == Type::Str;
        let copies = is_kept && !f.is_borrowed && self.registry.counts_copies(&f.ty);
        let dst = if is_view {
            let inner = Box::new(Type::Str);
            self.new_local("_ef_str_ptr", Type::Ref { mutable: false, inner })
        } else if copies {
            self.new_local("_ef_copy", f.ty.clone())
        } else {
            f.local
        };
        self.emit(IrInst::EnumField {
            dst,
            scrutinee,
            enum_name: enum_name.to_string(),
            variant_idx: f.variant,
            field_idx: f.field,
            is_ref,
            borrow_field: f.is_borrowed,
            borrow_mut: is_mut_ref && !is_view,
        });
        if is_view {
            self.emit(IrInst::StrAsView { dst: f.local, str_val: dst, is_ref: true });
        }
        if let Some(flag) = f.flag {
            if copies {
                let ty = f.ty.clone();
                self.emit(IrInst::CloneVal { dst: f.local, src: dst, src_ty: ty.clone(), dst_ty: ty });
            }
            self.emit(IrInst::SetFlag { flag, active: true });
        }
    }

    /// True if one of `args` can take the function `callee` out of its place, as in `app.handler(&mut app)`. The function
    /// can be a closure that would be gone then while it still runs. So such a call counts as an owner.
    fn can_go_before_call(&self, callee: &Expr, args: &[CallArg]) -> bool {
        let mut names = HashSet::new();
        in_expr(callee, &mut |node| {
            if let Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) = node {
                names.insert(name.as_str());
            }
        });
        args.iter().any(|arg| self.can_change(&arg.value, &names))
    }

    /// True if working out `expr`, or whoever gets its value, can change one of the variables in `names`.
    fn can_change(&self, expr: &Expr, names: &HashSet<&str>) -> bool {
        match &expr.kind {
            ExprKind::Literal(_) => false,
            ExprKind::Unary { op: UnaryOp::Ref, expr: inner } => match &inner.kind {
                ExprKind::Ident(_) => false,
                ExprKind::Field { object, .. } if matches!(object.kind, ExprKind::Ident(_)) => false,
                _ => self.can_change(inner, names),
            },
            ExprKind::Unary { op, expr: inner } if *op != UnaryOp::RefMut => self.can_change(inner, names),
            ExprKind::Binary { left, right, .. } => self.can_change(left, names) || self.can_change(right, names),
            ExprKind::Ident(_) | ExprKind::Field { .. }
                if self.place_type(expr).is_some_and(|ty| self.registry.is_auto_copy(&ty)) =>
            {
                false
            }
            _ => {
                let mut found = false;
                in_expr(expr, &mut |node| {
                    if let Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) = node {
                        found |= names.contains(name.as_str());
                    }
                });
                found
            }
        }
    }

    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        expected: Option<&Type>,
    ) -> Option<LocalId> {
        // A function value: `f(2)`, `r.handler(&req)`. The checker decides that, because it knows if
        // `handler` is a field or a method.
        let known = self.registry.expr_types.get(&self.key).and_then(|types| types.get(&callee.span));
        if let Some(f) = known.and_then(Type::as_fn) {
            let sig = f.to_sig("");
            let mut value = match &callee.kind {
                // The checker calls the closures of `filter` and the others right where they stand. One that is written like
                // that, as in `(|| 5)()`, is a value like any other.
                ExprKind::Closure(closure) if known.is_some_and(|ty| ty.as_closure().is_some()) => {
                    let ty = known.cloned()?;
                    self.lower_closure(closure, &ty)?
                }
                _ => self.lower_expr(callee, None)?,
            };
            while let ty @ Type::Ref { inner, .. } = &self.locals[value].ty
                && ty.as_closure().is_none()
            {
                let behind = self.new_local("_deref", (**inner).clone());
                self.emit(IrInst::LoadPlace {
                    dst: behind,
                    place: IrPlace::Deref(value),
                });
                value = behind;
            }
            if self.can_go_before_call(callee, args) {
                value = self.own_copy(value);
            }
            return self.lower_call_of(IrCallee::Value(value), &sig, None, args, callee.span);
        }

        if let [CallArg { value: Expr { kind: ExprKind::Closure(closure), span: at }, .. }] = args
            && matches!(&callee.kind, ExprKind::Ident(name) if name == "std/sync::spawn" || name == "std/sync::spawn_os")
        {
            return self.lower_spawned_closure(callee, closure, *at);
        }
        if let [CallArg { value: Expr { kind: ExprKind::Closure(closure), span: at }, .. }] = args
            && matches!(&callee.kind, ExprKind::Ident(name) if name == "std/sync::catch_panic")
        {
            return self.lower_caught_closure(callee, closure, *at);
        }

        // 1. Enum variant constructor `Shape.Circle(3.0)`
        if let ExprKind::Field { object, field } = &callee.kind
            && let ExprKind::Ident(ename) = &object.kind
            && self.lookup_var(ename).is_none()
            && let Some(edef) = self.registry.enums.get(ename)
            && let Some(vidx) = edef.variants.iter().position(|v| v.name == field.name)
        {
            let vdef = &edef.variants[vidx];
            let mut fvals = Vec::with_capacity(args.len());
            for (arg, (_, fty, _)) in args.iter().zip(&vdef.fields) {
                let v = self.lower_expr_move(&arg.value, Some(fty))?;
                fvals.push(self.coerce_if_needed(v, fty));
            }
            for &fv in &fvals {
                self.consume_temp(fv);
            }
            let dst = self.new_local("_enum", Type::Enum(ename.clone()));
            self.emit(IrInst::MakeEnum {
                dst,
                enum_name: ename.clone(),
                variant_idx: vidx,
                fields: fvals,
            });
            self.register_temp(dst);
            return Some(dst);
        }

        // 2. A function on a type, `User.create("Ada")`
        if let ExprKind::Field { object, field } = &callee.kind
            && let ExprKind::Ident(tname) = &object.kind
            && self.lookup_var(tname).is_none()
            && let Some(sig) = self
                .registry
                .functions
                .get(&format!("{tname}.{}", field.name))
                .cloned()
        {
            return self.lower_user_call(&sig, None, args, callee.span);
        }

        // 3. `char.from(n)` and `str.from_utf8(bytes)`
        if let ExprKind::Field { object, .. } = &callee.kind
            && let ExprKind::Ident(name) = &object.kind
            && let Some(op) = TextOp::of_type(name)
            && self.lookup_var(name).is_none()
        {
            let known = self.registry.expr_types.get(&self.key);
            let given = args.first().and_then(|arg| known?.get(&arg.value.span));
            let op = given.map_or(op, |given| op.for_argument(given));
            return self.lower_text_op(op, None, args, callee.span);
        }

        // 4. Method call `receiver.method(args...)`
        if let ExprKind::Field { object, field } = &callee.kind {
            return self.lower_method_call(object, field, args, expected);
        }

        let ExprKind::Ident(fname) = &callee.kind else {
            return None;
        };

        // Built-in `print(...)`
        if fname == "print" {
            let mut pargs = Vec::with_capacity(args.len());
            for a in args {
                match self.lower_expr(&a.value, None) {
                    Some(v) => pargs.push((v, self.locals[v].ty.clone())),
                    None if self.terminated => {}
                    None => no_code(a.value.span),
                }
            }
            if pargs.iter().any(|(_, ty)| is_shown_in_steps(ty.behind_pointers())) {
                let mut parts = Vec::with_capacity(2 * pargs.len());
                for (id, ty) in pargs {
                    if !parts.is_empty() {
                        parts.push(IrFormatPart::Text(" ".to_string()));
                    }
                    parts.push(IrFormatPart::Value(id, ty, None));
                }
                let rest = self.lower_steps(parts, Printed::Yes);
                self.emit(IrInst::Print { args: vec![(rest, Type::Str)] });
                self.drop_temp_now(rest);
                return None;
            }
            self.emit(IrInst::Print { args: pargs });
            return None;
        }

        // Built-in `str(...)`
        if fname == "str" {
            // Not every value here is a `&str`: `str(name else str("none"))`.
            let v = self.lower_expr(&args[0].value, None)?;
            let view = if self.locals[v].ty == Type::Str {
                let vw = self.new_local("_sv", Type::StrView);
                self.emit(IrInst::StrAsView {
                    dst: vw,
                    str_val: v,
                    is_ref: false,
                });
                vw
            } else {
                v
            };
            return Some(self.lower_own_text(view));
        }

        // Built-in `read_file(path)`
        if fname == "read_file" {
            let p = self.lower_expr(&args[0].value, Some(&Type::StrView))?;
            let res_ty = Type::Fallible {
                ok: Box::new(Type::Str),
                err: Box::new(Type::StrView),
            };
            let dst = self.new_local("_file", res_ty);
            self.emit(IrInst::ReadFile { dst, path: p });
            self.register_temp(dst);
            return Some(dst);
        }

        if fname == BUILTIN_ASSERT {
            return self.lower_assert_call(args);
        }

        // Struct constructor `User(name: ..., age: ...)`
        if let Some(sdef) = self.registry.structs.get(fname).cloned() {
            let mut ordered: Vec<Option<LocalId>> = vec![None; sdef.fields.len()];
            let has_rest = args.last().is_some_and(CallArg::is_rest);
            for (i, arg) in args[..args.len() - usize::from(has_rest)].iter().enumerate() {
                let idx = if let Some(n) = &arg.name {
                    sdef.fields
                        .iter()
                        .position(|(fn_, _, _)| fn_ == &n.name)
                        .unwrap_or(i)
                } else {
                    i
                };
                let fty = &sdef.fields[idx].1;
                let v = self.lower_expr_move(&arg.value, Some(fty))?;
                ordered[idx] = Some(self.coerce_if_needed(v, fty));
            }
            let given = (0..ordered.len()).filter(|&i| ordered[i].is_some());
            let only = (has_rest || self.registry.is_c_union(fname)).then(|| given.collect());
            let fields: Vec<LocalId> = ordered.into_iter().flatten().collect();
            for &fv in &fields {
                self.consume_temp(fv);
            }
            let dst = self.new_local("_struct", Type::Struct(fname.clone()));
            self.emit(IrInst::MakeStruct {
                dst,
                struct_name: fname.clone(),
                fields,
                only,
            });
            self.register_temp(dst);
            return Some(dst);
        }

        if fname == SHOW_TEXT || fname == SHOWN || fname.starts_with(SHOW_ITEM) {
            return self.lower_show_call(fname, args);
        }

        // User function call (shadows built-in `assert` if declared or imported)
        if let Some(sig) = self.registry.functions.get(fname).cloned() {
            if self.registry.c_functions.contains(fname) {
                return self.lower_c_call(&sig, args, callee.span);
            }
            return self.lower_user_call(&sig, None, args, callee.span);
        }

        if fname == "assert" {
            return self.lower_assert_call(args);
        }
        match fname.as_str() {
            REPLACE | "replace" => self.lower_replace(args),
            SAME_PLACE | "same_place" => self.lower_same_place(args),
            _ => None,
        }
    }

    fn lower_same_place(&mut self, args: &[CallArg]) -> Option<LocalId> {
        let left = self.lower_expr(&args[0].value, None)?;
        let ty = match self.locals[left].ty.clone() {
            Type::Ref { inner, .. } => Type::make_ref(false, *inner),
            ty => ty,
        };
        let left = self.coerce_if_needed(left, &ty);
        let right = self.lower_expr(&args[1].value, Some(&ty))?;
        let right = self.coerce_if_needed(right, &ty);
        let dst = self.new_local("_same", Type::Bool);
        self.emit(IrInst::SamePlace { dst, left, right });
        Some(dst)
    }

    /// Lowers built-in `assert(cond)` / `assert(cond, msg)` with short-circuiting so `msg`
    /// is only evaluated when `cond` is false.
    fn lower_assert_call(&mut self, args: &[CallArg]) -> Option<LocalId> {
        let at = args[0].value.span;
        let cond = self.lower_expr(&args[0].value, Some(&Type::Bool))?;
        let ok_bb = self.new_block();
        let fail_bb = self.new_block();
        self.terminate(IrTerm::Branch {
            cond,
            then_bb: ok_bb,
            else_bb: fail_bb,
        });

        self.switch_to(fail_bb);
        self.push_scope();
        if let Some(msg_arg) = args.get(1) {
            if let Some(v) = self.lower_expr(&msg_arg.value, Some(&Type::StrView)) {
                let view = match &self.locals[v].ty {
                    Type::Str => {
                        let vw = self.new_local("_asv", Type::StrView);
                        self.emit(IrInst::StrAsView {
                            dst: vw,
                            str_val: v,
                            is_ref: false,
                        });
                        vw
                    }
                    _ => self.coerce_if_needed(v, &Type::StrView),
                };
                self.emit(IrInst::AssertFail { msg: Some(view), at });
                self.terminate(IrTerm::Unreachable);
            }
        } else {
            self.emit(IrInst::AssertFail { msg: None, at });
            self.terminate(IrTerm::Unreachable);
        }
        self.pop_scope();

        self.switch_to(ok_bb);
        None
    }

    /// Lowers a call to a declared function. `receiver` is the value for `self`, already lowered.
    fn lower_user_call(
        &mut self,
        sig: &FnSig,
        receiver: Option<LocalId>,
        args: &[CallArg],
        at: Span,
    ) -> Option<LocalId> {
        self.lower_call_of(IrCallee::Function(sig.name.clone()), sig, receiver, args, at)
    }

    fn lower_call_of(
        &mut self,
        callee: IrCallee,
        sig: &FnSig,
        receiver: Option<LocalId>,
        args: &[CallArg],
        at: Span,
    ) -> Option<LocalId> {
        let self_count = usize::from(receiver.is_some());
        let mut call_args: Vec<LocalId> = receiver.into_iter().collect();
        for (arg, (_, pty, _)) in args.iter().zip(&sig.params[self_count..]) {
            let v = self.lower_expr_move(&arg.value, Some(pty))?;
            call_args.push(self.coerce_if_needed(v, pty));
        }
        for &a in &call_args {
            self.consume_temp(a);
        }

        let ret_ty = sig.result();
        let dst = if ret_ty == Type::Void {
            None
        } else {
            Some(self.new_local("_call", ret_ty))
        };
        self.emit(IrInst::Call {
            dst,
            callee,
            args: call_args,
            at,
        });
        if let Some(d) = dst {
            self.register_temp(d);
        }
        if sig.never_returns() {
            self.terminate(IrTerm::Unreachable);
        }
        dst
    }

    /// Lowers a call to a C function. If its type says that it never gives null, that is checked.
    fn lower_c_call(&mut self, sig: &FnSig, args: &[CallArg], at: Span) -> Option<LocalId> {
        // A `&T` for a `*T` stays a `&T` here, and becomes a C pointer in the call.
        let known = self.registry.expr_types.get(&self.key);
        let given = |arg: &CallArg| known.and_then(|types| types.get(&arg.value.span)).filter(|ty| matches!(ty, Type::Ref { .. }));
        let given_to_c = self.registry.given_to_c(sig);
        let declared = given_to_c.iter().map(|(i, _)| &sig.params[*i].1);
        let types: Vec<&Type> = args.iter().zip(declared).map(|(arg, ty)| given(arg).unwrap_or(ty)).collect();
        // In the order of C. A `clicked.data` is the closure that is given for `clicked`.
        let start = (self.cur_bb, self.blocks[self.cur_bb].insts.len());
        let parts = self.registry.c_params.get(&sig.name).cloned().unwrap_or_default();
        let mut values: Vec<Option<LocalId>> = vec![None; sig.params.len()];
        let mut kept: HashMap<usize, KeptForC> = HashMap::new();
        for ((arg, ty), (i, kind)) in args.iter().zip(types).zip(&given_to_c) {
            let wanted = &sig.params[*i].1;
            let is_none = matches!(arg.value.kind, ExprKind::Literal(Literal::None));
            values[*i] = Some(if let CParam::Function { data: at } = kind {
                let given = match wanted.in_sum().as_closure() {
                    Some(_) => {
                        let (way, value) = self.lower_closure_for_c(&arg.value, wanted, *at)?;
                        KeptForC { way, value, free: None }
                    }
                    None => {
                        let frees = parts.contains(&CParam::Free { of: *i });
                        self.lower_kept_for_c(&arg.value, wanted, *at, frees)?
                    }
                };
                kept.insert(*i, given);
                given.way
            } else if let Some(f) = wanted.in_sum().as_fn().filter(|_| !is_none) {
                self.lower_function_for_c(&arg.value, f)?
            } else {
                let value = self.lower_expr(&arg.value, Some(ty))?;
                self.coerce_if_needed(value, ty)
            });
        }
        for (i, kind) in parts.iter().enumerate() {
            match kind {
                CParam::Data { of } => values[i] = kept.get(of).map(|given| given.value),
                CParam::Free { of } => values[i] = kept.get(of).and_then(|given| given.free),
                CParam::Given | CParam::Function { .. } => {}
            }
        }
        let mut args = values.into_iter().collect::<Option<Vec<LocalId>>>()?;
        self.pass_in_place(&mut args, &start);
        // From here on, C has what it keeps.
        for i in 0..parts.len() {
            if let Some(given) = kept.get(&i).filter(|_| sig.params[i].1.in_sum().as_closure().is_none()) {
                self.consume_temp(given.value);
            }
        }
        let callee = IrCallee::Function(sig.name.clone());
        let pointer = match &sig.return_type {
            Type::Void => {
                self.emit(IrInst::Call { dst: None, callee, args, at });
                return None;
            }
            pointer @ Type::CPtr { .. } => pointer.clone(),
            ty => {
                let dst = self.new_local("_c", ty.clone());
                self.emit(IrInst::Call { dst: Some(dst), callee, args, at });
                return Some(dst);
            }
        };
        let opt_ty = Type::Optional(Box::new(pointer.clone()));
        let given = self.new_local("_c", opt_ty.clone());
        self.emit(IrInst::Call { dst: Some(given), callee, args, at });
        let cond = self.new_local("_c_some", Type::Bool);
        self.emit(IrInst::IsSome { dst: cond, opt: given, opt_ty: opt_ty.clone() });
        let (some_bb, none_bb) = (self.new_block(), self.new_block());
        self.terminate(IrTerm::Branch { cond, then_bb: some_bb, else_bb: none_bb });
        self.switch_to(none_bb);
        self.emit(IrInst::NullFail { function: without_modules(&sig.name), at });
        self.terminate(IrTerm::Unreachable);
        self.switch_to(some_bb);
        let dst = self.new_local("_c_ptr", pointer);
        self.emit(IrInst::UnwrapSome { dst, opt: given, opt_ty });
        Some(dst)
    }

    /// A large struct is copied by the call itself, or the small function only reads it through a pointer. So the call can
    /// have the variable and not a copy of it, if nothing after `start` could change the variable before the call.
    fn pass_in_place(&mut self, values: &mut [LocalId], start: &(BlockId, usize)) {
        if self.cur_bb != start.0 || !values.iter().any(|value| self.registry.is_large_in_c(&self.locals[*value].ty)) {
            return;
        }
        let new = &self.blocks[self.cur_bb].insts[start.1..];
        let only_reads =
            |inst: &IrInst| matches!(inst, IrInst::Const { .. } | IrInst::CopyLocal { .. } | IrInst::LoadPlace { .. });
        if !new.iter().all(only_reads) {
            return;
        }
        let copies: HashMap<LocalId, LocalId> = new
            .iter()
            .filter_map(|inst| match inst {
                IrInst::CopyLocal { dst, src } if self.registry.is_large_in_c(&self.locals[*dst].ty) => {
                    Some((*dst, *src))
                }
                _ => None,
            })
            .collect();
        let is_copy = |inst: &IrInst| matches!(inst, IrInst::CopyLocal { dst, .. } if copies.contains_key(dst));
        let mut at = 0;
        self.blocks[self.cur_bb].insts.retain(|inst| {
            at += 1;
            at <= start.1 || !is_copy(inst)
        });
        for value in values {
            while let Some(own) = copies.get(value) {
                *value = *own;
            }
        }
    }

    /// Lowers the name of a function or a closure that C is going to call. C gets the address of a function that calls it.
    fn lower_function_for_c(&mut self, function: &Expr, f: &FnType) -> Option<LocalId> {
        let wanted = Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() }));
        let value = self.lower_expr(function, Some(&wanted))?;
        let made = self.blocks[self.cur_bb].insts.last_mut();
        let Some(IrInst::Const { value: IrConst::Function(called), .. }) = made else {
            unreachable!("the checker only lets functions through that are written by their name");
        };
        let way = format!("{called}{FOR_C}");
        let called = std::mem::replace(called, way.clone());

        let Type::Fn(own) = self.locals[value].ty.clone() else { return None };
        let names = match (&function.kind, self.registry.functions.get(&called)) {
            (_, Some(sig)) => sig.params.iter().map(|(name, _, _)| name.clone()).collect(),
            _ => param_names(function, own.params.len()),
        };
        let params = names.into_iter().zip(own.params.iter().cloned()).collect();
        self.add_way_from_c(way, params, &own.return_type, during_or_after(!f.is_closure), |_| {
            IrCallee::Function(called)
        });
        Some(value)
    }

    /// Lowers a closure for C, which gets the address of a function and the closure itself. C gives the closure back to that
    /// function as the parameter `data`, and there it is called. For a `none`, C gets a null for both.
    fn lower_closure_for_c(&mut self, function: &Expr, wanted: &Type, data: usize) -> Option<(LocalId, LocalId)> {
        let (mutable, f) = wanted.in_sum().as_closure()?;
        let own = f.without_data(data);
        let of = |mutable| Type::make_ref(mutable, Type::Fn(Box::new(own.clone())));
        let known = self.registry.expr_types.get(&self.key).and_then(|types| types.get(&function.span));
        // A variable can be `none`. What is made right here can't be, except for `none` itself.
        let is_optional = |ty: &Type| matches!(ty, Type::Optional(_));
        let may_be_none = is_optional(wanted)
            && match &function.kind {
                ExprKind::Closure(_) => false,
                ExprKind::Ident(name) => self.lookup_var(name).is_some_and(|(id, _)| is_optional(&self.locals[id].ty)),
                _ => known.is_none_or(is_optional),
            };
        let own_type = if may_be_none { Type::Optional(Box::new(of(mutable))) } else { of(mutable) };
        let given = self.lower_expr(function, Some(&own_type))?;
        // C can want one that changes something, and get one that only reads.
        let can_change = |ty: &Type| matches!(ty.in_sum(), Type::Ref { mutable: true, .. });
        let ty = of(mutable && can_change(&self.locals[given].ty) && known.is_none_or(can_change));
        // Which code it runs is known if it is made right here.
        let made = |me: &Self, closure| match me.blocks[me.cur_bb].insts.last() {
            Some(IrInst::MakeClosure { dst, function, .. }) if *dst == closure => Some(function.clone()),
            _ => None,
        };
        let optional = Some(self.locals[given].ty.clone()).filter(is_optional);
        let is_ready = optional.is_some() || made(self, given).is_some();
        let closure = if is_ready { given } else { self.coerce_if_needed(given, &ty) };
        let made = made(self, closure);
        let way = match &made {
            Some(function) => format!("{function}{FOR_C}"),
            None => format!("{ty}{FOR_C} with {data}"),
        };
        let names = param_names(function, own.params.len());
        let mut params: Vec<(String, Type)> = names.into_iter().zip(own.params.iter().cloned()).collect();
        params.insert(data, ("data".to_string(), ty));
        self.add_way_from_c(way.clone(), params, &own.return_type, during_or_after(false), |params| {
            let closure = params.remove(data);
            made.map_or(IrCallee::Value(closure), |function| IrCallee::Closure { function, closure })
        });
        let address = Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() }));
        let unless_none = optional.as_ref().map(|ty| (closure, ty));
        Some((self.addresses_for_c(vec![(way, address)], unless_none).pop()?, closure))
    }

    /// Adds the function `name` that C calls. `callee` tells what it calls, and takes that out of the parameters if it is one.
    fn add_way_from_c(
        &mut self,
        name: String,
        params: Vec<(String, Type)>,
        result: &Type,
        start: IrWay,
        callee: impl FnOnce(&mut Vec<LocalId>) -> IrCallee,
    ) {
        let mut way = Self::empty(self.registry, self.key.clone(), name, result, &None);
        for (name, ty) in params {
            let id = way.new_local(&name, ty.clone());
            way.params.push((id, name, ty));
        }
        let mut args = way.params.iter().map(|(id, _, _)| *id).collect();
        let callee = callee(&mut args);
        let dst = (*result != Type::Void).then(|| way.new_local("_result", result.clone()));
        way.emit(IrInst::Call { dst, callee, args, at: Span::default() });
        way.terminate(IrTerm::Return(dst));
        let mut way = way.finish();
        way.starts = Some(IrStart { result: result.clone(), way: start });
        self.closures.push(way);
    }

    /// Lowers a function value that C keeps, with its `data`. C gets the value itself as a `void *`, and owns it from then
    /// on. With `frees`, C also gets a function that lets go of it.
    fn lower_kept_for_c(&mut self, arg: &Expr, wanted: &Type, data: usize, frees: bool) -> Option<KeptForC> {
        let f = wanted.in_sum().as_fn()?;
        let own = f.without_data(data);
        let ty = Type::Fn(Box::new(own.clone()));
        // Which code it runs is known if it is made right here, and then it isn't `none` either.
        let is_here = match &arg.kind {
            ExprKind::Closure(_) => true,
            ExprKind::Ident(name) => self.lookup_var(name).is_none(),
            _ => false,
        };
        let optional = Type::Optional(Box::new(ty.clone()));
        let value_ty = if !is_here && matches!(wanted, Type::Optional(_)) { &optional } else { &ty };
        let value = self.lower_expr_move(arg, Some(value_ty))?;
        let made = if is_here { self.function_in(value) } else { None };
        let value = self.coerce_if_needed(value, value_ty);
        let way = match &made {
            // It is the only one that gets this closure.
            Some((function, true)) => format!("{function}{FOR_C}"),
            Some((function, false)) => format!("{function}{FOR_C} with {data}"),
            None => format!("{ty}{FOR_C} with {data}"),
        };
        let names = param_names(arg, own.params.len());
        let mut params: Vec<(String, Type)> = names.into_iter().zip(own.params.iter().cloned()).collect();
        params.insert(data, ("data".to_string(), ty.clone()));
        self.add_way_from_c(way.clone(), params, &own.return_type, IrWay::FromC { is_kept: true, frees }, |params| {
            let closure = params.remove(data);
            match made {
                Some((function, true)) => IrCallee::Closure { function, closure },
                Some((function, false)) => IrCallee::Function(function),
                None => IrCallee::Value(closure),
            }
        });
        let bytes = Type::CPtr { mutable: true, inner: Box::new(Type::Int(IntType::U8)) };
        let free = FnType { is_closure: false, ..FnType::of_closure(vec![bytes], Type::Void) };
        let mut addresses = vec![(way, Type::Fn(Box::new(FnType { is_closure: false, ..f.clone() })))];
        if frees {
            addresses.push((self.add_free_for_c(ty.clone()), Type::Fn(Box::new(free))));
        }
        let mut given =
            self.addresses_for_c(addresses, (*value_ty == optional).then_some((value, &optional))).into_iter();
        Some(KeptForC { way: given.next()?, value, free: given.next() })
    }

    /// The addresses of these functions, or for each one a null if the optional value `unless_none` is `none`.
    fn addresses_for_c(
        &mut self,
        functions: Vec<(String, Type)>,
        unless_none: Option<(LocalId, &Type)>,
    ) -> Vec<LocalId> {
        let address = |me: &mut Self, (name, ty): &(String, Type)| {
            let dst = me.new_local("_fn", ty.clone());
            me.emit(IrInst::Const { dst, value: IrConst::Function(name.clone()) });
            dst
        };
        let Some((opt, opt_ty)) = unless_none else {
            return functions.iter().map(|function| address(self, function)).collect();
        };
        let optional = |ty: &Type| Type::Optional(Box::new(ty.clone()));
        let given: Vec<LocalId> = functions.iter().map(|(_, ty)| self.new_local("_given", optional(ty))).collect();
        let cond = self.new_local("_is_some", Type::Bool);
        self.emit(IrInst::IsSome { dst: cond, opt, opt_ty: opt_ty.clone() });
        let (some, none, after) = (self.new_block(), self.new_block(), self.new_block());
        self.terminate(IrTerm::Branch { cond, then_bb: some, else_bb: none });
        self.switch_to(some);
        for (function, dst) in functions.iter().zip(&given) {
            let val = address(self, function);
            self.emit(IrInst::MakeSome { dst: *dst, val, opt_ty: optional(&function.1) });
        }
        self.terminate(IrTerm::Jump(after));
        self.switch_to(none);
        for ((_, ty), dst) in functions.iter().zip(&given) {
            self.emit(IrInst::MakeNone { dst: *dst, opt_ty: optional(ty) });
        }
        self.terminate(IrTerm::Jump(after));
        self.switch_to(after);
        given
    }

    /// Adds the function with which C lets go of a function value of the type `ty`. Gives its name.
    fn add_free_for_c(&mut self, ty: Type) -> String {
        let name = format!("{ty}{FOR_C} with free");
        let mut way = Self::empty(self.registry, self.key.clone(), name.clone(), &Type::Void, &None);
        let local = way.new_local("data", ty.clone());
        way.params.push((local, "data".to_string(), ty));
        way.emit(IrInst::Drop { local, flag: None });
        way.terminate(IrTerm::Return(None));
        let mut way = way.finish();
        way.starts = Some(IrStart { result: Type::Void, way: IrWay::FromC { is_kept: true, frees: false } });
        self.closures.push(way);
        name
    }

    /// Which function is in a value that the last instructions have made, and whether the value has variables of its own.
    fn function_in(&self, mut value: LocalId) -> Option<(String, bool)> {
        for inst in self.blocks[self.cur_bb].insts.iter().rev() {
            match inst {
                IrInst::CopyLocal { dst, src } if *dst == value => value = *src,
                IrInst::KeepClosure { dst, function, .. } if *dst == value => return Some((function.clone(), true)),
                IrInst::Const { dst, value: IrConst::Function(name) } if *dst == value => {
                    return Some((name.clone(), false));
                }
                _ => {}
            }
        }
        None
    }

    /// Lowers the name of a function where a value goes.
    fn lower_function(&mut self, name: &str) -> Option<LocalId> {
        let sig = self.registry.functions.get(name)?;
        let ty = Type::Fn(Box::new(FnType::new(sig)));
        let dst = self.new_local("_fn", ty);
        self.emit(IrInst::Const {
            dst,
            value: IrConst::Function(name.to_string()),
        });
        Some(dst)
    }

    /// Starts the function of a closure of the type `f` in this function. `of` is ` of double` if it only calls that.
    fn new_closure(&mut self, f: &FnType, of: &str) -> Self {
        self.closure_count += 1;
        let name = format!("closure {}{of} in {}", self.closure_count, self.name);
        let mut lowerer = Self::empty(self.registry, self.key.clone(), name, &f.return_type, &f.error_type);
        lowerer.closure = Some(IrClosure { ty: f.clone(), captured: Vec::new(), owns: false });
        lowerer
    }

    /// Ends the function of a closure, and makes the closure. `captured` are the variables here that it uses.
    fn make_closure(&mut self, mut lowerer: Self, captured: &[LocalId], ty: Type) -> LocalId {
        let can_change = matches!(ty, Type::Ref { mutable: true, .. });
        let mut pointers = Vec::new();
        for &id in captured {
            // Always a `&mut`, because a `&` to a list or a text is no plain pointer.
            let dst = self.new_local("_outside", Type::make_ref(true, self.locals[id].ty.clone()));
            self.emit(IrInst::AddrOf { dst, place: IrPlace::Local(id), mutable: can_change });
            pointers.push(dst);
        }
        let dst = self.new_local("_closure", ty);
        self.emit(IrInst::MakeClosure { dst, function: lowerer.name.clone(), captured: pointers });
        self.closures.append(&mut lowerer.closures);
        self.closures.push(lowerer.finish());
        dst
    }

    /// Lowers `|x| x + n`. Its body becomes a function of its own.
    fn lower_closure(&mut self, closure: &Closure, ty: &Type) -> Option<LocalId> {
        let (_, f) = ty.as_closure()?;
        let mut inside = self.new_closure(f, "");
        let mut names: Vec<String> = Vec::new();
        let mut add = |node: Node<'_>| match node {
            Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) if !names.contains(name) => names.push(name.clone()),
            _ => {}
        };
        in_block(&closure.body, &mut |node| {
            // What a closure in it takes along has other names in there.
            if let Node::Expr(Expr { kind: ExprKind::Closure(inner), .. }) = node {
                inner.taken.iter().for_each(|taken| in_expr(&taken.place, &mut add));
            }
            add(node);
        });
        let mut captured = Vec::new();
        for name in names {
            // The variables that it declares itself can have the same name. Then this one just stays unused.
            let Some((id, _)) = self.lookup_var(&name) else { continue };
            if closure.params.iter().any(|p| p.name.name == name) || closure.taken.iter().any(|taken| taken.name == name) {
                continue;
            }
            let local = inside.new_local(&name, self.locals[id].ty.clone());
            inside.scopes[0].vars.insert(name, (local, None));
            inside.closure.as_mut()?.captured.push(local);
            captured.push(id);
        }
        let taken = closure.taken.iter().rev().map(|taken| &taken.name);
        let names = closure.params.iter().map(|p| &p.name.name).chain(taken);
        for (name, ty) in names.zip(&f.params) {
            let id = inside.new_local(name, ty.clone());
            inside.params.push((id, name.clone(), ty.clone()));
            let flag = inside.closes_param(name, id);
            inside.scopes[0].vars.insert(name.clone(), (id, flag));
        }
        // What it gives away is no parameter if someone else calls it. That runs it once, right after this, so nothing
        // here closes these values any more, and the closure takes them from where they are.
        if f.params.len() == closure.params.len() {
            let mut owns = Vec::new();
            for Taken { name, place } in &closure.taken {
                let ty = self.place_type(place)?;
                let value = self.lower_expr_move(place, None)?;
                let value = self.coerce_if_needed(value, &ty);
                self.consume_temp(value);
                captured.push(value);
                let outside = inside.new_local(name, ty.clone());
                inside.closure.as_mut()?.captured.push(outside);
                let own = inside.new_local(name, ty);
                inside.emit(IrInst::CopyLocal { dst: own, src: outside });
                owns.push((name, own));
            }
            // The first one closes first, as in a closure that is kept.
            for (name, own) in owns.into_iter().rev() {
                let flag = inside.closes_param(name, own);
                inside.scopes[0].vars.insert(name.clone(), (own, flag));
            }
        }
        inside.lower_closure_body(&closure.body);
        Some(self.make_closure(inside, &captured, ty.clone()))
    }

    /// Lowers a closure that is kept, which is a function value: `fn(int) -> int`. If it takes nothing along, its body is an
    /// ordinary function. If it does, the value is the address of a new block with what it takes, which all copies share.
    fn lower_kept_closure(&mut self, closure: &Closure, at: Span) -> Option<LocalId> {
        let known = self.registry.expr_types.get(&self.key)?;
        let f = known.get(&at)?.as_fn()?.clone();
        let mut inside = self.new_closure(&FnType { is_closure: true, ..f.clone() }, "");
        if closure.taken.is_empty() {
            inside.closure = None;
        }
        let mut taken = Vec::new();
        for Taken { name, place } in &closure.taken {
            let ty = self.place_type(place)?;
            let value = self.lower_expr_move(place, None)?;
            // It stays a value of this function until the block is there, because the next ones can still crash.
            taken.push(self.coerce_if_needed(value, &ty));
            let local = inside.new_local(name, ty);
            inside.scopes[0].vars.insert(name.clone(), (local, None));
            let own = inside.closure.as_mut()?;
            own.captured.push(local);
            own.owns = true;
        }
        for (param, ty) in closure.params.iter().zip(&f.params) {
            let name = &param.name.name;
            let id = inside.new_local(name, ty.clone());
            inside.params.push((id, name.clone(), ty.clone()));
            let flag = inside.closes_param(name, id);
            inside.scopes[0].vars.insert(name.clone(), (id, flag));
        }
        inside.lower_closure_body(&closure.body);
        let function = inside.name.clone();
        self.closures.append(&mut inside.closures);
        self.closures.push(inside.finish());

        let dst = self.new_local("_closure", Type::Fn(Box::new(f)));
        if taken.is_empty() {
            self.emit(IrInst::Const { dst, value: IrConst::Function(function) });
            return Some(dst);
        }
        for &value in &taken {
            self.consume_temp(value);
        }
        self.emit(IrInst::KeepClosure { dst, function, taken });
        self.register_temp(dst);
        Some(dst)
    }

    /// The value at the end of the body is what the closure gives.
    fn lower_closure_body(&mut self, body: &Block) {
        let mut body = body.clone();
        if self.return_type != Type::Void
            && let Some(last) = body.stmts.last_mut()
            && let StmtKind::Expr { expr, has_semi: false } = &last.kind
        {
            last.kind = StmtKind::Return(Some(expr.clone()));
        }
        self.lower_body(&body);
    }

    /// Lowers `sync.catch_panic(|| ..)`. What the closure gives away goes to it as parameters, so that it closes there, also
    /// after a crash. Everything else is behind a pointer. The last parameter closes first, so they are in the opposite
    /// order: what a closure took closes from the first to the last.
    fn lower_caught_closure(&mut self, callee: &Expr, closure: &Closure, at: Span) -> Option<LocalId> {
        let known = self.registry.expr_types.get(&self.key)?;
        let (_, f) = known.get(&at)?.as_closure()?;
        let (mut f, caught) = (f.clone(), known.get(&callee.span)?.clone());
        for taken in closure.taken.iter().rev() {
            f.params.push(self.place_type(&taken.place)?);
            f.param_from.push(Vec::new());
        }
        let result = f.to_sig("").result();
        let (caught, error) = match caught {
            Type::Fallible { ok, err } => (*ok, Some(*err)),
            caught => (caught, None),
        };
        let ty = Type::make_ref(false, Type::Fn(Box::new(f)));
        let value = self.lower_closure(closure, &ty)?;

        self.catch_count += 1;
        let name = format!("catch {} in {}", self.catch_count, self.name);
        let mut start = Self::empty(self.registry, self.key.clone(), name.clone(), &caught, &error);
        let (_, f) = ty.as_closure()?;
        for (i, ty) in std::iter::once(&ty).chain(&f.params).enumerate() {
            let id = start.new_local(format!("_{i}"), ty.clone());
            start.params.push((id, format!("_{i}"), ty.clone()));
        }
        let mut args: Vec<LocalId> = start.params.iter().map(|(id, _, _)| *id).collect();
        let dst = (result != Type::Void).then(|| start.new_local("_result", result.clone()));
        start.emit(IrInst::Call { dst, callee: IrCallee::Value(args.remove(0)), args, at: Span::default() });
        start.terminate(IrTerm::Unreachable);
        let mut start = start.finish();
        start.starts = Some(IrStart { result, way: IrWay::Caught });

        let types = start.params.iter().map(|(_, _, ty)| ty.clone()).collect();
        let sig =
            FnType { params: types, return_type: caught, error_type: error, is_closure: false, ..f.clone() }.to_sig("");
        self.closures.push(start);
        let given: Vec<CallArg> = closure
            .taken
            .iter()
            .rev()
            .map(|taken| CallArg { name: None, value: taken.place.clone(), span: taken.place.span })
            .collect();
        self.lower_call_of(IrCallee::Function(name), &sig, Some(value), &given, callee.span)
    }

    /// Lowers `sync.spawn(|| ..)`. The body becomes a function that gets what the closure took as its parameters. So that
    /// closes like the parameters of any function, and also after a crash. They are in the opposite order, as for
    /// `sync.catch_panic`.
    fn lower_spawned_closure(&mut self, callee: &Expr, closure: &Closure, at: Span) -> Option<LocalId> {
        let known = self.registry.expr_types.get(&self.key)?;
        let (f, task) = (known.get(&at)?.as_fn()?.clone(), known.get(&callee.span)?.clone());
        let ExprKind::Ident(spawn) = &callee.kind else { return None };
        let way = if spawn.ends_with("spawn_os") { IrWay::Thread } else { IrWay::Task };
        self.task_count += 1;
        let name = format!("task {} in {}", self.task_count, self.name);
        let mut inside = Self::empty(self.registry, self.key.clone(), name.clone(), &f.return_type, &f.error_type);
        let mut start = Self::empty(self.registry, self.key.clone(), format!("start of {name}"), &task, &None);
        let mut given = Vec::new();
        for taken in closure.taken.iter().rev() {
            let ty = self.place_type(&taken.place)?;
            for lowerer in [&mut inside, &mut start] {
                let id = lowerer.new_local(&taken.name, ty.clone());
                lowerer.params.push((id, taken.name.clone(), ty.clone()));
            }
            let id = inside.params.last().unwrap().0;
            let flag = inside.closes_param(&taken.name, id);
            inside.scopes[0].vars.insert(taken.name.clone(), (id, flag));
            given.push(CallArg { name: None, value: taken.place.clone(), span: taken.place.span });
        }
        inside.lower_closure_body(&closure.body);

        // The code of this one is written out by hand. What it calls is only for those who look at all calls.
        let args = start.params.iter().map(|(id, _, _)| *id).collect();
        let result = inside.fn_result_type();
        let dst = (result != Type::Void).then(|| start.new_local("_result", result.clone()));
        start.emit(IrInst::Call { dst, callee: IrCallee::Function(name.clone()), args, at: Span::default() });
        start.terminate(IrTerm::Unreachable);
        let mut start = start.finish();
        start.starts = Some(IrStart { result, way });

        let types = start.params.iter().map(|(_, _, ty)| ty.clone()).collect();
        let sig = FnType { params: types, return_type: task, error_type: None, ..f }.to_sig("");
        let started = IrCallee::Function(start.name.clone());
        self.closures.append(&mut inside.closures);
        self.closures.push(inside.finish());
        self.closures.push(start);
        self.lower_call_of(started, &sig, None, &given, callee.span)
    }

    /// Makes a closure that only calls `function`, which is a function value or a pointer to one.
    fn closure_from_function(&mut self, function: LocalId, f: &FnType) -> LocalId {
        let mut function = function;
        while let Type::Ref { inner, .. } = &self.locals[function].ty {
            let dst = self.new_local("_deref", (**inner).clone());
            self.emit(IrInst::LoadPlace { dst, place: IrPlace::Deref(function) });
            function = dst;
        }
        let known = match self.blocks[self.cur_bb].insts.last() {
            Some(IrInst::Const { dst, value: IrConst::Function(name) }) if *dst == function => Some(name.clone()),
            _ => None,
        };
        let mut inside = self.new_closure(f, &format!(" of {}", known.as_deref().unwrap_or("a function")));
        let (callee, captured) = match known {
            Some(name) => (IrCallee::Function(name), Vec::new()),
            None => {
                let local = inside.new_local("_fn", self.locals[function].ty.clone());
                inside.closure.as_mut().unwrap().captured.push(local);
                (IrCallee::Value(local), vec![function])
            }
        };
        let mut args = Vec::new();
        for (i, ty) in f.params.iter().enumerate() {
            let id = inside.new_local(format!("_arg{i}"), ty.clone());
            inside.params.push((id, format!("_arg{i}"), ty.clone()));
            args.push(id);
        }
        let result = inside.fn_result_type();
        let dst = (result != Type::Void).then(|| inside.new_local("_call", result));
        inside.emit(IrInst::Call { dst, callee, args, at: Span::default() });
        inside.terminate(IrTerm::Return(dst));
        self.make_closure(inside, &captured, Type::make_ref(false, Type::Fn(Box::new(f.clone()))))
    }

    fn lower_method_call(
        &mut self,
        object: &Expr,
        method: &Ident,
        args: &[CallArg],
        expected: Option<&Type>,
    ) -> Option<LocalId> {
        let _ = expected;

        // `mk().leaf.get()`: work out `mk()` first, so that the rest of the object is an ordinary
        // place whose type is known.
        let mut base = object;
        while let ExprKind::Field { object: inner, .. }
        | ExprKind::Index { object: inner, .. }
        | ExprKind::Unary { op: UnaryOp::Deref, expr: inner } = &base.kind
        {
            base = inner;
        }
        if !is_place_expr(base) && is_place_expr(object) && self.may_be_a_call(&method.name) {
            let value = self.lower_expr(base, None)?;
            self.lowered.push((base.span, value));
            let out = self.lower_method_on(object, method, args);
            self.lowered.pop();
            return out;
        }
        self.lower_method_on(object, method, args)
    }

    fn lower_method_on(
        &mut self,
        object: &Expr,
        method: &Ident,
        args: &[CallArg],
    ) -> Option<LocalId> {
        // A method declared inside a struct or enum.
        if self.place_type(object).is_some_and(|ty| self.registry.method(&ty, &method.name).is_some())
        {
            let (place, ty, _) = self.lower_place_with_ty(object)?;
            let sig = self.registry.method(&ty, &method.name).cloned()?;
            let receiver = self.lower_receiver(&sig, object, place, ty)?;
            return self.lower_user_call(&sig, Some(receiver), args, method.span);
        }
        // `text.split(",")`
        if let Some(op) = TextOp::method(&method.name)
            && self.place_type(object).is_some_and(|ty| ty.behind_pointers().is_text())
        {
            let (place, ty, _) = self.lower_place_with_ty(object)?;
            let text = self.lower_text(op.changes(), place, ty);
            return self.lower_text_op(op, Some(text), args, method.span);
        }
        // `line.split(",")` for bytes
        if let Some(op) = self.place_type(object).and_then(|ty| self.bytes_op(&method.name, &ty, args)) {
            let (place, ty, _) = self.lower_place_with_ty(object)?;
            return self.lower_bytes_op(op, object, (place, ty), args, method.span);
        }
        if (!is_place_expr(object) || self.is_value_of_type(object)) && self.may_be_a_call(&method.name) {
            let value = self.lower_expr(object, None)?;
            let ty = self.locals[value].ty.clone();
            if let Some(op) = TextOp::method(&method.name)
                && ty.behind_pointers().is_text()
            {
                let text = self.lower_text(op.changes(), IrPlace::Local(value), ty);
                return self.lower_text_op(op, Some(text), args, method.span);
            }
            if let Some(op) = self.bytes_op(&method.name, &ty, args) {
                return self.lower_bytes_op(op, object, (IrPlace::Local(value), ty), args, method.span);
            }
            if let Some(sig) = self.registry.method(&ty, &method.name).cloned() {
                let receiver = self.lower_receiver(&sig, object, IrPlace::Local(value), ty)?;
                return self.lower_user_call(&sig, Some(receiver), args, method.span);
            }
            return self.lower_builtin_method(object, Some(value), method, args);
        }
        self.lower_builtin_method(object, None, method, args)
    }

    /// True for something with a dot that isn't in memory: `Light.Red`, a variant without fields, and `int.max`.
    fn is_value_of_type(&self, expr: &Expr) -> bool {
        let ExprKind::Field { object, field } = &expr.kind else { return false };
        let ExprKind::Ident(name) = &object.kind else { return false };
        if self.lookup_var(name).is_some() {
            return false;
        }
        let is_number = IntType::from_name(name).is_some() || FloatType::from_name(name).is_some();
        let def = self.registry.enums.get(name);
        is_number || def.is_some_and(|def| def.variants.iter().any(|variant| variant.name == field.name))
    }

    /// True if a method with this name can be a call of a function, declared or for text.
    fn may_be_a_call(&self, name: &str) -> bool {
        TextOp::method(name).is_some() || TextOp::of_bytes(name).is_some() || self.registry.has_method_named(name)
    }

    fn lower_text_op(&mut self, op: TextOp, text: Option<LocalId>, args: &[CallArg], at: Span) -> Option<LocalId> {
        // `out.push_str(f"{x}")` needs no text of its own for `f"{x}"`.
        if let (TextOp::PushStr, Some(out), [CallArg { value, .. }]) = (op, text, args)
            && let ExprKind::Format(parts) = &value.kind
        {
            let parts = self.lower_format_parts(parts);
            if has_steps(&parts) {
                // One of the values can hold the text itself, so all of them are shown before it changes.
                let made = self.lower_steps(parts, Printed::No);
                let view = self.new_local("_sview", Type::StrView);
                self.emit(IrInst::StrAsView { dst: view, str_val: made, is_ref: false });
                self.emit(IrInst::Call { dst: None, callee: IrCallee::Text(op), args: vec![out, view], at });
                self.drop_temp_now(made);
                return None;
            }
            self.emit(IrInst::AddFormat { text: out, parts, printed: Printed::No });
            return None;
        }
        self.lower_call_of(IrCallee::Text(op), &op.sig(), text, args, at)
    }

    /// Bytes as if they were a `&str`, for everything that works the same for both.
    fn lower_bytes_as_text(&mut self, bytes: LocalId) -> LocalId {
        let bytes = self.coerce_if_needed(bytes, &bytes_view());
        let dst = self.new_local("_bytes_text", Type::StrView);
        self.emit(IrInst::Call { dst: Some(dst), callee: IrCallee::Text(TextOp::AsText), args: vec![bytes], at: Span::default() });
        dst
    }

    /// `line.split(",")` and the other functions of text for the bytes at `place`.
    fn lower_bytes_op(&mut self, op: TextOp, object: &Expr, (place, ty): (IrPlace, Type), args: &[CallArg], at: Span) -> Option<LocalId> {
        let sig = op.sig_of_bytes();
        let bytes = self.lower_receiver(&sig, object, place, ty)?;
        if op == TextOp::OfBytes {
            return self.lower_text_op(op, Some(bytes), args, at);
        }
        let mut call_args = vec![self.lower_bytes_as_text(bytes)];
        for CallArg { value, .. } in args {
            call_args.push(match &value.kind {
                ExprKind::Literal(lit @ Literal::Str(_)) => self.lower_literal(lit, false, None),
                _ => {
                    let given = self.lower_expr(value, Some(&bytes_view()))?;
                    self.lower_bytes_as_text(given)
                }
            });
        }
        let result = sig.result();
        let dst = match op {
            TextOp::TrimBytes => self.new_local("_trim", Type::StrView),
            _ => self.new_local("_call", result),
        };
        if op == TextOp::LinesOfBytes {
            self.emit(IrInst::StrLines { dst, s: call_args[0], is_owned: false, is_ref: false });
        } else {
            self.emit(IrInst::Call { dst: Some(dst), callee: IrCallee::Text(op), args: call_args, at });
        }
        if op == TextOp::TrimBytes {
            return Some(self.lower_as_bytes(dst));
        }
        self.register_temp(dst);
        Some(dst)
    }

    /// The function of text that this is for bytes of the type `ty`.
    fn bytes_op(&self, name: &str, ty: &Type, args: &[CallArg]) -> Option<TextOp> {
        let op = TextOp::of_bytes(name).filter(|_| is_bytes(ty.behind_pointers()))?;
        let is_several = |arg: &CallArg| {
            let known = self.registry.expr_types.get(&self.key);
            known.and_then(|types| types.get(&arg.value.span)) == Some(&bytes_view())
        };
        (!op.can_take_item() || args.first().is_some_and(is_several)).then_some(op)
    }

    /// The bytes of the `&str` in `text`.
    fn lower_as_bytes(&mut self, text: LocalId) -> LocalId {
        let dst = self.new_local("_bytes", bytes_view());
        self.emit(IrInst::Call { dst: Some(dst), callee: IrCallee::Text(TextOp::Bytes), args: vec![text], at: Span::default() });
        dst
    }

    /// The text at `place` or behind its pointers, as a `&str`, or as a `&mut str` for something that `changes` it.
    fn lower_text(&mut self, changes: bool, place: IrPlace, ty: Type) -> LocalId {
        let (place, ty) = self.place_behind_pointers(place, ty);
        let pointer = match &ty {
            Type::StrView => {
                let view = self.new_local("_self", ty);
                self.emit(IrInst::LoadPlace { dst: view, place });
                return view;
            }
            Type::Ref { .. } => {
                let pointer = self.new_local("_self", ty);
                self.emit(IrInst::LoadPlace { dst: pointer, place });
                pointer
            }
            _ => {
                let inner = Box::new(ty);
                let pointer = self.new_local("_self", Type::Ref { mutable: changes, inner });
                self.emit(IrInst::AddrOf { dst: pointer, place, mutable: changes });
                pointer
            }
        };
        if changes {
            return pointer;
        }
        let view = self.new_local("_self", Type::StrView);
        self.emit(if self.locals[pointer].ty.behind_pointers() == &Type::StrView {
            IrInst::LoadPlace { dst: view, place: IrPlace::Deref(pointer) }
        } else {
            IrInst::StrAsView { dst: view, str_val: pointer, is_ref: true }
        });
        view
    }

    /// The value of `expr`, if it is the start of a method's object and was worked out already.
    fn already_lowered(&self, expr: &Expr) -> Option<LocalId> {
        let found = self.lowered.iter().rev().find(|(span, _)| *span == expr.span)?;
        (!is_place_expr(expr)).then_some(found.1)
    }

    /// The type of a place expression, worked out without lowering anything.
    fn place_type(&self, expr: &Expr) -> Option<Type> {
        let base_of = |mut ty: Type| {
            while let Type::Ref { inner, .. } = ty {
                ty = *inner;
            }
            ty
        };
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some((id, _)) = self.lookup_var(name) {
                    Some(self.locals[id].ty.clone())
                } else {
                    self.registry.consts.get(name).map(|c| c.ty.clone())
                }
            }
            _ if self.already_lowered(expr).is_some() => {
                let id = self.already_lowered(expr)?;
                Some(self.locals[id].ty.clone())
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => match self.place_type(inner)? {
                Type::StrView => Some(Type::Str),
                Type::Ref { inner, .. } => Some(*inner),
                _ => None,
            },
            ExprKind::Field { object, field } => {
                let Type::Struct(name) = base_of(self.place_type(object)?) else {
                    return None;
                };
                let def = self.registry.structs.get(&name)?;
                let (_, ty, _) = def.fields.iter().find(|(n, _, _)| *n == field.name)?;
                Some(ty.clone())
            }
            ExprKind::Index { object, index } => match base_of(self.place_type(object)?) {
                Type::Str | Type::StrView if matches!(index.kind, ExprKind::Range { .. }) => Some(Type::StrView),
                Type::List(item) | Type::Array(item, _) if matches!(index.kind, ExprKind::Range { .. }) => {
                    Some(Type::make_ref(false, Type::List(item)))
                }
                Type::List(elem) | Type::Array(elem, _) => Some(*elem),
                Type::Map(_, value) => Some(*value),
                _ => None,
            },
            _ => None,
        }
    }

    /// Makes the value passed as `self`: a pointer to `place` for `&self` and `&mut self`, or the
    /// object itself for `self`.
    fn lower_receiver(
        &mut self,
        sig: &FnSig,
        object: &Expr,
        place: IrPlace,
        ty: Type,
    ) -> Option<LocalId> {
        let self_ty = sig.params[0].1.clone();
        // `&self` in an `impl` for `str`
        if self_ty == Type::StrView {
            return Some(self.lower_text(false, place, ty));
        }
        let Type::Ref { mutable, .. } = self_ty else {
            return match place {
                IrPlace::Local(id) if !is_place_expr(object) || self.is_value_of_type(object) => Some(id),
                _ => self.lower_expr_move(object, Some(&self_ty)),
            };
        };
        // `Light.Red` has nothing to free, but the method can put something into it: `*self = Light.Off(why: ..)`.
        if let IrPlace::Local(id) = place
            && mutable
            && self.is_value_of_type(object)
        {
            self.register_temp(id);
        }
        let mut ptr = match &ty {
            Type::Ref { .. } => {
                let loaded = self.new_local("_self", ty.clone());
                self.emit(IrInst::LoadPlace { dst: loaded, place });
                loaded
            }
            _ => {
                let taken = self.new_local("_self", Type::make_ref(mutable, ty.clone()));
                self.emit(IrInst::AddrOf {
                    dst: taken,
                    place,
                    mutable,
                });
                taken
            }
        };
        // Follow pointers to pointers down to the last one.
        while let Type::Ref { inner, .. } = self.locals[ptr].ty.clone()
            && matches!(*inner, Type::Ref { .. })
        {
            let next = self.new_local("_self", *inner);
            self.emit(IrInst::LoadPlace {
                dst: next,
                place: IrPlace::Deref(ptr),
            });
            ptr = next;
        }
        Some(self.coerce_if_needed(ptr, &self_ty))
    }

    fn lower_list_op(
        &mut self,
        op: ListOp,
        list: IrPlace,
        auto_deref: bool,
        item: &Type,
        args: &[CallArg],
    ) -> Option<LocalId> {
        let mut values = Vec::new();
        for (arg, (_, ty)) in args.iter().zip(op.params(item)) {
            let Some(ty) = ty else {
                values.push(self.lower_index_value(&arg.value)?);
                continue;
            };
            let value = self.lower_expr_move(&arg.value, Some(&ty))?;
            values.push(self.coerce_if_needed(value, &ty));
        }
        let dst = (op == ListOp::Remove).then(|| self.new_local("_removed", Type::Optional(Box::new(item.clone()))));
        let at = args.first().map_or(Span::default(), |arg| arg.value.span);
        self.emit(IrInst::ListChange { op, dst, list, auto_deref, args: values.clone(), elem_ty: item.clone(), at });
        // Only now, because `insert` can fail before it takes the value.
        values.into_iter().for_each(|value| self.consume_temp(value));
        if let Some(dst) = dst {
            self.register_temp(dst);
        }
        dst
    }

    /// Lowers `xs.retain(f)` and `xs.sort_by(f)`.
    fn lower_on_list(
        &mut self,
        op: ItemsOp,
        name: Span,
        object: &Expr,
        lowered: Option<LocalId>,
        args: &[CallArg],
    ) -> Option<LocalId> {
        let (place, ty, _) = self.lower_object_place(object, lowered)?;
        let (place, ty) = self.place_behind_pointers(place, ty);
        let list = ty.behind_pointers().clone();
        let (Type::List(item) | Type::Array(item, _)) = &list else {
            return None;
        };
        let item = (**item).clone();
        let gets = self.registry.expr_types.get(&self.key)?.get(&name.hidden(0))?.clone();
        let sig = FnSig::on_list(op, list, gets);
        let list = self.lower_receiver(&sig, object, place, ty)?;
        self.lower_call_of(IrCallee::List { op, item, function: None }, &sig, Some(list), args, name)
    }

    /// Lowers `map.next_key(&mut at)`. `at` counts the slots of the table that are done.
    fn lower_next_key(&mut self, object: &Expr, lowered: Option<LocalId>, args: &[CallArg]) -> Option<LocalId> {
        let (place, ty, _) = self.lower_object_place(object, lowered)?;
        let (place, ty) = self.place_behind_pointers(place, ty);
        let is_pointer = matches!(ty, Type::Ref { .. });
        let Type::Map(key_ty, _) = ty.behind_pointers().clone() else {
            return None;
        };
        let map = self.new_local("_map", if is_pointer { ty } else { Type::make_ref(false, ty) });
        self.emit(if is_pointer {
            IrInst::LoadPlace { dst: map, place }
        } else {
            IrInst::AddrOf { dst: map, place, mutable: false }
        });
        let usize_ty = Type::Int(IntType::Usize);
        let at_ty = Type::make_ref(true, usize_ty.clone());
        let at = self.lower_expr_move(&args[0].value, Some(&at_ty))?;
        let at = self.coerce_if_needed(at, &at_ty);

        let pos = self.new_local("_pos", usize_ty);
        self.emit(IrInst::LoadPlace { dst: pos, place: IrPlace::Deref(at) });
        let found = self.new_local("_found", Type::Bool);
        self.emit(IrInst::MapNext { found, pos, map });
        self.emit(IrInst::StorePlace { place: IrPlace::Deref(at), val: pos });

        let opt_ty = Type::Optional(Box::new(Type::make_ref(false, (*key_ty).clone())));
        let dst = self.new_local("_key", opt_ty.clone());
        let (some_bb, none_bb, done_bb) = (self.new_block(), self.new_block(), self.new_block());
        self.terminate(IrTerm::Branch { cond: found, then_bb: some_bb, else_bb: none_bb });
        self.switch_to(some_bb);
        let mut key = self.new_local("_entry", Type::Ref { mutable: false, inner: key_ty.clone() });
        self.emit(IrInst::MapEntry { dst: key, map, pos, is_key: true });
        if *key_ty == Type::Str {
            let view = self.new_local("_entry", Type::StrView);
            self.emit(IrInst::StrAsView { dst: view, str_val: key, is_ref: true });
            key = view;
        }
        self.emit(IrInst::MakeSome { dst, val: key, opt_ty: opt_ty.clone() });
        self.terminate(IrTerm::Jump(done_bb));
        self.switch_to(none_bb);
        self.emit(IrInst::MakeNone { dst, opt_ty });
        self.terminate(IrTerm::Jump(done_bb));
        self.switch_to(done_bb);
        Some(dst)
    }

    /// Lowers the built-in `replace(&mut place, value)`. The old value isn't dropped: it is the result.
    fn lower_replace(&mut self, args: &[CallArg]) -> Option<LocalId> {
        let pointer = self.lower_expr_move(&args[0].value, None)?;
        let Type::Ref { inner: ty, .. } = self.locals[pointer].ty.clone() else {
            return None;
        };
        let value = self.lower_expr_move(&args[1].value, Some(&ty))?;
        let value = self.coerce_if_needed(value, &ty);
        self.consume_temp(value);
        let old = self.new_local("_old", *ty);
        self.emit(IrInst::LoadPlace { dst: old, place: IrPlace::Deref(pointer) });
        self.emit(IrInst::StorePlace { place: IrPlace::Deref(pointer), val: value });
        self.register_temp(old);
        Some(old)
    }

    /// Lowers a call to a built-in method. `lowered` is the object when it was already worked out.
    fn lower_builtin_method(
        &mut self,
        object: &Expr,
        lowered: Option<LocalId>,
        method: &Ident,
        args: &[CallArg],
    ) -> Option<LocalId> {
        let is_copy = method.name == "copy";

        // `.take()` operates on a mutable place directly.
        if method.name == "take" {
            let (place, ty, _) = self.lower_object_place(object, lowered)?;
            let (mut place, mut ty) = self.place_behind_pointers(place, ty);
            if let Type::Ref { inner, .. } = &ty {
                let inside = (**inner).clone();
                let pointer = self.new_local("_mref", ty);
                self.emit(IrInst::LoadPlace { dst: pointer, place });
                (place, ty) = (IrPlace::Deref(pointer), inside);
            }
            let dst = self.new_local("_take", ty.clone());
            self.emit(IrInst::TakeOptional {
                dst,
                place,
                opt_ty: ty,
            });
            self.register_temp(dst);
            return Some(dst);
        }

        if method.name == "next_key" {
            return self.lower_next_key(object, lowered, args);
        }

        // Direct `.byte(idx)` on a local `str` / `&str` variable preserves the original
        // receiver local so loop bounds-check elision and data-pointer hoisting apply.
        if method.name == "byte"
            && args.len() == 1
            && lowered.is_none()
            && self.already_lowered(object).is_none()
            && let Some(sname) = unwrap_derefs_ident(object)
            && let Some((sid, _)) = self.lookup_var(sname)
        {
            let sty = self.locals[sid].ty.clone();
            let text_shape = match &sty {
                Type::Str => Some((true, false)),
                Type::StrView => Some((false, false)),
                Type::Ref { inner, .. } => match inner.as_ref() {
                    Type::Str => Some((true, true)),
                    Type::StrView => Some((false, true)),
                    _ => None,
                },
                _ => None,
            };
            if let Some((is_owned, is_ref)) = text_shape {
                let pat = self.extract_index_pattern(&args[0].value);
                let elided = pat.is_some_and(|p| self.is_bounds_elided(sid, p));
                let index = self.lower_index_value(&args[0].value)?;
                let dst = self.new_local("_byte", Type::Optional(Box::new(Type::Int(IntType::U8))));
                self.emit(IrInst::StrByte {
                    dst,
                    s: sid,
                    is_owned,
                    is_ref,
                    index,
                    bounds_elided: elided,
                });
                return Some(dst);
            }
        }

        if let Some(op) = ItemsOp::method(&method.name) {
            return self.lower_on_list(op, method.span, object, lowered, args);
        }

        if let Some(op) = NumberOp::method(&method.name)
            && let Some((data, data_ty, _)) = self.lower_object_place(object, lowered)
        {
            let (data, ty) = self.place_behind_pointers(data, data_ty);
            let (data_ty, auto_deref) = unwrap_ref_type(&ty);
            return self.lower_number_op(op, data, auto_deref, data_ty, args);
        }

        // Mutating list/array/map methods need a place.
        let list_op = ListOp::method(&method.name);
        if (list_op.is_some() || matches!(method.name.as_str(), "push" | "pop" | "swap" | "reserve" | "get_or_insert"))
            && let Some((place, pty, _)) = self.lower_object_place(object, lowered)
        {
            let (place, pty) = self.place_behind_pointers(place, pty);
            let (base_ty, deref) = unwrap_ref_type(&pty);
            if let (Type::List(item), Some(op)) = (&base_ty, list_op) {
                return self.lower_list_op(op, place, deref, item, args);
            }
            if method.name == "reserve" && matches!(base_ty, Type::List(_) | Type::Str | Type::Map(..)) {
                let more = self.lower_index_value(&args[0].value)?;
                let at = args[0].value.span;
                self.emit(IrInst::Reserve { object: place, auto_deref: deref, ty: base_ty, more, at });
                return None;
            }
            match (base_ty, method.name.as_str()) {
                (Type::List(elem_ty), "push") => {
                    let v = self.lower_expr_move(&args[0].value, Some(&elem_ty))?;
                    let cv = self.coerce_if_needed(v, &elem_ty);
                    self.emit(IrInst::ListPush {
                        list: place,
                        auto_deref: deref,
                        val: cv,
                        elem_ty: *elem_ty,
                    });
                    self.consume_temp(cv);
                    return None;
                }
                (Type::List(elem_ty), "pop") => {
                    let dst = self.new_local("_pop", Type::Optional(elem_ty.clone()));
                    self.emit(IrInst::ListPop {
                        dst,
                        list: place,
                        auto_deref: deref,
                        elem_ty: *elem_ty,
                    });
                    self.register_temp(dst);
                    return Some(dst);
                }
                (Type::List(elem_ty), "swap") => {
                    let i = self.lower_index_value(&args[0].value)?;
                    let j = self.lower_index_value(&args[1].value)?;
                    self.emit(IrInst::ListSwap {
                        list: place,
                        auto_deref: deref,
                        i,
                        j,
                        elem_ty: *elem_ty,
                        at: [args[0].value.span, args[1].value.span],
                    });
                    return None;
                }
                (Type::Array(elem_ty, len), "swap") => {
                    let i = self.lower_index_value(&args[0].value)?;
                    let j = self.lower_index_value(&args[1].value)?;
                    self.emit(IrInst::ArraySwap {
                        arr: place,
                        auto_deref: deref,
                        i,
                        j,
                        elem_ty: *elem_ty,
                        len,
                        at: [args[0].value.span, args[1].value.span],
                    });
                    return None;
                }
                (Type::Map(k_ty, v_ty), "get_or_insert") => {
                    let key = self.lower_key_to_insert(&args[0].value, &k_ty)?;
                    let value = self.lower_expr_move(&args[1].value, Some(&v_ty))?;
                    let val = self.coerce_if_needed(value, &v_ty);
                    let dst = self.new_local("_value", Type::make_ref(true, (*v_ty).clone()));
                    self.emit(IrInst::MapGetOrInsert {
                        dst,
                        map: place,
                        auto_deref: deref,
                        key,
                        val,
                        key_ty: *k_ty,
                        val_ty: *v_ty,
                    });
                    self.consume_temp(key);
                    self.consume_temp(val);
                    return Some(dst);
                }
                (Type::Map(k_ty, v_ty), "remove") => {
                    let kc = self.lower_map_lookup_key(&args[0].value, &k_ty)?;
                    let dst = self.new_local("_rem", Type::Optional(v_ty.clone()));
                    self.emit(IrInst::MapRemove {
                        dst,
                        map: place,
                        auto_deref: deref,
                        key: kc,
                        key_ty: *k_ty,
                        val_ty: *v_ty,
                    });
                    self.register_temp(dst);
                    return Some(dst);
                }
                _ => {}
            }
        }

        // Place-based read methods (`.get`, `.first`, `.last`, `.slice`, `.len`, `.is_empty`, `.sum`, `.min`, `.max`) on fixed arrays must borrow the
        // original storage directly (never copy a stack array by value before taking `&arr->data[i]`).
        if matches!(method.name.as_str(), "get" | "first" | "last" | "slice" | "len" | "is_empty" | "sum" | "min" | "max")
            && is_place_expr(object)
            && let Some((place, pty, _)) = self.lower_place_with_ty(object)
        {
            let mut base = pty.clone();
            let mut ref_depth = 0usize;
            while let Type::Ref { inner, .. } = base {
                base = *inner;
                ref_depth += 1;
            }
            if let Type::Array(elem_ty, len) = base {
                match method.name.as_str() {
                    "len" => {
                        if !matches!(place, IrPlace::Local(_) | IrPlace::Const(_)) {
                            let tmp_ptr = self.new_local(
                                "_arr_chk",
                                Type::Ref {
                                    mutable: false,
                                    inner: Box::new(pty),
                                },
                            );
                            self.emit(IrInst::AddrOf {
                                dst: tmp_ptr,
                                place,
                                mutable: false,
                            });
                        }
                        let dst = self.new_local("_alen", Type::Int(IntType::Usize));
                        self.emit(IrInst::Const {
                            dst,
                            value: IrConst::Int(len as u128, false, IntType::Usize),
                        });
                        return Some(dst);
                    }
                    "is_empty" => {
                        if !matches!(place, IrPlace::Local(_) | IrPlace::Const(_)) {
                            let tmp_ptr = self.new_local(
                                "_arr_chk",
                                Type::Ref {
                                    mutable: false,
                                    inner: Box::new(pty),
                                },
                            );
                            self.emit(IrInst::AddrOf {
                                dst: tmp_ptr,
                                place,
                                mutable: false,
                            });
                        }
                        let dst = self.new_local("_aempty", Type::Bool);
                        self.emit(IrInst::Const {
                            dst,
                            value: IrConst::Bool(len == 0),
                        });
                        return Some(dst);
                    }
                    "slice" => return self.lower_slice(place, pty, args),
                    "get" | "first" | "last" | "sum" | "min" | "max" => {
                        let arr_ptr = if ref_depth == 0 {
                            let p = self.new_local(
                                "_arr_ptr",
                                Type::Ref {
                                    mutable: false,
                                    inner: Box::new(pty),
                                },
                            );
                            self.emit(IrInst::AddrOf {
                                dst: p,
                                place,
                                mutable: false,
                            });
                            p
                        } else {
                            let mut cur = self.new_local("_arr_ref", pty.clone());
                            self.emit(IrInst::LoadPlace { dst: cur, place });
                            let mut cur_ty = pty;
                            for _ in 1..ref_depth {
                                if let Type::Ref { inner, .. } = cur_ty {
                                    let next = self.new_local("_arr_ref", (*inner).clone());
                                    self.emit(IrInst::LoadPlace {
                                        dst: next,
                                        place: IrPlace::Deref(cur),
                                    });
                                    cur = next;
                                    cur_ty = *inner;
                                }
                            }
                            cur
                        };
                        if let Some(op) = TotalOp::method(&method.name) {
                            return Some(self.lower_total(op, method, arr_ptr, Some(len), *elem_ty, true));
                        }
                        let idx = self.lower_position_in_array(method, args, len)?;
                        let ref_ty = Type::make_ref(false, (*elem_ty).clone());
                        let dst = self.new_local("_aget", Type::Optional(Box::new(ref_ty)));
                        self.emit(IrInst::ArrayGet {
                            dst,
                            arr_ptr,
                            index: idx,
                            elem_ty: *elem_ty,
                            len,
                        });
                        return Some(dst);
                    }
                    _ => {}
                }
            } else {
                // Already lowered `place` for non-array (`str`, `[T]`, `[K: V]`): load without re-evaluating `object`.
                let recv = self.new_local("_recv", pty.clone());
                self.emit(IrInst::LoadPlace { dst: recv, place });
                return self.lower_method_call_on_recv(recv, pty, method, args, None);
            }
        }

        let recv = match lowered {
            Some(value) => value,
            None => self.lower_expr(object, None)?,
        };
        let recv_ty = self.locals[recv].ty.clone();
        self.lower_method_call_on_recv(recv, recv_ty, method, args, is_copy.then_some(object.span))
    }

    /// The copy of a `&T?`: a `T?` with a copy of what the pointer leads to.
    fn lower_copy_behind_optional(&mut self, opt: LocalId, pointer: &Type, dst_ty: Type) -> LocalId {
        let dst = self.new_local("_clone", dst_ty.clone());
        let (some_bb, none_bb, done_bb) = (self.new_block(), self.new_block(), self.new_block());
        let opt_ty = Type::Optional(Box::new(pointer.clone()));
        let is_some = self.new_local("_is_some", Type::Bool);
        self.emit(IrInst::IsSome { dst: is_some, opt, opt_ty: opt_ty.clone() });
        self.terminate(IrTerm::Branch { cond: is_some, then_bb: some_bb, else_bb: none_bb });
        self.switch_to(some_bb);
        let from = self.new_local("_pointer", pointer.clone());
        self.emit(IrInst::UnwrapSome { dst: from, opt, opt_ty });
        let copy = self.new_local("_clone", pointer.copied());
        self.emit(IrInst::CloneVal { dst: copy, src: from, src_ty: pointer.clone(), dst_ty: pointer.copied() });
        self.emit(IrInst::MakeSome { dst, val: copy, opt_ty: dst_ty.clone() });
        self.terminate(IrTerm::Jump(done_bb));
        self.switch_to(none_bb);
        self.emit(IrInst::MakeNone { dst, opt_ty: dst_ty });
        self.terminate(IrTerm::Jump(done_bb));
        self.switch_to(done_bb);
        self.register_temp(dst);
        dst
    }

    /// `xs.sum()`, `xs.min()` or `xs.max()`, for a list or for a pointer to an array of `array` items.
    fn lower_total(
        &mut self,
        op: TotalOp,
        method: &Ident,
        list: LocalId,
        array: Option<usize>,
        elem_ty: Type,
        is_ref: bool,
    ) -> LocalId {
        let copies = self.registry.copies_item(&elem_ty, method.span.hidden(0));
        let dst = self.new_local("_total", op.result(&elem_ty, copies));
        self.emit(IrInst::ListTotal { dst, op, list, array, elem_ty, is_ref, at: method.span });
        dst
    }

    /// Every built-in method that only reads its value gives something.
    fn lower_method_call_on_recv(
        &mut self,
        recv: LocalId,
        recv_ty: Type,
        method: &Ident,
        args: &[CallArg],
        copied: Option<Span>,
    ) -> Option<LocalId> {
        let out = self.lower_method_of_type(recv, recv_ty, method, args, copied);
        if out.is_none() && !self.terminated {
            no_code(method.span);
        }
        out
    }

    fn lower_method_of_type(
        &mut self,
        recv: LocalId,
        recv_ty: Type,
        method: &Ident,
        args: &[CallArg],
        copied: Option<Span>,
    ) -> Option<LocalId> {
        // `.copy()`
        if let Some(object) = copied {
            // In generic code, a copy of a `T` is a `T`, also where that is a pointer.
            if self.registry.pointer_sites.contains(&object) && recv_ty.copied() != recv_ty {
                let dst = self.new_local("_copy", recv_ty);
                self.emit(IrInst::CopyLocal { dst, src: recv });
                return Some(dst);
            }
            // `lower_expr_inner` makes a `str` of it.
            if matches!(recv_ty, Type::Ref { mutable: true, .. }) && recv_ty.behind_pointers().is_text() {
                return Some(self.value_to_compare(recv));
            }
            let dst_ty = recv_ty.copied();
            if let (Type::Optional(pointer), true) = (&recv_ty, dst_ty != recv_ty) {
                return Some(self.lower_copy_behind_optional(recv, pointer, dst_ty));
            }
            let dst = self.new_local("_clone", dst_ty.clone());
            self.emit(IrInst::CloneVal {
                dst,
                src: recv,
                src_ty: recv_ty,
                dst_ty,
            });
            self.register_temp(dst);
            return Some(dst);
        }

        // Optional `.is_some()` / `.is_none()`
        if matches!(method.name.as_str(), "is_some" | "is_none") {
            let recv = self.value_behind_pointers(recv);
            let (recv, recv_ty) = match self.locals[recv].ty.clone() {
                Type::Ref { inner, .. } => {
                    let value = self.new_local("_deref", (*inner).clone());
                    self.emit(IrInst::LoadPlace {
                        dst: value,
                        place: IrPlace::Deref(recv),
                    });
                    (value, *inner)
                }
                ty => (recv, ty),
            };
            let is_some = self.new_local("_is_some", Type::Bool);
            self.emit(IrInst::IsSome {
                dst: is_some,
                opt: recv,
                opt_ty: recv_ty,
            });
            if method.name == "is_some" {
                return Some(is_some);
            }
            let is_none = self.new_local("_is_none", Type::Bool);
            self.emit(IrInst::Unary {
                dst: is_none,
                op: UnaryOp::Not,
                val: is_some,                at: Span::default(),
            });
            return Some(is_none);
        }

        let recv = self.value_behind_pointers(recv);
        let (base_ty, is_ref) = unwrap_ref_type(&self.locals[recv].ty);
        if let Some(op) = LetterOp::method(&method.name)
            && LetterOp::is_for(&base_ty)
        {
            let pred = if base_ty == Type::Char { Pred::Char(op) } else { Pred::Byte(op) };
            let mut val = recv;
            if is_ref {
                val = self.new_local("_deref", base_ty);
                self.emit(IrInst::LoadPlace { dst: val, place: IrPlace::Deref(recv) });
            }
            let dst = self.new_local("_is", Type::Bool);
            self.emit(IrInst::Is { dst, val, pred });
            return Some(dst);
        }
        match base_ty {
            Type::Float(ft) => {
                let recv = if is_ref {
                    let value = self.new_local("_deref", base_ty);
                    self.emit(IrInst::LoadPlace {
                        dst: value,
                        place: IrPlace::Deref(recv),
                    });
                    value
                } else {
                    recv
                };
                match method.name.as_str() {
                    "is_nan" | "is_inf" | "is_finite" => {
                        let pred = match method.name.as_str() {
                            "is_nan" => Pred::Nan,
                            "is_inf" => Pred::Inf,
                            _ => Pred::Finite,
                        };
                        let dst = self.new_local("_fpred", Type::Bool);
                        self.emit(IrInst::Is {
                            dst,
                            val: recv,
                            pred,
                        });
                        Some(dst)
                    }
                    "abs" | "sqrt" | "floor" | "ceil" | "round" | "trunc" => {
                        let op = match method.name.as_str() {
                            "abs" => FloatMathUnary::Abs,
                            "sqrt" => FloatMathUnary::Sqrt,
                            "floor" => FloatMathUnary::Floor,
                            "ceil" => FloatMathUnary::Ceil,
                            "trunc" => FloatMathUnary::Trunc,
                            _ => FloatMathUnary::Round,
                        };
                        let dst = self.new_local("_fmath", Type::Float(ft));
                        self.emit(IrInst::FloatMathUnary {
                            dst,
                            val: recv,
                            op,
                            ty: ft,
                        });
                        Some(dst)
                    }
                    "clamp" => self.lower_clamp(recv, &Type::Float(ft), args, method.span),
                    "min" | "max" => {
                        let op = if method.name == "min" {
                            FloatMathBinary::Min
                        } else {
                            FloatMathBinary::Max
                        };
                        let right = self.lower_expr(&args[0].value, Some(&Type::Float(ft)))?;
                        let dst = self.new_local("_fmath", Type::Float(ft));
                        self.emit(IrInst::FloatMathBinary {
                            dst,
                            left: recv,
                            right,
                            op,
                            ty: ft,
                        });
                        Some(dst)
                    }
                    _ => None,
                }
            }
            Type::Int(it) => {
                let recv = if is_ref {
                    let value = self.new_local("_deref", base_ty);
                    self.emit(IrInst::LoadPlace {
                        dst: value,
                        place: IrPlace::Deref(recv),
                    });
                    value
                } else {
                    recv
                };
                let alone = match method.name.as_str() {
                    "abs" => Some(IntUnaryOp::Abs),
                    "count_ones" => Some(IntUnaryOp::CountOnes),
                    "leading_zeros" => Some(IntUnaryOp::LeadingZeros),
                    "trailing_zeros" => Some(IntUnaryOp::TrailingZeros),
                    _ => None,
                };
                if let Some(op) = alone {
                    let dst = self.new_local("_iunary", Type::Int(it));
                    self.emit(IrInst::IntUnary {
                        dst,
                        val: recv,
                        op,
                        ty: it,
                    });
                    return Some(dst);
                }
                if method.name == "clamp" {
                    return self.lower_clamp(recv, &Type::Int(it), args, method.span);
                }
                let op = match method.name.as_str() {
                    "min" => IntMathOp::Min,
                    "max" => IntMathOp::Max,
                    "wrapping_add" => IntMathOp::WrappingAdd,
                    "wrapping_sub" => IntMathOp::WrappingSub,
                    "wrapping_mul" => IntMathOp::WrappingMul,
                    "checked_add" => IntMathOp::CheckedAdd,
                    "checked_sub" => IntMathOp::CheckedSub,
                    "checked_mul" => IntMathOp::CheckedMul,
                    "saturating_add" => IntMathOp::SaturatingAdd,
                    "saturating_sub" => IntMathOp::SaturatingSub,
                    "saturating_mul" => IntMathOp::SaturatingMul,
                    _ => return None,
                };
                let right = self.lower_expr(&args[0].value, Some(&Type::Int(it)))?;
                let out_ty = match op {
                    IntMathOp::CheckedAdd | IntMathOp::CheckedSub | IntMathOp::CheckedMul => {
                        Type::Optional(Box::new(Type::Int(it)))
                    }
                    _ => Type::Int(it),
                };
                let dst = self.new_local("_imath", out_ty);
                self.emit(IrInst::IntMath {
                    dst,
                    left: recv,
                    right,
                    op,
                    ty: it,
                });
                Some(dst)
            }
            Type::Str | Type::StrView => {
                let is_owned = base_ty == Type::Str;
                match method.name.as_str() {
                    "len" => {
                        let dst = self.new_local("_slen", Type::Int(IntType::Usize));
                        self.emit(IrInst::StrLen {
                            dst,
                            s: recv,
                            is_owned,
                            is_ref,
                        });
                        Some(dst)
                    }
                    "is_empty" => {
                        let l = self.new_local("_slen", Type::Int(IntType::Usize));
                        self.emit(IrInst::StrLen {
                            dst: l,
                            s: recv,
                            is_owned,
                            is_ref,
                        });
                        let z = self.new_local("_z", Type::Int(IntType::Usize));
                        self.emit(IrInst::Const {
                            dst: z,
                            value: IrConst::Int(0, false, IntType::Usize),
                        });
                        let dst = self.new_local("_empty", Type::Bool);
                        self.emit(IrInst::Binary {
                            dst,
                            op: BinaryOp::Eq,
                            left: l,
                            right: z,                            at: Span::default(),
                        });
                        Some(dst)
                    }
                    "trim" => {
                        let dst = self.new_local("_trim", Type::StrView);
                        self.emit(IrInst::StrTrim {
                            dst,
                            s: recv,
                            is_owned,
                            is_ref,
                        });
                        Some(dst)
                    }
                    "lines" => {
                        let dst = self.new_local("_lines", Type::List(Box::new(Type::StrView)));
                        self.emit(IrInst::StrLines {
                            dst,
                            s: recv,
                            is_owned,
                            is_ref,
                        });
                        self.register_temp(dst);
                        Some(dst)
                    }
                    "byte" => {
                        let index = self.lower_index_value(&args[0].value)?;
                        let dst = self.new_local("_byte", Type::Optional(Box::new(Type::Int(IntType::U8))));
                        self.emit(IrInst::StrByte {
                            dst,
                            s: recv,
                            is_owned,
                            is_ref,
                            index,
                            bounds_elided: false,
                        });
                        Some(dst)
                    }
                    "slice" => {
                        let a = self.lower_index_value(&args[0].value)?;
                        let b = self.lower_index_value(&args[1].value)?;
                        let dst = self.new_local("_slice", Type::Optional(Box::new(Type::StrView)));
                        self.emit(IrInst::StrSlice {
                            dst,
                            s: recv,
                            is_owned,
                            is_ref,
                            start: a,
                            end: b,
                            last: None,
                            checked_opt: true,
                            at: Span::default(),
                        });
                        Some(dst)
                    }
                    _ => None,
                }
            }
            Type::List(elem_ty) => match method.name.as_str() {
                "slice" => {
                    let ty = self.locals[recv].ty.clone();
                    self.lower_slice(IrPlace::Local(recv), ty, args)
                }
                "len" => {
                    let parts = self.take_back_parts(recv, false);
                    let dst = self.new_local("_llen", Type::Int(IntType::Usize));
                    self.emit(match parts {
                        Some(TextParts { text, separator, .. }) => {
                            IrInst::PartOf { dst, text, separator, index: None, at: Span::default() }
                        }
                        None => IrInst::ListLen { dst, list: recv, elem_ty: *elem_ty, is_ref },
                    });
                    Some(dst)
                }
                "is_empty" => {
                    let l = self.new_local("_llen", Type::Int(IntType::Usize));
                    self.emit(IrInst::ListLen {
                        dst: l,
                        list: recv,
                        elem_ty: *elem_ty,
                        is_ref,
                    });
                    let z = self.new_local("_z", Type::Int(IntType::Usize));
                    self.emit(IrInst::Const {
                        dst: z,
                        value: IrConst::Int(0, false, IntType::Usize),
                    });
                    let dst = self.new_local("_empty", Type::Bool);
                    self.emit(IrInst::Binary {
                        dst,
                        op: BinaryOp::Eq,
                        left: l,
                        right: z,                        at: Span::default(),
                    });
                    Some(dst)
                }
                "get" | "first" | "last" => {
                    let index = match method.name.as_str() {
                        "get" => Some(self.lower_index_value(&args[0].value)?),
                        _ => None,
                    };
                    let ref_ty = if *elem_ty == Type::Str {
                        Type::StrView
                    } else {
                        Type::Ref {
                            mutable: false,
                            inner: elem_ty.clone(),
                        }
                    };
                    let dst = self.new_local("_get", Type::Optional(Box::new(ref_ty)));
                    let (list, elem_ty) = (recv, *elem_ty);
                    self.emit(match index {
                        Some(index) => IrInst::ListGet { dst, list, index, elem_ty, is_ref },
                        None => IrInst::ListEnd { dst, list, last: method.name == "last", elem_ty, is_ref },
                    });
                    Some(dst)
                }
                name if TotalOp::method(name).is_some() => {
                    let op = TotalOp::method(name).expect("asked just now");
                    Some(self.lower_total(op, method, recv, None, *elem_ty, is_ref))
                }
                "contains" | "index_of" => {
                    let (val, val_is_ref) = self.lower_seq_contains_arg(&args[0].value, &elem_ty)?;
                    let position = method.name == "index_of";
                    let dst = self.new_local("_has", if position { found_at() } else { Type::Bool });
                    self.emit(IrInst::ListContains {
                        dst,
                        position,
                        list: recv,
                        val,
                        elem_ty: *elem_ty,
                        is_ref,
                        val_is_ref,
                    });
                    Some(dst)
                }
                "join" => {
                    let sep = self.lower_map_lookup_key(&args[0].value, &Type::Str)?;
                    let dst = self.new_local("_join", Type::Str);
                    self.emit(IrInst::ListJoin {
                        dst,
                        list: recv,
                        sep,
                        elem_ty: *elem_ty,
                        is_ref,
                    });
                    self.register_temp(dst);
                    Some(dst)
                }
                _ => None,
            },
            Type::Array(elem_ty, len) => match method.name.as_str() {
                "slice" => {
                    let ty = self.locals[recv].ty.clone();
                    self.lower_slice(IrPlace::Local(recv), ty, args)
                }
                "len" => {
                    let dst = self.new_local("_alen", Type::Int(IntType::Usize));
                    self.emit(IrInst::Const {
                        dst,
                        value: IrConst::Int(len as u128, false, IntType::Usize),
                    });
                    Some(dst)
                }
                "is_empty" => {
                    let dst = self.new_local("_aempty", Type::Bool);
                    self.emit(IrInst::Const {
                        dst,
                        value: IrConst::Bool(len == 0),
                    });
                    Some(dst)
                }
                "get" | "first" | "last" | "sum" | "min" | "max" => {
                    let arr_ptr = if is_ref {
                        recv
                    } else {
                        let p = self.new_local(
                            "_arr_ptr",
                            Type::Ref {
                                mutable: false,
                                inner: Box::new(Type::Array(elem_ty.clone(), len)),
                            },
                        );
                        self.emit(IrInst::AddrOf {
                            dst: p,
                            place: IrPlace::Local(recv),
                            mutable: false,
                        });
                        p
                    };
                    if let Some(op) = TotalOp::method(&method.name) {
                        return Some(self.lower_total(op, method, arr_ptr, Some(len), *elem_ty, true));
                    }
                    let idx = self.lower_position_in_array(method, args, len)?;
                    let ref_ty = Type::make_ref(false, (*elem_ty).clone());
                    let dst = self.new_local("_aget", Type::Optional(Box::new(ref_ty)));
                    self.emit(IrInst::ArrayGet {
                        dst,
                        arr_ptr,
                        index: idx,
                        elem_ty: *elem_ty,
                        len,
                    });
                    Some(dst)
                }
                "contains" | "index_of" => {
                    let arr_ptr = if is_ref {
                        recv
                    } else {
                        let p = self.new_local(
                            "_arr_ptr",
                            Type::Ref {
                                mutable: false,
                                inner: Box::new(Type::Array(elem_ty.clone(), len)),
                            },
                        );
                        self.emit(IrInst::AddrOf {
                            dst: p,
                            place: IrPlace::Local(recv),
                            mutable: false,
                        });
                        p
                    };
                    let (val, val_is_ref) = self.lower_seq_contains_arg(&args[0].value, &elem_ty)?;
                    let position = method.name == "index_of";
                    let dst = self.new_local("_ahas", if position { found_at() } else { Type::Bool });
                    self.emit(IrInst::ArrayContains {
                        dst,
                        position,
                        arr_ptr,
                        val,
                        elem_ty: *elem_ty,
                        len,
                        val_is_ref,
                    });
                    Some(dst)
                }
                _ => None,
            },
            Type::Map(k_ty, v_ty) => match method.name.as_str() {
                "len" => {
                    let dst = self.new_local("_mlen", Type::Int(IntType::Usize));
                    self.emit(IrInst::MapLen {
                        dst,
                        map: recv,
                        key_ty: *k_ty,
                        val_ty: *v_ty,
                        is_ref,
                    });
                    Some(dst)
                }
                "is_empty" => {
                    let l = self.new_local("_mlen", Type::Int(IntType::Usize));
                    self.emit(IrInst::MapLen {
                        dst: l,
                        map: recv,
                        key_ty: *k_ty,
                        val_ty: *v_ty,
                        is_ref,
                    });
                    let z = self.new_local("_z", Type::Int(IntType::Usize));
                    self.emit(IrInst::Const {
                        dst: z,
                        value: IrConst::Int(0, false, IntType::Usize),
                    });
                    let dst = self.new_local("_empty", Type::Bool);
                    self.emit(IrInst::Binary {
                        dst,
                        op: BinaryOp::Eq,
                        left: l,
                        right: z,                        at: Span::default(),
                    });
                    Some(dst)
                }
                "contains" => {
                    let kc = self.lower_map_lookup_key(&args[0].value, &k_ty)?;
                    let dst = self.new_local("_has", Type::Bool);
                    self.emit(IrInst::MapContains {
                        dst,
                        map: recv,
                        key: kc,
                        key_ty: *k_ty,
                        val_ty: *v_ty,
                        is_ref,
                    });
                    Some(dst)
                }
                "get" => {
                    let kc = self.lower_map_lookup_key(&args[0].value, &k_ty)?;
                    let ref_ty = if *v_ty == Type::Str {
                        Type::StrView
                    } else {
                        Type::Ref {
                            mutable: false,
                            inner: v_ty.clone(),
                        }
                    };
                    let dst = self.new_local("_mget", Type::Optional(Box::new(ref_ty)));
                    self.emit(IrInst::MapGet {
                        dst,
                        map: recv,
                        key: kc,
                        key_ty: *k_ty,
                        val_ty: *v_ty,
                        is_ref,
                    });
                    Some(dst)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Lowers a map lookup key (`contains`, `get`, `remove`, read/update `m[k]`).
    /// For `[str: V]` maps, always passes a zero-copy `StrView` (`&str`) to lookup helpers.
    fn lower_map_lookup_key(&mut self, expr: &Expr, k_ty: &Type) -> Option<LocalId> {
        if *k_ty == Type::Str {
            let k = self.lower_expr(expr, None)?;
            if self.locals[k].ty == Type::Str {
                let vw = self.new_local("_kview", Type::StrView);
                self.emit(IrInst::StrAsView {
                    dst: vw,
                    str_val: k,
                    is_ref: false,
                });
                Some(vw)
            } else {
                Some(self.coerce_if_needed(k, &Type::StrView))
            }
        } else if k_ty.is_made_of_keys() && is_place_expr(expr) {
            // A pointer to the key where it is, so nothing is copied.
            let (place, ty, _) = self.lower_place_with_ty(expr)?;
            if matches!(ty, Type::Ref { .. }) {
                let k = self.new_local("_key", ty);
                self.emit(IrInst::LoadPlace { dst: k, place });
                return Some(k);
            }
            if ty != *k_ty {
                let k = self.lower_expr(expr, Some(k_ty))?;
                return Some(self.coerce_if_needed(k, k_ty));
            }
            let k = self.new_local("_key", Type::make_ref(false, ty));
            self.emit(IrInst::AddrOf { dst: k, place, mutable: false });
            Some(k)
        } else {
            let k = self.lower_expr(expr, Some(&item_expected(expr, k_ty)))?;
            if k_ty.is_made_of_keys() && matches!(&self.locals[k].ty, Type::Ref { inner, .. } if **inner == *k_ty) {
                return Some(k);
            }
            Some(self.coerce_if_needed(k, k_ty))
        }
    }

    /// Lowers the key of `m.get_or_insert(key, value)`. The map gets it, so a new key doesn't have to be copied. But a text in
    /// quotes, and the `word` in `word.copy()`, is a `&str` that the map only copies if the key is new.
    fn lower_key_to_insert(&mut self, expr: &Expr, k_ty: &Type) -> Option<LocalId> {
        let late = self.registry.late_copies.get(&self.key);
        if *k_ty != Type::Str || !is_key_to_read(expr, |copy| late.is_some_and(|late| late.contains(copy))) {
            let key = self.lower_expr_move(expr, Some(k_ty))?;
            return Some(self.coerce_if_needed(key, k_ty));
        }
        let key = self.lower_expr(expr, None)?;
        if self.locals[key].ty != Type::Str {
            return Some(self.view_behind_pointers(key));
        }
        let view = self.new_local("_kview", Type::StrView);
        self.emit(IrInst::StrAsView { dst: view, str_val: key, is_ref: false });
        Some(view)
    }

    /// Lowers the target value of `[T].contains(v)` / `[T; N].contains(v)` without copying owned places.
    /// For `str`/`&str`, returns a `StrView` (`val_is_ref = false`). Otherwise returns either a pointer
    /// to `T` (`val_is_ref = true`) or a `T` local (`val_is_ref = false`).
    fn lower_seq_contains_arg(&mut self, expr: &Expr, elem_ty: &Type) -> Option<(LocalId, bool)> {
        if *elem_ty == Type::Str || *elem_ty == Type::StrView {
            let v = self.lower_expr(expr, None)?;
            match &self.locals[v].ty {
                Type::StrView => return Some((v, false)),
                Type::Str => {
                    let vw = self.new_local("_cview", Type::StrView);
                    self.emit(IrInst::StrAsView {
                        dst: vw,
                        str_val: v,
                        is_ref: false,
                    });
                    return Some((vw, false));
                }
                Type::Ref { inner, .. } if **inner == Type::Str => {
                    let vw = self.new_local("_cview", Type::StrView);
                    self.emit(IrInst::StrAsView {
                        dst: vw,
                        str_val: v,
                        is_ref: true,
                    });
                    return Some((vw, false));
                }
                Type::Ref { inner, .. } if **inner == Type::StrView => {
                    let vw = self.new_local("_cview", Type::StrView);
                    self.emit(IrInst::LoadPlace {
                        dst: vw,
                        place: IrPlace::Deref(v),
                    });
                    return Some((vw, false));
                }
                _ => return Some((self.coerce_if_needed(v, &Type::StrView), false)),
            }
        }
        if is_place_expr(expr)
            && let Some((place, ty, _)) = self.lower_place_with_ty(expr)
        {
            if ty == *elem_ty {
                let ptr = self.new_local("_cval_ref", Type::make_ref(false, ty));
                self.emit(IrInst::AddrOf {
                    dst: ptr,
                    place,
                    mutable: false,
                });
                return Some((ptr, true));
            }
            if matches!(&ty, Type::Ref { inner, .. } if **inner == *elem_ty) {
                let ptr = match place {
                    IrPlace::Local(id) => id,
                    other => {
                        let dst = self.new_local("_cval_ref", ty);
                        self.emit(IrInst::LoadPlace { dst, place: other });
                        dst
                    }
                };
                return Some((ptr, true));
            }
            let val = match place {
                IrPlace::Local(id) => id,
                other => {
                    let dst = self.new_local("_cval", ty);
                    self.emit(IrInst::LoadPlace { dst, place: other });
                    dst
                }
            };
            let cv = self.coerce_if_needed(val, elem_ty);
            return Some((cv, false));
        }
        let v = self.lower_expr(expr, Some(&item_expected(expr, elem_ty)))?;
        if matches!(&self.locals[v].ty, Type::Ref { inner, .. } if **inner == *elem_ty) {
            return Some((v, true));
        }
        let cv = self.coerce_if_needed(v, elem_ty);
        Some((cv, false))
    }

    fn lower_field(&mut self, object: &Expr, field: &Ident, span: Span) -> Option<LocalId> {
        // Numeric type constants & unit enum variants
        if let ExprKind::Ident(tname) = &object.kind
            && self.lookup_var(tname).is_none()
        {
            // `int.area`, from an `impl`
            if field.name.contains(IN_MODULE) {
                return self.lower_function(&format!("{tname}.{}", field.name));
            }
            if let Some(it) = IntType::from_name(tname) {
                let ty = Type::Int(it);
                let dst = self.new_local("_c", ty.clone());
                let value = if field.name == "min" {
                    IrConst::NumericMin(ty)
                } else {
                    IrConst::NumericMax(ty)
                };
                self.emit(IrInst::Const { dst, value });
                return Some(dst);
            }
            if let Some(ft) = FloatType::from_name(tname) {
                let ty = Type::Float(ft);
                let dst = self.new_local("_fc", ty.clone());
                let value = match field.name.as_str() {
                    "min" => IrConst::NumericMin(ty),
                    "max" => IrConst::NumericMax(ty),
                    "inf" => IrConst::FloatInf(ft),
                    _ => IrConst::FloatNan(ft),
                };
                self.emit(IrInst::Const { dst, value });
                return Some(dst);
            }
            if let Some(edef) = self.registry.enums.get(tname)
                && let Some(vidx) = edef.variants.iter().position(|v| v.name == field.name)
            {
                let dst = self.new_local("_uvar", Type::Enum(tname.clone()));
                self.emit(IrInst::MakeEnum {
                    dst,
                    enum_name: tname.clone(),
                    variant_idx: vidx,
                    fields: Vec::new(),
                });
                return Some(dst);
            }
            // `User.new`
            return self.lower_function(&format!("{tname}.{}", field.name));
        }

        let (place, fty, _) = self.lower_place_with_ty(&Expr {
            kind: ExprKind::Field {
                object: Box::new(object.clone()),
                field: field.clone(),
            },
            span: Span::default(),
        })?;
        let is_moved = self.registry.moved_fields.get(&self.key).is_some_and(|moved| moved.contains(&span));
        let moved = is_moved.then(|| place.path_in_local().expect("only a field of a local value can be moved"));
        let dst = self.new_local(format!("_{}", field.name), fty);
        self.emit(IrInst::LoadPlace { dst, place });
        if let Some((local, path)) = moved
            && self.needs_drop(&self.locals[dst].ty)
        {
            // Right here, because the rest of the statement can still leave the function.
            let name = format!("_gone_{}", path.join("_"));
            let locals = &mut self.locals;
            let flag = self.moved_parts.flag(local, path, || {
                let id = locals.len();
                locals.push(IrLocal { id, name, ty: Type::Bool });
                id
            });
            self.emit(IrInst::SetFlag { flag, active: true });
            self.register_temp(dst);
        }
        Some(dst)
    }

    fn lower_index(&mut self, object: &Expr, index: &Expr) -> Option<LocalId> {
        if let ExprKind::Range { start, end, with_last } = &index.kind {
            let (place, ty, _) = self.lower_place_with_ty(object)?;
            let (place, ty) = self.place_behind_pointers(place, ty);
            if matches!(unwrap_ref_type(&ty).0, Type::List(_) | Type::Array(..)) {
                let list = self.view_of_list(place, ty);
                let start = self.lower_range_start(start.as_deref())?;
                let (end, last) = match end {
                    Some(end) => self.lower_range_end(end, *with_last).map(|(end, last)| (Some(end), last))?,
                    None => (None, None),
                };
                let dst = self.new_local("_part", self.locals[list].ty.clone());
                self.emit(IrInst::ListSlice { dst, list, start, end, last, checked_opt: false, at: index.span });
                return Some(dst);
            }
            let s = self.new_local("_text", ty.clone());
            self.emit(IrInst::LoadPlace { dst: s, place });
            let (base, is_ref) = unwrap_ref_type(&ty);
            let is_owned = base == Type::Str;
            let a = self.lower_range_start(start.as_deref())?;
            let (b, last) = match end {
                Some(end) => self.lower_range_end(end, *with_last)?,
                None => {
                    let len = self.new_local("_slen", Type::Int(IntType::Usize));
                    self.emit(IrInst::StrLen { dst: len, s, is_owned, is_ref });
                    (len, None)
                }
            };
            let dst = self.new_local("_sslice", Type::StrView);
            self.emit(IrInst::StrSlice {
                dst,
                s,
                is_owned,
                is_ref,
                start: a,
                end: b,
                last,
                checked_opt: false,
                at: index.span,
            });
            return Some(dst);
        }

        let (place, elem_ty, _) = self.lower_place_with_ty(&Expr {
            kind: ExprKind::Index {
                object: Box::new(object.clone()),
                index: Box::new(index.clone()),
            },
            span: Span::default(),
        })?;
        let dst = self.new_local("_elem", elem_ty);
        self.emit(IrInst::LoadPlace { dst, place });
        Some(dst)
    }

    /// `xs.slice(a, b)` of the list or fixed array that is in `place`, or behind a pointer in it.
    fn lower_slice(&mut self, place: IrPlace, ty: Type, args: &[CallArg]) -> Option<LocalId> {
        let (place, ty) = self.place_behind_pointers(place, ty);
        let list = self.view_of_list(place, ty);
        let start = self.lower_index_value(&args[0].value)?;
        let end = Some(self.lower_index_value(&args[1].value)?);
        let dst = self.new_local("_slice", Type::Optional(Box::new(self.locals[list].ty.clone())));
        self.emit(IrInst::ListSlice { dst, list, start, end, last: None, checked_opt: true, at: Span::default() });
        Some(dst)
    }

    /// The position after a range in an index, and with `..=` the type of the last position in it. One that is negative, or
    /// far larger than any list or text, stays as it is. So the message can still show it: see `kr_written_end`.
    fn lower_range_end(&mut self, end: &Expr, with_last: bool) -> Option<(LocalId, Option<IntType>)> {
        let usize_ty = Type::Int(IntType::Usize);
        if with_last
            && let ExprKind::Literal(Literal::Int { value, .. }) = end.kind
            && value < 1 << 62
        {
            let after = self.new_local("_end", usize_ty);
            self.emit(IrInst::Const { dst: after, value: IrConst::Int(value + 1, false, IntType::Usize) });
            return Some((after, Some(IntType::Usize)));
        }
        let mut end = self.lower_index_value(end)?;
        if !with_last {
            return Some((end, None));
        }
        let last_ty = if let Type::Int(ty) = self.locals[end].ty { ty } else { IntType::Usize };
        // A number with 128 bits that doesn't fit becomes the largest `usize`. The cast alone would only leave out its upper half.
        if let Type::Int(IntType::I128 | IntType::U128) = self.locals[end].ty {
            let ty = IntType::U128;
            let wide = self.new_local("_wide", Type::Int(ty));
            self.emit(IrInst::Cast { dst: wide, val: end, to: Type::Int(ty) });
            let largest = self.new_local("_largest", Type::Int(ty));
            self.emit(IrInst::Const { dst: largest, value: IrConst::Int(u128::from(u64::MAX), false, ty) });
            end = self.new_local("_end", Type::Int(ty));
            self.emit(IrInst::IntMath { dst: end, left: wide, right: largest, op: IntMathOp::Min, ty });
        }
        // One more, but only below 2^62. A negative one is far above that, and no list and no text has so many items.
        let last = self.new_local("_last", usize_ty.clone());
        self.emit(IrInst::Cast { dst: last, val: end, to: usize_ty.clone() });
        let most = self.new_local("_most", usize_ty.clone());
        self.emit(IrInst::Const { dst: most, value: IrConst::Int(1 << 62, false, IntType::Usize) });
        let fits = self.new_local("_fits", Type::Bool);
        self.emit(IrInst::Binary { dst: fits, op: BinaryOp::Lt, left: last, right: most, at: Span::default() });
        let one = self.new_local("_one", usize_ty.clone());
        self.emit(IrInst::Cast { dst: one, val: fits, to: usize_ty.clone() });
        let after = self.new_local("_end", usize_ty);
        self.emit(IrInst::Binary { dst: after, op: BinaryOp::Add, left: last, right: one, at: Span::default() });
        Some((after, Some(last_ty)))
    }

    /// The first position of a range in an index: `xs[..3]` starts at 0.
    fn lower_range_start(&mut self, start: Option<&Expr>) -> Option<LocalId> {
        if let Some(start) = start {
            return self.lower_index_value(start);
        }
        let zero = self.new_local("_start", Type::Int(IntType::Usize));
        self.emit(IrInst::Const { dst: zero, value: IrConst::Int(0, false, IntType::Usize) });
        Some(zero)
    }

    /// A `&[T]` of the list or fixed array that is in `place`, or that a pointer in `place` points at.
    fn view_of_list(&mut self, place: IrPlace, ty: Type) -> LocalId {
        let pointer = if let Type::Ref { .. } = ty {
            let pointer = self.new_local("_list", ty);
            self.emit(IrInst::LoadPlace { dst: pointer, place });
            pointer
        } else {
            let pointer = self.new_local("_list", Type::make_ref(false, ty));
            self.emit(IrInst::AddrOf { dst: pointer, place, mutable: false });
            pointer
        };
        let Type::Ref { inner, .. } = self.locals[pointer].ty.clone() else {
            unreachable!("both of them are pointers");
        };
        let (Type::List(item) | Type::Array(item, _)) = *inner else {
            unreachable!("only lists and arrays have parts");
        };
        self.coerce_if_needed(pointer, &Type::make_ref(false, Type::List(item)))
    }

    /// Like `lower_place_with_ty`, but uses `lowered` if the expression was already worked out, so
    /// it never runs twice.
    fn lower_object_place(
        &mut self,
        object: &Expr,
        lowered: Option<LocalId>,
    ) -> Option<(IrPlace, Type, bool)> {
        match lowered {
            Some(value) => Some((IrPlace::Local(value), self.locals[value].ty.clone(), false)),
            None => self.lower_place_with_ty(object),
        }
    }

    fn lower_place_with_ty(&mut self, expr: &Expr) -> Option<(IrPlace, Type, bool)> {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some((id, _)) = self.lookup_var(name) {
                    let ty = self.locals[id].ty.clone();
                    Some((IrPlace::Local(id), ty, false))
                } else if let Some(cdef) = self.registry.consts.get(name) {
                    Some((IrPlace::Const(cdef.name.clone()), cdef.ty.clone(), false))
                } else {
                    let id = self.lower_function(name)?;
                    let ty = self.locals[id].ty.clone();
                    Some((IrPlace::Local(id), ty, false))
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                let ptr = self.lower_expr(inner, None)?;
                let pointee = match &self.locals[ptr].ty {
                    Type::StrView => return Some((IrPlace::Local(self.text_behind(ptr)), Type::Str, false)),
                    Type::Ref { inner, .. } => (**inner).clone(),
                    other => other.clone(),
                };
                Some((IrPlace::Deref(ptr), pointee, false))
            }
            // `E.Nil` and `int.max` are values, not fields of a variable: put them in a temporary.
            ExprKind::Field { object, .. }
                if matches!(
                    &object.kind,
                    ExprKind::Ident(n)
                        if self.lookup_var(n).is_none() && !self.registry.consts.contains_key(n)
                ) =>
            {
                let tmp = self.lower_expr(expr, None)?;
                let ty = self.locals[tmp].ty.clone();
                Some((IrPlace::Local(tmp), ty, false))
            }
            ExprKind::Field { object, field } => {
                let (base, mut cur_ty, _) = self.lower_place_with_ty(object)?;
                let mut derefs = 0usize;
                while let Type::Ref { inner, .. } = cur_ty {
                    cur_ty = *inner;
                    derefs += 1;
                }
                let Type::Struct(sname) = cur_ty else {
                    return None;
                };
                let sdef = self.registry.structs.get(&sname)?;
                let (fidx, (_, fty, _)) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, (n, _, _))| n == &field.name)?;
                Some((
                    IrPlace::Field {
                        base: Box::new(base),
                        struct_name: sname,
                        field_name: field.name.clone(),
                        field_idx: fidx,
                        auto_deref_count: derefs,
                    },
                    fty.clone(),
                    derefs > 0,
                ))
            }
            ExprKind::Index { object, index } if matches!(index.kind, ExprKind::Range { .. }) => {
                let slice = self.lower_index(object, index)?;
                Some((IrPlace::Local(slice), self.locals[slice].ty.clone(), false))
            }
            ExprKind::Index { object, index } => {
                let (base, base_ty, _) = self.lower_list_place(object)?;
                self.lower_item_place(base, base_ty, index)
            }
            _ => {
                // Temporary expression (e.g. `foo().field`): materialize into a local first.
                let tmp = self.lower_expr(expr, None)?;
                let ty = self.locals[tmp].ty.clone();
                Some((IrPlace::Local(tmp), ty, false))
            }
        }
    }

    /// The place of the item at `index` in the list, array or map at `base`.
    fn lower_item_place(
        &mut self,
        base: IrPlace,
        mut cur_ty: Type,
        index: &Expr,
    ) -> Option<(IrPlace, Type, bool)> {
        let mut derefs = 0usize;
        while let Type::Ref { inner, .. } = cur_ty {
            cur_ty = *inner;
            derefs += 1;
        }
        match cur_ty.clone() {
            Type::List(elem_ty) => {
                if let IrPlace::Local(list) = base
                    && let Some(TextParts { text, separator, of_bytes }) = self.take_back_parts(list, !is_plain(index))
                {
                    let index_value = self.lower_index_value(index)?;
                    let dst = self.new_local("_part", Type::StrView);
                    self.emit(IrInst::PartOf { dst, text, separator, index: Some(index_value), at: index.span });
                    let dst = if of_bytes { self.lower_as_bytes(dst) } else { dst };
                    return Some((IrPlace::Local(dst), self.locals[dst].ty.clone(), false));
                }
                let pat = self.extract_index_pattern(index);
                let idx = self.lower_index_value(index)?;
                let elided = match (place_root_local(&base), pat) {
                    (Some(lid), Some(p)) => self.is_bounds_elided(lid, p),
                    _ => false,
                } || place_root_local(&base).is_some_and(|lid| self.is_checked_before(lid, index, 1));
                Some((
                    IrPlace::Index {
                        base: Box::new(base),
                        index: idx,
                        elem_ty: (*elem_ty).clone(),
                        container_ty: cur_ty,
                        auto_deref_count: derefs,
                        bounds_elided: elided,
                        at: index.span,
                    },
                    *elem_ty,
                    derefs > 0,
                ))
            }
            Type::Array(elem_ty, len) => {
                let pat = self.extract_index_pattern(index);
                let const_in_bounds = matches!(
                    &index.kind,
                    ExprKind::Literal(Literal::Int { value, .. }) if *value < len as u128
                );
                let idx = self.lower_index_value(index)?;
                let elided = len > 0
                    && (const_in_bounds
                        || match (place_root_local(&base), pat) {
                            (Some(lid), Some(p)) => self.is_bounds_elided(lid, p),
                            _ => false,
                        }
                        || place_root_local(&base).is_some_and(|lid| self.is_checked_before(lid, index, 1)));
                Some((
                    IrPlace::Index {
                        base: Box::new(base),
                        index: idx,
                        elem_ty: (*elem_ty).clone(),
                        container_ty: cur_ty,
                        auto_deref_count: derefs,
                        bounds_elided: elided,
                        at: index.span,
                    },
                    *elem_ty,
                    derefs > 0,
                ))
            }
            Type::Map(k_ty, v_ty) => {
                let kc = self.lower_map_lookup_key(index, &k_ty)?;
                Some((
                    IrPlace::Index {
                        base: Box::new(base),
                        index: kc,
                        elem_ty: (*v_ty).clone(),
                        container_ty: cur_ty,
                        auto_deref_count: derefs,
                        bounds_elided: false,
                        at: index.span,
                    },
                    *v_ty,
                    derefs > 0,
                ))
            }
            _ => None,
        }
    }

    /// `&mut user.nick else ...`, where `user.nick` is an optional: a `&mut` to the value inside it.
    /// If the optional holds a `&mut` itself, this is that pointer.
    fn lower_mut_optional(&mut self, expr: &Expr) -> Option<MutOptional> {
        let ExprKind::Unary { op: UnaryOp::RefMut, expr: inner } = &expr.kind else {
            return None;
        };
        let (place, opt_ty, _) = self.lower_place_with_ty(inner)?;
        let Type::Optional(held) = opt_ty.clone() else {
            return None;
        };
        let loaded = self.new_local("_opt_load", opt_ty.clone());
        self.emit(IrInst::LoadPlace { dst: loaded, place: place.clone() });
        let is_some = self.new_local("_is_some", Type::Bool);
        self.emit(IrInst::IsSome {
            dst: is_some,
            opt: loaded,
            opt_ty: opt_ty.clone(),
        });
        let some_bb = self.new_block();
        let none_bb = self.new_block();
        self.terminate(IrTerm::Branch {
            cond: is_some,
            then_bb: some_bb,
            else_bb: none_bb,
        });
        self.switch_to(some_bb);
        let whole = self.registry.pointer_sites.contains(&expr.span);
        let pointer = if matches!(*held, Type::Ref { mutable: true, .. }) && !whole {
            let pointer = self.new_local("_unwrapped_mut", *held);
            self.emit(IrInst::UnwrapSome {
                dst: pointer,
                opt: loaded,
                opt_ty,
            });
            pointer
        } else {
            let ty = Type::Ref { mutable: true, inner: held };
            let pointer = self.new_local("_unwrapped_mut", ty);
            self.point_at_some(pointer, place, opt_ty, true);
            pointer
        };
        Some(MutOptional { pointer, some_bb, none_bb })
    }

    /// Finds what is before `else`. A pointer to an optional gives the place behind it.
    fn lower_before_else(&mut self, inner: &Expr) -> Option<BeforeElse> {
        let from_place = matches!(
            inner.kind,
            ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Unary { op: UnaryOp::Deref, .. }
        );
        let mut found = if from_place {
            let (place, ty, _) = self.lower_place_with_ty(inner)?;
            BeforeElse::Place(place, ty)
        } else {
            BeforeElse::Value(self.lower_expr_move(inner, None)?)
        };
        loop {
            let ty = match &found {
                BeforeElse::Place(_, ty) => ty.clone(),
                BeforeElse::Value(id) => self.locals[*id].ty.clone(),
            };
            if !ty.points_at_optional() {
                return Some(found);
            }
            let pointer = match found {
                BeforeElse::Value(id) => id,
                BeforeElse::Place(place, ty) => {
                    let dst = self.new_local("_opt_ptr", ty);
                    self.emit(IrInst::LoadPlace { dst, place });
                    dst
                }
            };
            let Type::Ref { inner, .. } = ty else { unreachable!("only a pointer points at something") };
            found = BeforeElse::Place(IrPlace::Deref(pointer), *inner);
        }
    }

    /// `val.clamp(low, high)`, for numbers of the type `ty`.
    fn lower_clamp(&mut self, val: LocalId, ty: &Type, args: &[CallArg], at: Span) -> Option<LocalId> {
        let low = self.lower_expr(&args[0].value, Some(ty))?;
        let high = self.lower_expr(&args[1].value, Some(ty))?;
        let dst = self.new_local("_clamp", ty.clone());
        self.emit(IrInst::Clamp { dst, val, low, high, at });
        Some(dst)
    }

    fn lower_else_value(
        &mut self,
        inner: &Expr,
        fallback: &Expr,
        expected: Option<&Type>,
    ) -> Option<LocalId> {
        if let Some(found) = self.lower_mut_optional(inner) {
            let out_ty = expected.cloned().unwrap_or(self.locals[found.pointer].ty.clone());
            let dst = self.new_local("_else_val", out_ty.clone());
            let merge_bb = self.new_block();
            let some = self.coerce_if_needed(found.pointer, &out_ty);
            self.emit(IrInst::CopyLocal { dst, src: some });
            self.terminate(IrTerm::Jump(merge_bb));
            self.switch_to(found.none_bb);
            if let Some(other) = self.lower_expr_move(fallback, Some(&out_ty)) {
                let other = self.coerce_if_needed(other, &out_ty);
                self.emit(IrInst::CopyLocal { dst, src: other });
            }
            if !self.terminated {
                self.terminate(IrTerm::Jump(merge_bb));
            }
            self.switch_to(merge_bb);
            return Some(dst);
        }

        // Borrowed-place optional: `u.nick else "x"`, `xs[0] else "z"`, `u.p else &d`, `u.k else &d`.
        let empty = self.flag_of_variable(inner, |name| reads(fallback, name));
        let found = self.lower_before_else(inner)?;
        if let BeforeElse::Place(place, pty) = found.clone()
            && let Type::Optional(opt_inner) = pty.clone()
            && !self.registry.copies_item(&opt_inner, inner.span)
        {
            let loaded = self.new_local("_opt_load", pty.clone());
            self.emit(IrInst::LoadPlace {
                dst: loaded,
                place: place.clone(),
            });
            let is_some = self.new_local("_is_some", Type::Bool);
            self.emit(IrInst::IsSome {
                dst: is_some,
                opt: loaded,
                opt_ty: pty.clone(),
            });
            // `&T` keeps the whole `T`, even when `T` is a pointer.
            let whole = self.registry.pointer_sites.contains(&inner.span);
            let ok_ty = match opt_inner.as_ref() {
                Type::Ref { inner: target, .. } if !whole => Type::make_ref(false, (**target).clone()),
                other => Type::make_ref(false, other.clone()),
            };
            let out_ty = expected.cloned().unwrap_or(ok_ty);
            let dst = self.new_local("_else_val", out_ty.clone());
            let ok_bb = self.new_block();
            let fb_bb = self.new_block();
            let merge_bb = self.new_block();
            self.terminate(IrTerm::Branch {
                cond: is_some,
                then_bb: ok_bb,
                else_bb: fb_bb,
            });

            self.switch_to(ok_bb);
            let unwrapped = match opt_inner.as_ref() {
                Type::Ref { inner: target, .. } if !whole => {
                    let raw = self.new_local("_raw_ref", (*opt_inner).clone());
                    self.emit(IrInst::UnwrapSome {
                        dst: raw,
                        opt: loaded,
                        opt_ty: pty,
                    });
                    let frozen_ty = Type::make_ref(false, (**target).clone());
                    self.coerce_if_needed(raw, &frozen_ty)
                }
                Type::Str => {
                    let ptr_ty = Type::Ref {
                        mutable: false,
                        inner: Box::new(Type::Str),
                    };
                    let tmp = self.new_local("_opt_str_ptr", ptr_ty);
                    self.emit(IrInst::UnwrapSomeRef {
                        dst: tmp,
                        place,
                        opt_ty: pty,
                        mutable: false,
                    });
                    let sv = self.new_local("_opt_sview", Type::StrView);
                    self.emit(IrInst::StrAsView {
                        dst: sv,
                        str_val: tmp,
                        is_ref: true,
                    });
                    sv
                }
                other => {
                    let ref_ty = Type::make_ref(false, other.clone());
                    let rf = self.new_local("_opt_ref", ref_ty);
                    self.point_at_some(rf, place, pty, false);
                    rf
                }
            };
            let uc = self.coerce_if_needed(unwrapped, &out_ty);
            self.emit(IrInst::CopyLocal { dst, src: uc });
            self.terminate(IrTerm::Jump(merge_bb));

            self.switch_to(fb_bb);
            if let Some(fb_id) = self.lower_expr_move(fallback, Some(&out_ty)) {
                let fc = self.coerce_if_needed(fb_id, &out_ty);
                self.consume_temp(fc);
                self.emit(IrInst::CopyLocal { dst, src: fc });
            }
            if !self.terminated {
                self.terminate(IrTerm::Jump(merge_bb));
            }

            self.switch_to(merge_bb);
            return Some(dst);
        }

        // An optional that is copied, such as `int?`. Its place isn't lowered again.
        let scr_id = match found {
            BeforeElse::Place(place, ty) => {
                let copy = self.new_local("_opt_load", ty);
                self.emit(IrInst::LoadPlace { dst: copy, place });
                self.own_copy(copy)
            }
            BeforeElse::Value(id) => id,
        };
        let scr_ty = self.locals[scr_id].ty.clone();
        let ok_bb = self.new_block();
        let fb_bb = self.new_block();
        let merge_bb = self.new_block();

        let (is_present, ok_ty) = match &scr_ty {
            Type::Fallible { ok, .. } => {
                let flag = self.new_local("_is_ok", Type::Bool);
                self.emit(IrInst::IsOk {
                    dst: flag,
                    res: scr_id,
                    res_ty: scr_ty.clone(),
                });
                (flag, (**ok).clone())
            }
            Type::Optional(opt_inner) => {
                let flag = self.new_local("_is_some", Type::Bool);
                self.emit(IrInst::IsSome {
                    dst: flag,
                    opt: scr_id,
                    opt_ty: scr_ty.clone(),
                });
                (flag, (**opt_inner).clone())
            }
            _ => return Some(scr_id),
        };

        let branch = IrTerm::Branch { cond: is_present, then_bb: ok_bb, else_bb: fb_bb };
        if ok_ty == Type::Void {
            // `save() else show()`: neither side gives a value.
            self.terminate(branch);
            self.switch_to(ok_bb);
            self.consume_temp(scr_id);
            self.terminate(IrTerm::Jump(merge_bb));
            self.switch_to(fb_bb);
            self.drop_temp_now(scr_id);
            self.lower_expr_move(fallback, None);
            if !self.terminated {
                self.terminate(IrTerm::Jump(merge_bb));
            }
            self.switch_to(merge_bb);
            return None;
        }

        // In `total(&(two() else other))`, a `&[int; 2]` can be the `&[int]` that is wanted, but the fixed list is no list.
        let is_fixed = matches!((expected, &ok_ty), (Some(Type::List(_)), Type::Array(..)));
        let out_ty = expected.filter(|_| !is_fixed).unwrap_or(&ok_ty).clone();
        let dst = self.new_local("_else_val", out_ty.clone());
        self.terminate(branch);

        self.switch_to(ok_bb);
        self.consume_temp(scr_id);
        let unwrapped = self.new_local("_unwrapped", ok_ty);
        match &scr_ty {
            Type::Fallible { .. } => self.emit(IrInst::UnwrapOk {
                dst: unwrapped,
                res: scr_id,
                res_ty: scr_ty.clone(),
            }),
            Type::Optional(_) => self.emit(IrInst::UnwrapSome {
                dst: unwrapped,
                opt: scr_id,
                opt_ty: scr_ty.clone(),
            }),
            _ => {}
        }
        let uc = self.coerce_if_needed(unwrapped, &out_ty);
        self.consume_temp(uc);
        self.emit(IrInst::CopyLocal { dst, src: uc });
        self.terminate(IrTerm::Jump(merge_bb));

        self.switch_to(fb_bb);
        // Drop any owned error payload inside `scr_id` before evaluating `fallback`.
        self.drop_temp_now(scr_id);
        if let Some(flag) = empty {
            self.emit(IrInst::SetFlag { flag, active: true });
        }
        if let Some(fb_id) = self.lower_expr_move(fallback, Some(&out_ty)) {
            let fc = self.coerce_if_needed(fb_id, &out_ty);
            self.consume_temp(fc);
            self.emit(IrInst::CopyLocal { dst, src: fc });
        }
        if !self.terminated {
            self.terminate(IrTerm::Jump(merge_bb));
        }

        self.switch_to(merge_bb);
        self.register_temp(dst);
        Some(dst)
    }

    /// Lowers the part after `else` with `other`. The new values made for the value before it close as `closes` says. They
    /// are still there when the part is left out, so they stay in the scope.
    fn in_else(&mut self, closes: Closes, other: impl FnOnce(&mut Self)) {
        let scope = self.scopes.len() - 1;
        let mut closed = Vec::new();
        if closes == Closes::BeforeElse {
            self.emit_scope_cleanup(scope);
            closed = std::mem::take(&mut self.scopes[scope].drops);
        }
        other(self);
        if closes == Closes::AfterElse && !self.terminated {
            self.emit_scope_cleanup(scope);
        }
        self.scopes[scope].drops.extend(closed);
    }

    /// The flag that says if `value` has to be freed, if it is a variable and `is_used` is true for its name.
    ///
    /// In `if let x = o { .. }` and `o else ..`, `o` only moves if there is something in it. After the `else`, it is still
    /// there and can get a new value.
    fn flag_of_variable(&self, value: &Expr, is_used: impl Fn(&str) -> bool) -> Option<LocalId> {
        match &value.kind {
            ExprKind::Ident(name) if is_used(name) => self.lookup_var(name)?.1,
            _ => None,
        }
    }

    /// Leaves the function because of the error in `err`, which has another type: `fail f"{err}"` or
    /// `fail AppError.from(err)`.
    fn fail_with(&mut self, err: LocalId, conversion: Conversion, span: Span) {
        // Nobody can write this name.
        const ERROR: &str = "$error";
        let of = |kind: ExprKind| Expr { kind, span };
        let error = of(ExprKind::Ident(ERROR.to_string()));
        let made = match conversion {
            Conversion::Text if TypeRegistry::named(&self.locals[err].ty).is_some() => {
                let name = version_name(TEXT_OF, std::slice::from_ref(&self.locals[err].ty));
                let callee = Box::new(of(ExprKind::Ident(name)));
                ExprKind::Call { callee, args: vec![CallArg { name: None, value: error, span }] }
            }
            Conversion::Text | Conversion::Shown => ExprKind::Format(vec![FormatPart::Value { expr: error, spec: None }]),
            Conversion::From { owner, function, .. } => {
                let object = Box::new(of(ExprKind::Ident(owner)));
                let callee = Box::new(of(ExprKind::Field { object, field: Ident::new(function, span) }));
                ExprKind::Call { callee, args: vec![CallArg { name: None, value: error, span }] }
            }
        };
        self.push_scope();
        let flag = self.needs_drop(&self.locals[err].ty).then(|| {
            let flag = self.new_local("_drop_error", Type::Bool);
            self.emit(IrInst::SetFlag { flag, active: true });
            flag
        });
        let scope = self.scopes.last_mut().unwrap();
        scope.drops.extend(flag.map(|flag| (err, Some(flag))));
        scope.vars.insert(ERROR.to_string(), (err, flag));
        self.lower_stmt(&Stmt { kind: StmtKind::Fail(of(made)), span }, &[]);
        self.pop_scope();
    }

    /// `going_on` is the type that the block gives, or `void` if nobody needs a value. It is `None` if the block leaves.
    fn lower_else_block(
        &mut self,
        inner: &Expr,
        binding: Option<&Ident>,
        block: &Block,
        going_on: Option<Type>,
    ) -> Option<LocalId> {
        let closes = if self.let_else == Some(block.span) { Closes::BeforeElse } else { Closes::Later };
        let empty = self.flag_of_variable(inner, |name| block_reads(block, name));
        let ty = going_on.clone().filter(|ty| *ty != Type::Void);
        let mut of_else = None;
        let found = self.lower_or_else(inner, binding, closes, |me| {
            if let Some(flag) = empty {
                me.emit(IrInst::SetFlag { flag, active: true });
            }
            let value = me.lower_block_stmts(block, ty.as_ref(), ty.is_some());
            if going_on.is_some() {
                of_else = Some((value, me.terminated, me.cur_bb));
            } else if !me.terminated {
                me.terminate(IrTerm::Unreachable);
            }
        });
        let Some((other, is_over, end)) = of_else else {
            return found;
        };
        let merge_bb = self.new_block();
        let dst = ty.map(|ty| self.new_local("_else_val", ty));
        let goes_to_merge = |me: &mut Self, value: Option<LocalId>| {
            if let (Some(dst), Some(value)) = (dst, value) {
                let ty = me.locals[dst].ty.clone();
                let value = me.coerce_if_needed(value, &ty);
                me.consume_temp(value);
                me.emit(IrInst::CopyLocal { dst, src: value });
            }
            me.terminate(IrTerm::Jump(merge_bb));
        };
        goes_to_merge(self, found);
        if !is_over {
            self.switch_to(end);
            goes_to_merge(self, other);
        }
        self.switch_to(merge_bb);
        if let Some(dst) = dst {
            self.register_temp(dst);
        }
        dst
    }

    /// The value in `inner`, which can be `none` or an error. Then `other` comes in its place, with the error in
    /// `binding`. `closes` says when the new values made for `inner` go away.
    fn lower_or_else(
        &mut self,
        inner: &Expr,
        binding: Option<&Ident>,
        closes: Closes,
        other: impl FnOnce(&mut Self),
    ) -> Option<LocalId> {
        if let Some(found) = self.lower_mut_optional(inner) {
            self.switch_to(found.none_bb);
            self.in_else(closes, other);
            self.switch_to(found.some_bb);
            return Some(found.pointer);
        }

        // Special form: `let x = u.opt_field else { return }` where `opt_field: T?` and `!is_auto_copy(T)`.
        // Borrows `&T` (or `&str` for `str?`, or `&Node` for `&mut Node?`) instead of moving out of the field!
        let found = self.lower_before_else(inner)?;
        if let BeforeElse::Place(place, pty) = found.clone()
            && let Type::Optional(opt_inner) = pty.clone()
            && !self.registry.copies_item(&opt_inner, inner.span)
        {
            let loaded = self.new_local("_opt_load", pty.clone());
            self.emit(IrInst::LoadPlace {
                dst: loaded,
                place: place.clone(),
            });
            let is_some = self.new_local("_is_some", Type::Bool);
            self.emit(IrInst::IsSome {
                dst: is_some,
                opt: loaded,
                opt_ty: pty.clone(),
            });
            let ok_bb = self.new_block();
            let err_bb = self.new_block();
            self.terminate(IrTerm::Branch {
                cond: is_some,
                then_bb: ok_bb,
                else_bb: err_bb,
            });
            self.switch_to(err_bb);
            self.in_else(closes, other);
            self.switch_to(ok_bb);
            let whole = self.registry.pointer_sites.contains(&inner.span);
            match opt_inner.as_ref() {
                Type::Ref { inner: target, .. } if !whole => {
                    let raw = self.new_local("_raw_ref", (*opt_inner).clone());
                    self.emit(IrInst::UnwrapSome {
                        dst: raw,
                        opt: loaded,
                        opt_ty: pty,
                    });
                    let frozen_ty = Type::make_ref(false, (**target).clone());
                    return Some(self.coerce_if_needed(raw, &frozen_ty));
                }
                Type::Str => {
                    let ptr_ty = Type::Ref {
                        mutable: false,
                        inner: Box::new(Type::Str),
                    };
                    let tmp = self.new_local("_opt_str_ptr", ptr_ty);
                    self.emit(IrInst::UnwrapSomeRef {
                        dst: tmp,
                        place,
                        opt_ty: pty,
                        mutable: false,
                    });
                    let dst = self.new_local("_opt_sview", Type::StrView);
                    self.emit(IrInst::StrAsView {
                        dst,
                        str_val: tmp,
                        is_ref: true,
                    });
                    return Some(dst);
                }
                other => {
                    let ref_ty = Type::make_ref(false, other.clone());
                    let dst = self.new_local("_opt_ref", ref_ty);
                    self.point_at_some(dst, place, pty, false);
                    return Some(dst);
                }
            }
        }

        // An optional that is copied, such as `int?`. Its place isn't lowered again.
        let scr_id = match found {
            BeforeElse::Place(place, ty) => {
                let copy = self.new_local("_opt_load", ty);
                self.emit(IrInst::LoadPlace { dst: copy, place });
                self.own_copy(copy)
            }
            BeforeElse::Value(id) => id,
        };
        let scr_ty = self.locals[scr_id].ty.clone();
        let ok_bb = self.new_block();
        let err_bb = self.new_block();

        let (is_present, ok_ty, err_ty) = match &scr_ty {
            Type::Fallible { ok, err } => {
                let flag = self.new_local("_is_ok", Type::Bool);
                self.emit(IrInst::IsOk {
                    dst: flag,
                    res: scr_id,
                    res_ty: scr_ty.clone(),
                });
                (flag, (**ok).clone(), Some((**err).clone()))
            }
            Type::Optional(opt_inner) => {
                let flag = self.new_local("_is_some", Type::Bool);
                self.emit(IrInst::IsSome {
                    dst: flag,
                    opt: scr_id,
                    opt_ty: scr_ty.clone(),
                });
                (flag, (**opt_inner).clone(), None)
            }
            _ => return Some(scr_id),
        };

        self.terminate(IrTerm::Branch {
            cond: is_present,
            then_bb: ok_bb,
            else_bb: err_bb,
        });

        self.switch_to(err_bb);
        self.in_else(closes, |me| {
            me.push_scope();
            if let (Some(b), Some(ety)) = (binding, err_ty) {
                me.consume_temp(scr_id);
                let err_local = me.new_local(&b.name, ety.clone());
                me.emit(IrInst::UnwrapErr {
                    dst: err_local,
                    res: scr_id,
                    res_ty: scr_ty.clone(),
                });
                let drop_flag = if me.needs_drop(&ety) {
                    let fl = me.new_local(format!("_drop_{}", b.name), Type::Bool);
                    me.emit(IrInst::SetFlag {
                        flag: fl,
                        active: true,
                    });
                    me.scopes
                        .last_mut()
                        .unwrap()
                        .drops
                        .push((err_local, Some(fl)));
                    Some(fl)
                } else {
                    None
                };
                me.scopes
                    .last_mut()
                    .unwrap()
                    .vars
                    .insert(b.name.clone(), (err_local, drop_flag));
            } else {
                // Unbound error payload: free immediately before entering the handler block.
                me.drop_temp_now(scr_id);
            }
            other(me);
            me.pop_scope();
        });

        self.switch_to(ok_bb);
        self.consume_temp(scr_id);
        if ok_ty == Type::Void {
            return None;
        }
        // `let second = n1.next else { return }`: field of type `&mut Node?` yields read-only `&Node`.
        let final_ty = if matches!(inner.kind, ExprKind::Field { .. })
            && let Type::Ref {
                mutable: true,
                inner: target,
            } = &ok_ty
        {
            Type::Ref {
                mutable: false,
                inner: target.clone(),
            }
        } else {
            ok_ty.clone()
        };

        let raw = self.new_local("_unwrapped", ok_ty);
        match &scr_ty {
            Type::Fallible { .. } => self.emit(IrInst::UnwrapOk {
                dst: raw,
                res: scr_id,
                res_ty: scr_ty,
            }),
            Type::Optional(_) => self.emit(IrInst::UnwrapSome {
                dst: raw,
                opt: scr_id,
                opt_ty: scr_ty,
            }),
            _ => {}
        }
        self.register_temp(raw);
        Some(self.coerce_if_needed(raw, &final_ty))
    }

    fn coerce_if_needed(&mut self, val: LocalId, expected: &Type) -> LocalId {
        let actual = self.locals[val].ty.clone();
        if &actual == expected || expected.is_error() || *expected == Type::Unknown {
            return val;
        }
        // Resolve `Optional(Unknown)` / `List(Unknown)` / `Map(Unknown, Unknown)` in place
        // so no unresolved `Unknown` type remains in `self.locals` or `self.blocks`.
        if has_unknown_ty(&actual) && !has_unknown_ty(expected) {
            self.locals[val].ty = expected.clone();
            let mut sub_fixups: Vec<(LocalId, Type)> = Vec::new();
            for bb in &mut self.blocks {
                for inst in &mut bb.insts {
                    match inst {
                        IrInst::MakeNone { dst, opt_ty } if *dst == val => {
                            *opt_ty = expected.clone();
                        }
                        IrInst::ListNew { dst, elem_ty, .. } if *dst == val => {
                            if let Type::List(et) = expected {
                                *elem_ty = (**et).clone();
                            }
                        }
                        IrInst::ListInit {
                            dst,
                            elem_ty,
                            elems,
                        } if *dst == val => {
                            if let Type::List(et) = expected {
                                *elem_ty = (**et).clone();
                                for &e in elems.iter() {
                                    sub_fixups.push((e, (**et).clone()));
                                }
                            }
                        }
                        IrInst::ArrayInit {
                            dst,
                            elem_ty,
                            elems,
                        } if *dst == val => {
                            if let Type::Array(et, _) = expected {
                                *elem_ty = (**et).clone();
                                for &e in elems.iter() {
                                    sub_fixups.push((e, (**et).clone()));
                                }
                            }
                        }
                        IrInst::ArrayRepeat {
                            dst,
                            elem_ty,
                            val: rv,
                            ..
                        } if *dst == val => {
                            if let Type::Array(et, _) = expected {
                                *elem_ty = (**et).clone();
                                sub_fixups.push((*rv, (**et).clone()));
                            }
                        }
                        IrInst::MapNew {
                            dst,
                            key_ty,
                            val_ty,
                            ..
                        } if *dst == val => {
                            if let Type::Map(kt, vt) = expected {
                                *key_ty = (**kt).clone();
                                *val_ty = (**vt).clone();
                            }
                        }
                        _ => {}
                    }
                }
            }
            for (sub_id, sub_ty) in sub_fixups {
                let _ = self.coerce_if_needed(sub_id, &sub_ty);
            }
            return val;
        }
        // `m.get("b") else 0` is a number. See `follow_fallback` in the checker.
        if let Type::Ref { inner, .. } = &actual
            && actual.behind_pointers() == expected.in_sum()
            && matches!(expected.in_sum(), Type::Int(_) | Type::Float(_) | Type::Bool | Type::Char)
        {
            let dst = self.new_local("_deref", (**inner).clone());
            self.emit(IrInst::LoadPlace { dst, place: IrPlace::Deref(val) });
            return self.coerce_if_needed(dst, expected);
        }
        let is_new = actual != *expected.in_sum() && actual.as_fn().is_some();
        if let Some((_, wanted)) = expected.in_sum().as_closure().filter(|_| is_new) {
            let made = match actual.as_closure() {
                Some(_) => val,
                None => self.closure_from_function(val, wanted),
            };
            let dst = self.new_local("_closure", expected.in_sum().clone());
            self.emit(IrInst::CopyLocal { dst, src: made });
            return self.coerce_if_needed(dst, expected);
        }
        // A function that borrows less than its new type says.
        if let Type::Fn(_) = &actual {
            let wanted = match expected {
                Type::Optional(inner) => inner,
                _ => expected,
            };
            if matches!(wanted, Type::Fn(_)) && *wanted != actual {
                let dst = self.new_local("_fn", wanted.clone());
                self.emit(IrInst::CopyLocal { dst, src: val });
                if self.temp_flags.contains_key(&val) {
                    self.consume_temp(val);
                    self.register_temp(dst);
                }
                return self.coerce_if_needed(dst, expected);
            }
        }
        // Lift `T` into `T?`.
        if let Type::Optional(inner) = expected {
            if inner.as_ref() == &actual {
                self.consume_temp(val);
                let dst = self.new_local("_some", expected.clone());
                self.emit(IrInst::MakeSome {
                    dst,
                    val,
                    opt_ty: expected.clone(),
                });
                self.register_temp(dst);
                return dst;
            }
            // Freeze `&mut T` into `&T?`.
            if goes_as(&actual, inner) {
                let frozen = self.new_local("_freeze", (**inner).clone());
                self.emit(IrInst::CopyLocal {
                    dst: frozen,
                    src: val,
                });
                let dst = self.new_local("_some", expected.clone());
                self.emit(IrInst::MakeSome {
                    dst,
                    val: frozen,
                    opt_ty: expected.clone(),
                });
                return dst;
            }
        }
        // Freeze `&mut T` into `&T`.
        if goes_as(&actual, expected) {
            let dst = self.new_local("_freeze", expected.clone());
            self.emit(IrInst::CopyLocal { dst, src: val });
            return dst;
        }
        // `&mut str` -> `&str`.
        if *expected == Type::StrView
            && let Type::Ref { inner, .. } = &actual
            && **inner == Type::Str
        {
            let dst = self.new_local("_sv", Type::StrView);
            self.emit(IrInst::StrAsView {
                dst,
                str_val: val,
                is_ref: true,
            });
            return dst;
        }
        val
    }
}

fn unwrap_ref_type(ty: &Type) -> (Type, bool) {
    match ty {
        Type::Ref { inner, .. } => ((**inner).clone(), true),
        other => (other.clone(), false),
    }
}

/// True for a `&mut T` where a `&T` is wanted, and for a `&[T; N]` where a `&[T]` is.
fn goes_as(actual: &Type, wanted: &Type) -> bool {
    if let (Type::CPtr { inner: actual, mutable: true }, Type::CPtr { inner: wanted, mutable: false }) = (actual, wanted) {
        return actual == wanted;
    }
    let (Type::Ref { inner: actual, mutable }, Type::Ref { inner: wanted, mutable: false }) = (actual, wanted) else {
        return false;
    };
    match (&**actual, &**wanted) {
        (Type::Array(item, _), Type::List(of)) => item == of,
        _ => *mutable && actual == wanted,
    }
}

/// True if a value of the type `from` can be copied into a place of the type `to`. A function type can
/// have another `from`, also behind a pointer.
fn can_copy(from: &Type, to: &Type) -> bool {
    match (from, to) {
        _ if goes_as(from, to) => true,
        // A `&[T]` is made in another way than a `&mut [T]`.
        (Type::Ref { inner: from, .. }, Type::Ref { inner: to, .. }) => {
            can_copy(from, to) && is_view(from) == is_view(to)
        }
        (Type::Fn(from), Type::Fn(to)) => from.types().eq(to.types()),
        _ => from == to,
    }
}

/// The type to expect on the right side of an operator, with `left` on the left side. A `str` can be compared with a
/// `&str`, so in `name == (short ? "A" : "Ada")` the branches can have another type. The checker wrote that one down.
fn like_the_left<'t>(left: &'t Type, right: &Expr) -> Option<&'t Type> {
    let is_text = matches!(left, Type::Str | Type::StrView);
    let has_branches = matches!(right.kind, ExprKind::Ternary { .. } | ExprKind::If { .. } | ExprKind::When { .. });
    let has_else = matches!(right.kind, ExprKind::ElseValue { .. } | ExprKind::ElseBlock { .. });
    Some(left).filter(|_| !is_text || !has_branches && !has_else)
}

fn is_const_scalar_elem_ty(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Int(_) | Type::Float(_) | Type::Bool | Type::Char | Type::StrView
    )
}

/// Ends the compiler where it would otherwise leave out a part of the program.
fn no_code(at: Span) -> ! {
    panic!("compiler bug: no code was made for the expression at byte {}", at.start)
}

/// True when `expr` designates an addressable memory place (variable, deref, field, or index).
fn is_place_expr(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Ident(_)
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            }
    )
}

/// `xs` in `&xs`, and anything else as it is.
fn behind_borrow(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::Unary { op: UnaryOp::Ref, expr } => expr,
        _ => expr,
    }
}

/// True for a call of a method `split` or `lines`, which can still be a method of the program itself.
fn makes_parts(expr: &Expr) -> bool {
    let ExprKind::Call { callee, .. } = &expr.kind else { return false };
    matches!(&callee.kind, ExprKind::Field { field, .. } if matches!(field.name.as_str(), "split" | "lines"))
}

/// True if finding `index` can't change a variable.
fn is_plain(index: &Expr) -> bool {
    matches!(index.kind, ExprKind::Literal(_) | ExprKind::Ident(_))
}

/// True if `rest` uses the variable `name` only once, for a loop over it. The loop has to be in the same block: inside
/// another loop, the text would be split again each time.
fn is_only_for_one_loop(name: &str, rest: &[Stmt]) -> bool {
    let is_loop = |stmt: &Stmt| match &stmt.kind {
        StmtKind::For { iter, .. } => matches!(&behind_borrow(iter).kind, ExprKind::Ident(n) if n == name),
        _ => false,
    };
    let Some(at) = rest.iter().position(is_loop) else { return false };
    let StmtKind::For { body, .. } = &rest[at].kind else { return false };
    let is_hidden = rest[..at].iter().any(|stmt| matches!(&stmt.kind, StmtKind::Let { name: n, .. } if n.name == name));
    !is_hidden && !stmts_read(&rest[..at], name) && !block_reads(body, name) && !stmts_read(&rest[at + 1..], name)
}

fn unwrap_derefs_ident(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Ident(n) => Some(n.as_str()),
        ExprKind::Unary {
            op: UnaryOp::Deref,
            expr: inner,
        } => unwrap_derefs_ident(inner),
        _ => None,
    }
}

/// Conservatively returns `true` if `block` may change the length of `var_name`
/// (whitelist approach: only read/element indexing and `.len()`/`.is_empty()`/`.get()`
/// on `var_name` are allowed; ANY other reference — including `(*xs).pop()`, `&mut *xs`,
/// reborrowing `let ys = xs`, or passing `xs` to a function — disables bounds-check elision).
fn block_may_mutate_var(block: &Block, var_name: &str) -> bool {
    block.stmts.iter().any(|s| stmt_may_mutate_var(s, var_name))
}

fn stmt_may_mutate_var(stmt: &Stmt, var_name: &str) -> bool {
    match &stmt.kind {
        StmtKind::Let { value, .. } => expr_may_mutate_var(value, var_name),
        StmtKind::Assign { target, value, .. } => {
            expr_may_mutate_var(target, var_name) || expr_may_mutate_var(value, var_name)
        }
        StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
            expr_may_mutate_var(e, var_name)
        }
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
        StmtKind::While { cond, body } => {
            expr_may_mutate_var(cond, var_name) || block_may_mutate_var(body, var_name)
        }
        StmtKind::For { iter, body, .. } => {
            expr_may_mutate_var(iter, var_name) || block_may_mutate_var(body, var_name)
        }
    }
}

/// Puts a `return` before the value of each branch. False if a branch ends without a value or with something else.
fn gives_back(kind: &mut ExprKind) -> bool {
    let of_block = |block: &mut Block| match block.stmts.last_mut() {
        Some(Stmt { kind, .. }) => match kind {
            StmtKind::Expr { expr, has_semi: false } => {
                *kind = StmtKind::Return(Some(expr.clone()));
                true
            }
            StmtKind::Return(_) | StmtKind::Fail(_) => true,
            _ => false,
        },
        None => false,
    };
    match kind {
        ExprKind::Block(block) => of_block(block),
        ExprKind::When { arms, .. } => arms.iter_mut().all(|arm| of_block(&mut arm.body)),
        ExprKind::If { then_branch, else_branch: Some(other), .. } => {
            of_block(then_branch)
                && match &mut **other {
                    ElseBranch::Block(block) | ElseBranch::Named(_, block) => of_block(block),
                    ElseBranch::If(expr) => gives_back(&mut expr.kind),
                }
        }
        _ => false,
    }
}

fn has_steps(parts: &[IrFormatPart]) -> bool {
    parts.iter().any(IrFormatPart::has_steps)
}

fn expr_may_mutate_var(expr: &Expr, var_name: &str) -> bool {
    match &expr.kind {
        // Any bare mention of `var_name` outside a whitelisted read/index position may alias or mutate it.
        ExprKind::Ident(n) => n == var_name,
        ExprKind::Literal(_) => false,
        ExprKind::Format(parts) => {
            let may_mutate = |part: &FormatPart| match part {
                FormatPart::Text(_) => false,
                FormatPart::Value { expr: e, .. } => expr_may_mutate_var(e, var_name),
            };
            parts.iter().any(may_mutate)
        }
        // Whitelisted: element indexing `xs[i]` / `(*xs)[i]` never changes `xs.len()`.
        ExprKind::Index { object, index } => {
            if unwrap_derefs_ident(object) == Some(var_name) {
                expr_may_mutate_var(index, var_name)
            } else {
                expr_may_mutate_var(object, var_name) || expr_may_mutate_var(index, var_name)
            }
        }
        // Whitelisted: read-only/in-place methods that never change length or buffer. The names are enough here: an `impl`
        // can't be for a list, and by now a method that a text has from a trait is called `Trait@module::name`.
        ExprKind::Call { callee, args } => {
            let keeps_length = |name: &str| {
                matches!(
                    name,
                    "len" | "is_empty" | "get" | "first" | "last" | "slice" | "swap" | "contains" | "index_of" | "join" | "byte" | "bytes"
                        | "text" | "sum" | "min" | "max"
                ) || NumberOp::method(name).is_some()
            };
            if let ExprKind::Field { object, field } = &callee.kind
                && keeps_length(&field.name)
                && unwrap_derefs_ident(object) == Some(var_name)
            {
                return args.iter().any(|a| expr_may_mutate_var(&a.value, var_name));
            }
            expr_may_mutate_var(callee, var_name)
                || args.iter().any(|a| expr_may_mutate_var(&a.value, var_name))
        }
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Cast { expr: inner, .. }
        | ExprKind::Field { object: inner, .. }
        | ExprKind::TypeArgs { object: inner, .. }
        | ExprKind::Try(inner) => expr_may_mutate_var(inner, var_name),
        ExprKind::Range { start, end, .. } => start.iter().chain(end).any(|e| expr_may_mutate_var(e, var_name)),
        ExprKind::Binary { left, right, .. }
        | ExprKind::ElseValue {
            expr: left,
            fallback: right,
        } => expr_may_mutate_var(left, var_name) || expr_may_mutate_var(right, var_name),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_may_mutate_var(cond, var_name)
                || expr_may_mutate_var(then_expr, var_name)
                || expr_may_mutate_var(else_expr, var_name)
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_may_mutate_var(cond, var_name)
                || block_may_mutate_var(then_branch, var_name)
                || match else_branch.as_deref() {
                    Some(ElseBranch::Block(b) | ElseBranch::Named(_, b)) => block_may_mutate_var(b, var_name),
                    Some(ElseBranch::If(e)) => expr_may_mutate_var(e, var_name),
                    None => false,
                }
        }
        ExprKind::When { scrutinee, arms } => {
            expr_may_mutate_var(scrutinee, var_name)
                || arms.iter().any(|a| block_may_mutate_var(&a.body, var_name))
        }
        ExprKind::Let { value, .. } => expr_may_mutate_var(value, var_name),
        ExprKind::ElseBlock { expr, block, .. } => {
            expr_may_mutate_var(expr, var_name) || block_may_mutate_var(block, var_name)
        }
        ExprKind::List(xs) => xs.iter().any(|x| expr_may_mutate_var(x, var_name)),
        ExprKind::ArrayRepeat { value, .. } => expr_may_mutate_var(value, var_name),
        ExprKind::Map(es) => es
            .iter()
            .any(|(k, v)| expr_may_mutate_var(k, var_name) || expr_may_mutate_var(v, var_name)),
        ExprKind::Block(b) => block_may_mutate_var(b, var_name),
        ExprKind::Closure(closure) => block_may_mutate_var(&closure.body, var_name),
    }
}

struct VersionReq {
    list_local: LocalId,
    is_str: bool,
    is_owned_str: bool,
    is_ref: bool,
    arr_len: Option<usize>,
    elem_ty: Type,
    need_direct: bool,
    min_sub: Option<u128>,
    max_sub: Option<u128>,
    add_consts: Vec<u128>,
    add_locals: Vec<LocalId>,
}

struct LoopVersionPlan {
    reqs: Vec<VersionReq>,
    scaled: Vec<ScaledReq>,
    min_start: u128,
    fast_rules: Vec<SafeIndexRule>,
}

#[derive(Debug, Clone)]
enum RawLoopIdxPat {
    Direct,
    SubConst(u128),
    AddConst(u128),
    AddVar(String),
}

struct RawLoopAccess {
    var_name: String,
    is_str_byte: bool,
    pat: RawLoopIdxPat,
}

fn place_root_local(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => Some(*id),
        _ => None,
    }
}

/// The whole number or letter that has this place among the values of `ty`.
fn const_of(order: Order, ty: &Type) -> IrConst {
    match ty {
        Type::Char => IrConst::Char(char::from_u32(order as u32).expect("a letter is at each end")),
        Type::Int(int) if int.is_signed() => {
            let number = arm_numbers::as_number(order, ty);
            IrConst::Int(number.unsigned_abs(), number < 0, *int)
        }
        Type::Int(int) => IrConst::Int(order, false, *int),
        _ => unreachable!("only whole numbers and letters have ranges"),
    }
}

fn int_type_max_u128(it: IntType) -> Option<u128> {
    match it {
        IntType::I8 => Some(i8::MAX as u128),
        IntType::I16 => Some(i16::MAX as u128),
        IntType::I32 => Some(i32::MAX as u128),
        IntType::I64 | IntType::Isize => Some(i64::MAX as u128),
        IntType::U8 => Some(u8::MAX as u128),
        IntType::U16 => Some(u16::MAX as u128),
        IntType::U32 => Some(u32::MAX as u128),
        IntType::U64 | IntType::Usize => Some(u64::MAX as u128),
        IntType::I128 | IntType::U128 => None,
    }
}

fn block_has_loops(block: &Block) -> bool {
    block.stmts.iter().any(stmt_has_loops)
}

fn stmt_has_loops(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::While { .. } | StmtKind::For { .. } => true,
        StmtKind::Let { value, .. } => expr_has_loops(value),
        StmtKind::Assign { target, value, .. } => expr_has_loops(target) || expr_has_loops(value),
        StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
            expr_has_loops(e)
        }
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
    }
}

fn expr_has_loops(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(_) | ExprKind::Literal(_) => false,
        ExprKind::Format(parts) => parts.iter().any(|p| match p {
            FormatPart::Text(_) => false,
            FormatPart::Value { expr: e, .. } => expr_has_loops(e),
        }),
        ExprKind::Unary { expr: e, .. }
        | ExprKind::Cast { expr: e, .. }
        | ExprKind::Field { object: e, .. }
        | ExprKind::TypeArgs { object: e, .. }
        | ExprKind::Try(e)
        | ExprKind::ArrayRepeat { value: e, .. } => expr_has_loops(e),
        ExprKind::Range { start, end, .. } => start.iter().chain(end).any(|e| expr_has_loops(e)),
        ExprKind::Binary { left, right, .. }
        | ExprKind::Index {
            object: left,
            index: right,
        }
        | ExprKind::ElseValue {
            expr: left,
            fallback: right,
        } => expr_has_loops(left) || expr_has_loops(right),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => expr_has_loops(cond) || expr_has_loops(then_expr) || expr_has_loops(else_expr),
        ExprKind::Call { callee, args } => {
            expr_has_loops(callee) || args.iter().any(|a| expr_has_loops(&a.value))
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_has_loops(cond)
                || block_has_loops(then_branch)
                || match else_branch.as_deref() {
                    Some(ElseBranch::Block(b) | ElseBranch::Named(_, b)) => block_has_loops(b),
                    Some(ElseBranch::If(e)) => expr_has_loops(e),
                    None => false,
                }
        }
        ExprKind::When { scrutinee, arms } => {
            expr_has_loops(scrutinee) || arms.iter().any(|a| block_has_loops(&a.body))
        }
        ExprKind::Let { value, .. } => expr_has_loops(value),
        ExprKind::ElseBlock { expr, block, .. } => expr_has_loops(expr) || block_has_loops(block),
        ExprKind::List(xs) => xs.iter().any(expr_has_loops),
        ExprKind::Map(es) => es.iter().any(|(k, v)| expr_has_loops(k) || expr_has_loops(v)),
        ExprKind::Block(b) => block_has_loops(b),
        ExprKind::Closure(closure) => block_has_loops(&closure.body),
    }
}

fn block_stmt_count(block: &Block) -> usize {
    block.stmts.iter().map(stmt_count).sum()
}

fn stmt_count(stmt: &Stmt) -> usize {
    1 + match &stmt.kind {
        StmtKind::Let { value, .. } => expr_nested_stmt_count(value),
        StmtKind::Assign { target, value, .. } => {
            expr_nested_stmt_count(target) + expr_nested_stmt_count(value)
        }
        StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
            expr_nested_stmt_count(e)
        }
        StmtKind::While { cond, body } => expr_nested_stmt_count(cond) + block_stmt_count(body),
        StmtKind::For { iter, body, .. } => expr_nested_stmt_count(iter) + block_stmt_count(body),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => 0,
    }
}

fn expr_nested_stmt_count(expr: &Expr) -> usize {
    match &expr.kind {
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_nested_stmt_count(cond)
                + block_stmt_count(then_branch)
                + match else_branch.as_deref() {
                    Some(ElseBranch::Block(b) | ElseBranch::Named(_, b)) => block_stmt_count(b),
                    Some(ElseBranch::If(e)) => 1 + expr_nested_stmt_count(e),
                    None => 0,
                }
        }
        ExprKind::When { scrutinee, arms } => {
            expr_nested_stmt_count(scrutinee)
                + arms.iter().map(|a| block_stmt_count(&a.body)).sum::<usize>()
        }
        ExprKind::Let { value, .. } => expr_nested_stmt_count(value),
        ExprKind::ElseBlock { expr, block, .. } => {
            expr_nested_stmt_count(expr) + block_stmt_count(block)
        }
        ExprKind::Block(b) => block_stmt_count(b),
        ExprKind::Closure(closure) => block_stmt_count(&closure.body),
        _ => 0,
    }
}

fn block_shadows_var(block: &Block, var_name: &str) -> bool {
    block.stmts.iter().any(|s| stmt_shadows_var(s, var_name))
}

fn stmt_shadows_var(stmt: &Stmt, var_name: &str) -> bool {
    match &stmt.kind {
        StmtKind::Let { name, value, .. } => {
            name.name == var_name || expr_shadows_var(value, var_name)
        }
        StmtKind::Assign { target, value, .. } => {
            expr_shadows_var(target, var_name) || expr_shadows_var(value, var_name)
        }
        StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
            expr_shadows_var(e, var_name)
        }
        StmtKind::While { cond, body } => {
            expr_shadows_var(cond, var_name) || block_shadows_var(body, var_name)
        }
        StmtKind::For {
            binding,
            value,
            iter,
            body,
        } => {
            binding.name == var_name
                || value.as_ref().is_some_and(|v| v.name == var_name)
                || expr_shadows_var(iter, var_name)
                || block_shadows_var(body, var_name)
        }
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
    }
}

fn expr_shadows_var(expr: &Expr, var_name: &str) -> bool {
    match &expr.kind {
        ExprKind::Ident(_) | ExprKind::Literal(_) => false,
        ExprKind::Format(parts) => parts.iter().any(|p| match p {
            FormatPart::Text(_) => false,
            FormatPart::Value { expr: e, .. } => expr_shadows_var(e, var_name),
        }),
        ExprKind::Unary { expr: e, .. }
        | ExprKind::Cast { expr: e, .. }
        | ExprKind::Field { object: e, .. }
        | ExprKind::TypeArgs { object: e, .. }
        | ExprKind::Try(e)
        | ExprKind::ArrayRepeat { value: e, .. } => expr_shadows_var(e, var_name),
        ExprKind::Range { start, end, .. } => start.iter().chain(end).any(|e| expr_shadows_var(e, var_name)),
        ExprKind::Binary { left, right, .. }
        | ExprKind::Index {
            object: left,
            index: right,
        }
        | ExprKind::ElseValue {
            expr: left,
            fallback: right,
        } => expr_shadows_var(left, var_name) || expr_shadows_var(right, var_name),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_shadows_var(cond, var_name)
                || expr_shadows_var(then_expr, var_name)
                || expr_shadows_var(else_expr, var_name)
        }
        ExprKind::Call { callee, args } => {
            expr_shadows_var(callee, var_name)
                || args.iter().any(|a| expr_shadows_var(&a.value, var_name))
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_shadows_var(cond, var_name)
                || block_shadows_var(then_branch, var_name)
                || match else_branch.as_deref() {
                    Some(ElseBranch::Block(b)) => block_shadows_var(b, var_name),
                    Some(ElseBranch::Named(name, b)) => name.name == var_name || block_shadows_var(b, var_name),
                    Some(ElseBranch::If(e)) => expr_shadows_var(e, var_name),
                    None => false,
                }
        }
        ExprKind::When { scrutinee, arms } => {
            expr_shadows_var(scrutinee, var_name)
                || arms.iter().any(|a| {
                    let binds = |p: &Pattern| matches!(p, Pattern::Variant { bindings, .. } if bindings.iter().any(|b| b.name == var_name));
                    a.patterns().any(binds) || block_shadows_var(&a.body, var_name)
                })
        }
        ExprKind::Let { name, value, .. } => name.name == var_name || expr_shadows_var(value, var_name),
        ExprKind::ElseBlock {
            expr,
            binding,
            block,
        } => {
            binding.as_ref().is_some_and(|b| b.name == var_name)
                || expr_shadows_var(expr, var_name)
                || block_shadows_var(block, var_name)
        }
        ExprKind::List(xs) => xs.iter().any(|x| expr_shadows_var(x, var_name)),
        ExprKind::Map(es) => es
            .iter()
            .any(|(k, v)| expr_shadows_var(k, var_name) || expr_shadows_var(v, var_name)),
        ExprKind::Block(b) => block_shadows_var(b, var_name),
        ExprKind::Closure(closure) => block_shadows_var(&closure.body, var_name),
    }
}

/// The variable that a place is in: `a` for `a`, `*a`, `a.b` and `a[i]`.
fn root_name(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Ident(name) => Some(name),
        ExprKind::Unary { op: UnaryOp::Deref, expr: inner }
        | ExprKind::Field { object: inner, .. }
        | ExprKind::Index { object: inner, .. } => root_name(inner),
        _ => None,
    }
}

/// The object and the name of a method in a call of it, also with types behind the name, as in `x.read[int]()`.
fn method_of(callee: &Expr) -> Option<(&Expr, &str)> {
    match &callee.kind {
        ExprKind::Field { object, field } => Some((object, &field.name)),
        ExprKind::TypeArgs { object, .. } | ExprKind::Index { object, .. } => method_of(object),
        _ => None,
    }
}

fn parse_raw_loop_idx_pat(index: &Expr, binding_name: &str) -> Option<RawLoopIdxPat> {
    match &index.kind {
        ExprKind::Ident(n) if n == binding_name => Some(RawLoopIdxPat::Direct),
        ExprKind::Binary {
            op: BinaryOp::Sub,
            left,
            right,
        } => {
            if let ExprKind::Ident(n) = &left.kind
                && n == binding_name
                && let ExprKind::Literal(Literal::Int { value, .. }) = &right.kind
            {
                Some(RawLoopIdxPat::SubConst(*value))
            } else {
                None
            }
        }
        ExprKind::Binary {
            op: BinaryOp::Add,
            left,
            right,
        } => match (&left.kind, &right.kind) {
            (ExprKind::Ident(n), ExprKind::Literal(Literal::Int { value, .. }))
            | (ExprKind::Literal(Literal::Int { value, .. }), ExprKind::Ident(n))
                if n == binding_name =>
            {
                Some(RawLoopIdxPat::AddConst(*value))
            }
            (ExprKind::Ident(a), ExprKind::Ident(b)) => {
                if a == binding_name && b != binding_name {
                    Some(RawLoopIdxPat::AddVar(b.clone()))
                } else if b == binding_name && a != binding_name {
                    Some(RawLoopIdxPat::AddVar(a.clone()))
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn collect_loop_index_accesses(block: &Block, binding_name: &str, out: &mut Vec<RawLoopAccess>) {
    for stmt in &block.stmts {
        collect_stmt_index_accesses(stmt, binding_name, out);
    }
}

fn collect_stmt_index_accesses(stmt: &Stmt, binding_name: &str, out: &mut Vec<RawLoopAccess>) {
    match &stmt.kind {
        StmtKind::Let { value, .. } => collect_expr_index_accesses(value, binding_name, out),
        StmtKind::Assign { target, value, .. } => {
            collect_expr_index_accesses(target, binding_name, out);
            collect_expr_index_accesses(value, binding_name, out);
        }
        StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
            collect_expr_index_accesses(e, binding_name, out);
        }
        StmtKind::While { .. }
        | StmtKind::For { .. }
        | StmtKind::Return(None)
        | StmtKind::Break
        | StmtKind::Continue => {}
    }
}

fn collect_expr_index_accesses(expr: &Expr, binding_name: &str, out: &mut Vec<RawLoopAccess>) {
    match &expr.kind {
        ExprKind::Index { object, index } => {
            if let Some(var_name) = unwrap_derefs_ident(object)
                && let Some(pat) = parse_raw_loop_idx_pat(index, binding_name)
            {
                out.push(RawLoopAccess {
                    var_name: var_name.to_string(),
                    is_str_byte: false,
                    pat,
                });
            }
            collect_expr_index_accesses(object, binding_name, out);
            collect_expr_index_accesses(index, binding_name, out);
        }
        ExprKind::Call { callee, args } => {
            if args.len() == 1
                && let ExprKind::Field { object, field } = &callee.kind
                && field.name == "byte"
                && let Some(var_name) = unwrap_derefs_ident(object)
                && let Some(pat) = parse_raw_loop_idx_pat(&args[0].value, binding_name)
            {
                out.push(RawLoopAccess {
                    var_name: var_name.to_string(),
                    is_str_byte: true,
                    pat,
                });
            }
            collect_expr_index_accesses(callee, binding_name, out);
            for a in args {
                collect_expr_index_accesses(&a.value, binding_name, out);
            }
        }
        ExprKind::Ident(_) | ExprKind::Literal(_) => {}
        ExprKind::Format(parts) => {
            for p in parts {
                if let FormatPart::Value { expr: e, .. } = p {
                    collect_expr_index_accesses(e, binding_name, out);
                }
            }
        }
        ExprKind::Unary { expr: e, .. }
        | ExprKind::Cast { expr: e, .. }
        | ExprKind::Field { object: e, .. }
        | ExprKind::TypeArgs { object: e, .. }
        | ExprKind::Try(e)
        | ExprKind::ArrayRepeat { value: e, .. } => {
            collect_expr_index_accesses(e, binding_name, out);
        }
        ExprKind::Range { start, end, .. } => start.iter().chain(end).for_each(|e| {
            collect_expr_index_accesses(e, binding_name, out);
        }),
        ExprKind::Binary { left, right, .. }
        | ExprKind::ElseValue {
            expr: left,
            fallback: right,
        } => {
            collect_expr_index_accesses(left, binding_name, out);
            collect_expr_index_accesses(right, binding_name, out);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_expr_index_accesses(cond, binding_name, out);
            collect_expr_index_accesses(then_expr, binding_name, out);
            collect_expr_index_accesses(else_expr, binding_name, out);
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_expr_index_accesses(cond, binding_name, out);
            collect_loop_index_accesses(then_branch, binding_name, out);
            match else_branch.as_deref() {
                Some(ElseBranch::Block(b) | ElseBranch::Named(_, b)) => collect_loop_index_accesses(b, binding_name, out),
                Some(ElseBranch::If(e)) => collect_expr_index_accesses(e, binding_name, out),
                None => {}
            }
        }
        ExprKind::When { scrutinee, arms } => {
            collect_expr_index_accesses(scrutinee, binding_name, out);
            for a in arms {
                collect_loop_index_accesses(&a.body, binding_name, out);
            }
        }
        ExprKind::Let { value, .. } => collect_expr_index_accesses(value, binding_name, out),
        ExprKind::ElseBlock { expr, block, .. } => {
            collect_expr_index_accesses(expr, binding_name, out);
            collect_loop_index_accesses(block, binding_name, out);
        }
        ExprKind::List(xs) => {
            for x in xs {
                collect_expr_index_accesses(x, binding_name, out);
            }
        }
        ExprKind::Map(es) => {
            for (k, v) in es {
                collect_expr_index_accesses(k, binding_name, out);
                collect_expr_index_accesses(v, binding_name, out);
            }
        }
        ExprKind::Block(b) => collect_loop_index_accesses(b, binding_name, out),
        // Its body is a function of its own.
        ExprKind::Closure(_) => {}
    }
}

/// True for `a && b`, `a || b` and `!(a && b)`.
fn is_logic(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Binary { op, .. } => matches!(op, BinaryOp::And | BinaryOp::Or),
        ExprKind::Unary { op: UnaryOp::Not, expr } => is_logic(expr),
        _ => false,
    }
}

fn is_untyped_num(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Int { suffix: None, .. } | Literal::Float { suffix: None, .. }) => {
            true
        }
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => is_untyped_num(inner),
        _ => false,
    }
}

/// Reassociates integer min/max chains inside innermost loops so loop-independent
/// loads combine before loop-carried loads from buffers written in the same loop:
/// `min(min(indep1, carried), indep2) -> min(min(indep1, indep2), carried)`.
/// Because integer `<`/`<=`/`>`/`>=` is a strict total order, min and max are exact,
/// commutative, and associative for every signed and unsigned integer value.
fn reassociate_loop_carried_minmax(f: &mut IrFunction) {
    if f.loop_regions.is_empty() {
        return;
    }

    let n_blocks = f.blocks.len();
    let mut pred_count = vec![0usize; n_blocks];
    for bb in &f.blocks {
        match &bb.term {
            IrTerm::Jump(t) => pred_count[*t] += 1,
            IrTerm::Branch {
                then_bb, else_bb, ..
            }
            | IrTerm::BranchLikely {
                then_bb, else_bb, ..
            } => {
                pred_count[*then_bb] += 1;
                pred_count[*else_bb] += 1;
            }
            IrTerm::SwitchTag {
                cases, default_bb, ..
            } => {
                for (_, t) in cases {
                    pred_count[*t] += 1;
                }
                pred_count[*default_bb] += 1;
            }
            IrTerm::Return(_) | IrTerm::Unreachable => {}
        }
    }

    let regions = f.loop_regions.clone();
    for region in &regions {
        let body_set: HashSet<BlockId> = region.body_blocks.iter().copied().collect();
        let mut written_containers: HashSet<LocalId> = HashSet::new();
        for &bid in &region.body_blocks {
            for inst in &f.blocks[bid].insts {
                match inst {
                    IrInst::StorePlace { place, .. } => {
                        if let Some(root) = ir_place_indexed_root(place) {
                            written_containers.insert(root);
                        }
                    }
                    IrInst::ListPush { list, .. }
                    | IrInst::ListPop { list, .. }
                    | IrInst::ListChange { list, .. }
                    | IrInst::Reserve { object: list, .. }
                    | IrInst::ListSwap { list, .. } => {
                        if let Some(root) = ir_place_local_root(list) {
                            written_containers.insert(root);
                        }
                    }
                    IrInst::ArraySwap { arr, .. } | IrInst::WriteNumber { data: arr, .. } => {
                        if let Some(root) = ir_place_local_root(arr) {
                            written_containers.insert(root);
                        }
                    }
                    _ => {}
                }
            }
        }
        if written_containers.is_empty() {
            continue;
        }

        for &b0_id in &region.body_blocks {
            let Some(step1) = match_minmax_step(f, b0_id, &body_set, &pred_count) else {
                continue;
            };
            if step1.merge_bb == b0_id
                || step1.merge_bb == step1.then_bb
                || step1.merge_bb == step1.else_bb
                || pred_count[step1.merge_bb] != 2
            {
                continue;
            }
            let Some(step2) = match_minmax_step(f, step1.merge_bb, &body_set, &pred_count) else {
                continue;
            };
            if step2.acc != step1.acc
                || step2.is_min != step1.is_min
                || step2.merge_bb == b0_id
                || step2.merge_bb == step1.merge_bb
                || step2.then_bb == step1.then_bb
                || step2.else_bb == step1.then_bb
            {
                continue;
            }
            let acc = step1.acc;
            let cand1 = step1.cand;
            let cand2 = step2.cand;
            if cand1 == cand2 || cand1 == acc || cand2 == acc {
                continue;
            }

            let m1_id = step1.merge_bb;
            let cmp1_start = step1.cmp_start;
            let cmp2_start = step2.cmp_start;
            if cmp1_start < 2 || cmp2_start == 0 {
                continue;
            }

            // Find the last write to `acc` in `b0` before `cmp1_start`.
            let Some(acc_def_idx) = (0..cmp1_start)
                .rev()
                .find(|&idx| ir_inst_writes_local(&f.blocks[b0_id].insts[idx], acc))
            else {
                continue;
            };
            let split1 = acc_def_idx + 1;
            if split1 >= cmp1_start {
                continue;
            }

            let slice_acc = &f.blocks[b0_id].insts[..split1];
            let slice1 = &f.blocks[b0_id].insts[split1..cmp1_start];
            let slice2 = &f.blocks[m1_id].insts[..cmp2_start];

            if !is_pure_minmax_slice(slice1, acc, &f.locals)
                || !is_pure_minmax_slice(slice2, acc, &f.locals)
            {
                continue;
            }

            let (defs1, reads1) = collect_slice_defs_reads(slice1);
            let (defs2, reads2) = collect_slice_defs_reads(slice2);
            if defs1.contains(&acc)
                || defs2.contains(&acc)
                || reads1.contains(&acc)
                || reads2.contains(&acc)
                || !defs1.is_disjoint(&defs2)
                || !defs1.is_disjoint(&reads2)
                || !defs2.is_disjoint(&reads1)
                || defs1.contains(&cand2)
                || defs2.contains(&cand1)
            {
                continue;
            }

            let acc_carried = slice_loads_from(slice_acc, &written_containers);
            let c1_carried = slice_loads_from(slice1, &written_containers);
            let c2_carried = slice_loads_from(slice2, &written_containers);

            // Case 1: `acc` is loop-independent, `cand1` is loop-carried, `cand2` is loop-independent.
            // Swap step 1 and step 2 so `min(acc, cand2)` runs off the loop-carried critical path.
            if !acc_carried && c1_carried && !c2_carried {
                let s1_owned = slice1.to_vec();
                let s2_owned = slice2.to_vec();
                let cmp1_suffix = rewrite_cmp_suffix(
                    &f.blocks[b0_id].insts[cmp1_start..],
                    cand1,
                    cand2,
                );
                let cmp2_suffix = rewrite_cmp_suffix(
                    &f.blocks[m1_id].insts[cmp2_start..],
                    cand2,
                    cand1,
                );

                let mut new_b0 = f.blocks[b0_id].insts[..split1].to_vec();
                new_b0.extend(s2_owned);
                new_b0.extend(cmp1_suffix);
                f.blocks[b0_id].insts = new_b0;

                let mut new_m1 = s1_owned;
                new_m1.extend(cmp2_suffix);
                f.blocks[m1_id].insts = new_m1;

                replace_then_assign_src(&mut f.blocks[step1.then_bb].insts, cand2);
                replace_then_assign_src(&mut f.blocks[step2.then_bb].insts, cand1);
                continue;
            }

            // Case 2: `acc` itself was initialized from a loop-carried load (`acc = init_val`)
            // while both `cand1` and `cand2` are loop-independent. Combine `cand2` and `cand1`
            // first and combine `init_val` last.
            if acc_carried
                && !c1_carried
                && !c2_carried
                && let IrInst::CopyLocal {
                    dst,
                    src: init_val,
                } = f.blocks[b0_id].insts[acc_def_idx]
                && dst == acc
                && init_val != acc
                && is_pure_minmax_slice(&f.blocks[b0_id].insts[..acc_def_idx], acc, &f.locals)
            {
                let init_slice = &f.blocks[b0_id].insts[..acc_def_idx];
                let (defs0, reads0) = collect_slice_defs_reads(init_slice);
                if !defs0.contains(&acc)
                    && !reads0.contains(&acc)
                    && !defs0.contains(&cand1)
                    && !defs0.contains(&cand2)
                    && !defs1.contains(&cand2)
                    && !defs2.contains(&cand1)
                    && defs0.is_disjoint(&defs1)
                    && defs0.is_disjoint(&reads1)
                    && defs0.is_disjoint(&defs2)
                    && defs0.is_disjoint(&reads2)
                    && defs1.is_disjoint(&reads0)
                    && defs2.is_disjoint(&reads0)
                    && !reads1.contains(&init_val)
                    && !reads2.contains(&init_val)
                {
                    let s0_owned = init_slice.to_vec();
                    let s1_owned = slice1.to_vec();
                    let s2_owned = slice2.to_vec();
                    let cmp1_suffix = f.blocks[b0_id].insts[cmp1_start..].to_vec();
                    let cmp2_suffix = rewrite_cmp_suffix(
                        &f.blocks[m1_id].insts[cmp2_start..],
                        cand2,
                        init_val,
                    );

                    let mut new_b0 = s2_owned;
                    new_b0.push(IrInst::CopyLocal {
                        dst: acc,
                        src: cand2,
                    });
                    new_b0.extend(s1_owned);
                    new_b0.extend(cmp1_suffix);
                    f.blocks[b0_id].insts = new_b0;

                    let mut new_m1 = s0_owned;
                    new_m1.extend(cmp2_suffix);
                    f.blocks[m1_id].insts = new_m1;

                    replace_then_assign_src(&mut f.blocks[step2.then_bb].insts, init_val);
                }
            }
        }
    }
}

fn ir_place_local_root(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => Some(*id),
        IrPlace::Field { base, .. } | IrPlace::Index { base, .. } => ir_place_local_root(base),
        IrPlace::Const(_) => None,
    }
}

fn ir_place_indexed_root(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Index { base, .. } => ir_place_local_root(base),
        IrPlace::Field { base, .. } => ir_place_indexed_root(base),
        _ => None,
    }
}

struct MinMaxStep {
    acc: LocalId,
    cand: LocalId,
    is_min: bool,
    then_bb: BlockId,
    else_bb: BlockId,
    merge_bb: BlockId,
    /// Index in `bb.insts` where the trailing compare-operand copies + `Binary` start.
    cmp_start: usize,
}

fn match_minmax_step(
    f: &IrFunction,
    bb_id: BlockId,
    body_set: &HashSet<BlockId>,
    pred_count: &[usize],
) -> Option<MinMaxStep> {
    let bb = &f.blocks[bb_id];
    let IrTerm::Branch {
        cond,
        then_bb,
        else_bb,
    } = bb.term
    else {
        return None;
    };
    if !body_set.contains(&then_bb) || !body_set.contains(&else_bb) {
        return None;
    }
    let cmp_idx = bb.insts.len().checked_sub(1)?;
    let IrInst::Binary {
        dst,
        op,
        left,
        right,
        ..
    } = bb.insts[cmp_idx]
    else {
        return None;
    };
    if dst != cond || !matches!(f.locals[left].ty, Type::Int(_)) {
        return None;
    }
    if pred_count[then_bb] != 1 {
        return None;
    }
    let t_bb = &f.blocks[then_bb];
    let IrTerm::Jump(merge_bb) = t_bb.term else {
        return None;
    };
    if !body_set.contains(&merge_bb) {
        return None;
    }
    let (acc, cand) = match t_bb.insts.as_slice() {
        [IrInst::CopyLocal { dst, src }] => (*dst, *src),
        [
            IrInst::StorePlace {
                place: IrPlace::Local(dst),
                val,
            },
        ] => (*dst, *val),
        [
            IrInst::CopyLocal { dst: tmp, src },
            IrInst::StorePlace {
                place: IrPlace::Local(dst),
                val,
            },
        ] if val == tmp => (*dst, *src),
        [
            IrInst::CopyLocal { dst: tmp, src },
            IrInst::CopyLocal { dst, src: val },
        ] if val == tmp => (*dst, *src),
        _ => return None,
    };
    if acc == cand {
        return None;
    }
    if else_bb != merge_bb {
        let e_bb = &f.blocks[else_bb];
        if pred_count[else_bb] != 1
            || !e_bb.insts.is_empty()
            || !matches!(e_bb.term, IrTerm::Jump(t) if t == merge_bb)
        {
            return None;
        }
    }

    // Peel up to 2 immediately preceding single-operand `CopyLocal` temps feeding `left`/`right`
    // (lower_expr emits `%t1 = copy cand; %t2 = copy acc; %cmp = %t1 < %t2`).
    let mut cmp_start = cmp_idx;
    let mut eff_left = left;
    let mut eff_right = right;
    for _ in 0..2 {
        if cmp_start == 0 {
            break;
        }
        if let IrInst::CopyLocal { dst: cdst, src: csrc } = bb.insts[cmp_start - 1] {
            if cdst == eff_right && (csrc == acc || csrc == cand) {
                eff_right = csrc;
                cmp_start -= 1;
            } else if cdst == eff_left && (csrc == acc || csrc == cand) {
                eff_left = csrc;
                cmp_start -= 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }

    let is_min = match (op, eff_left == cand && eff_right == acc, eff_left == acc && eff_right == cand) {
        (BinaryOp::Lt | BinaryOp::LtEq, true, false) => true,
        (BinaryOp::Gt | BinaryOp::GtEq, false, true) => true,
        (BinaryOp::Gt | BinaryOp::GtEq, true, false) => false,
        (BinaryOp::Lt | BinaryOp::LtEq, false, true) => false,
        _ => return None,
    };
    Some(MinMaxStep {
        acc,
        cand,
        is_min,
        then_bb,
        else_bb,
        merge_bb,
        cmp_start,
    })
}

fn ir_inst_writes_local(inst: &IrInst, target: LocalId) -> bool {
    match inst {
        IrInst::Const { dst, .. }
        | IrInst::CopyLocal { dst, .. }
        | IrInst::Unary { dst, .. }
        | IrInst::Binary { dst, .. }
        | IrInst::Cast { dst, .. }
        | IrInst::LoadPlace { dst, .. } => *dst == target,
        IrInst::StorePlace {
            place: IrPlace::Local(dst),
            ..
        } => *dst == target,
        _ => false,
    }
}

fn is_pure_minmax_slice(slice: &[IrInst], acc: LocalId, locals: &[IrLocal]) -> bool {
    // Allow arithmetic only when its result feeds an elided-bounds index (proved non-overflowing).
    let mut elided_idx_locals: HashSet<LocalId> = HashSet::new();
    for inst in slice {
        if let IrInst::LoadPlace {
            place:
                IrPlace::Index {
                    index,
                    bounds_elided: true,
                    ..
                },
            ..
        } = inst
        {
            elided_idx_locals.insert(*index);
        }
    }
    for inst in slice {
        match inst {
            IrInst::Const { dst, .. } => {
                if *dst == acc {
                    return false;
                }
            }
            IrInst::CopyLocal { dst, src } => {
                if *dst == acc || *src == acc {
                    return false;
                }
            }
            IrInst::LoadPlace { dst, place } => {
                if *dst == acc {
                    return false;
                }
                match place {
                    IrPlace::Local(id) if *id != acc => {}
                    IrPlace::Index {
                        base,
                        index,
                        bounds_elided: true,
                        ..
                    } if matches!(base.as_ref(), IrPlace::Local(b) | IrPlace::Deref(b) if *b != acc)
                        && *index != acc => {}
                    _ => return false,
                }
            }
            IrInst::Binary {
                dst,
                op: BinaryOp::Add | BinaryOp::Sub,
                left,
                right,
                ..
            } if *dst != acc
                && *left != acc
                && *right != acc
                && elided_idx_locals.contains(dst)
                && matches!(locals[*dst].ty, Type::Int(_)) => {}
            _ => return false,
        }
    }
    true
}

fn collect_slice_defs_reads(slice: &[IrInst]) -> (HashSet<LocalId>, HashSet<LocalId>) {
    let mut defs = HashSet::new();
    let mut reads = HashSet::new();
    for inst in slice {
        match inst {
            IrInst::Const { dst, .. } => {
                defs.insert(*dst);
            }
            IrInst::CopyLocal { dst, src } => {
                defs.insert(*dst);
                reads.insert(*src);
            }
            IrInst::Binary {
                dst, left, right, ..
            } => {
                defs.insert(*dst);
                reads.insert(*left);
                reads.insert(*right);
            }
            IrInst::LoadPlace { dst, place } => {
                defs.insert(*dst);
                match place {
                    IrPlace::Local(id) | IrPlace::Deref(id) => {
                        reads.insert(*id);
                    }
                    IrPlace::Index { base, index, .. } => {
                        if let Some(root) = ir_place_local_root(base) {
                            reads.insert(root);
                        }
                        reads.insert(*index);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    (defs, reads)
}

fn slice_loads_from(slice: &[IrInst], written_containers: &HashSet<LocalId>) -> bool {
    slice.iter().any(|inst| match inst {
        IrInst::LoadPlace { place, .. } => {
            ir_place_indexed_root(place).is_some_and(|r| written_containers.contains(&r))
        }
        _ => false,
    })
}

fn rewrite_cmp_suffix(suffix: &[IrInst], old_op: LocalId, new_op: LocalId) -> Vec<IrInst> {
    suffix
        .iter()
        .map(|inst| match inst.clone() {
            IrInst::CopyLocal { dst, src } => IrInst::CopyLocal {
                dst,
                src: if src == old_op { new_op } else { src },
            },
            IrInst::Binary {
                dst,
                op,
                left,
                right,
                at,
            } => IrInst::Binary {
                dst,
                op,
                left: if left == old_op { new_op } else { left },
                right: if right == old_op { new_op } else { right },
                at,
            },
            other => other,
        })
        .collect()
}

fn replace_then_assign_src(insts: &mut [IrInst], new_src: LocalId) {
    match insts {
        [IrInst::CopyLocal { src, .. }] => *src = new_src,
        [IrInst::StorePlace { val, .. }] => *val = new_src,
        [IrInst::CopyLocal { src, .. }, IrInst::StorePlace { .. }]
        | [IrInst::CopyLocal { src, .. }, IrInst::CopyLocal { .. }] => *src = new_src,
        _ => {}
    }
}

fn resolve_type_for_ir(
    registry: &TypeRegistry,
    te: &TypeExpr,
    _diags: &mut Vec<()>,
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
                Type::Void
            } else if registry.structs.contains_key(name) {
                Type::Struct(name.clone())
            } else if registry.enums.contains_key(name) {
                Type::Enum(name.clone())
            } else {
                Type::Error
            }
        }
        // The checker wrote out every version, so this is the name of an ordinary type.
        TypeKind::Generic { name, args } => {
            let args: Vec<Type> = args.iter().map(|a| resolve_type_for_ir(registry, a, _diags)).collect();
            let full = version_name(&name.name, &args);
            if registry.structs.contains_key(&full) {
                Type::Struct(full)
            } else {
                Type::Enum(full)
            }
        }
        TypeKind::Qualified { .. } | TypeKind::CPart { .. } => Type::Error,
        TypeKind::List(inner) => Type::List(Box::new(resolve_type_for_ir(registry, inner, _diags))),
        TypeKind::Array { elem, len } => Type::Array(
            Box::new(resolve_type_for_ir(registry, elem, _diags)),
            len.checked(),
        ),
        TypeKind::Map(k, v) => Type::Map(
            Box::new(resolve_type_for_ir(registry, k, _diags)),
            Box::new(resolve_type_for_ir(registry, v, _diags)),
        ),
        TypeKind::Ref { mutable, inner } => {
            let r = resolve_type_for_ir(registry, inner, _diags);
            if !mutable && r == Type::Str {
                Type::StrView
            } else {
                Type::Ref {
                    mutable: *mutable,
                    inner: Box::new(r),
                }
            }
        }
        TypeKind::CPtr { mutable, inner } => {
            let inner = Box::new(resolve_type_for_ir(registry, inner, _diags));
            Type::CPtr { mutable: *mutable, inner }
        }
        TypeKind::Optional(inner) => {
            Type::Optional(Box::new(resolve_type_for_ir(registry, inner, _diags)))
        }
        TypeKind::Fails { ok, err } => Type::Fallible {
            ok: Box::new(resolve_type_for_ir(registry, ok, _diags)),
            err: Box::new(resolve_type_for_ir(registry, err, _diags)),
        },
        TypeKind::Fn(f) => {
            let mut part = |ty: &TypeExpr| resolve_type_for_ir(registry, ty, _diags);
            let params = f.params.iter().map(|p| part(&p.ty)).collect();
            let return_type = f.return_type.as_ref().map_or(Type::Void, &mut part);
            let error_type = f.error_type.as_ref().map(part);
            Type::Fn(Box::new(FnType::from_written(f, params, return_type, error_type)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{checker, lexer, parser};

    pub(super) fn lower_src(src: &str) -> IrModule {
        let tokens = lexer::lex(src).expect("lex ok");
        let prog = parser::parse(&tokens).expect("parse ok");
        let reg = checker::check(&prog).expect("check ok");
        let module = lower(&prog, &reg);
        verify(&module).expect("IR verify ok");
        module
    }

    #[test]
    fn lowers_showcase_and_verifies_ir() {
        let src = include_str!("../examples/showcase.kr");
        let module = lower_src(src);
        let text = module.format_ir();
        assert!(text.contains("fn parse_users"));
        assert!(text.contains("switch"));
    }

    /// Every mix of three branches is copied into a place of the type that the checker found.
    /// `verify` refuses a copy between two types.
    #[test]
    fn branches_have_one_type() {
        const TYPES: &str = "fn id[T](x: T) -> T { return x }
fn small() -> u8 { return 1 }
fn maybe() -> u8? { return 1 }
fn text() -> str { return str(\"a\") }
fn maybe_text() -> str? { return str(\"b\") }
";
        let numbers = ["none", "return", "small()", "maybe()", "1", "id(2)"];
        let texts = ["none", "return", "text()", "maybe_text()", "id(text())"];
        let mut accepted = 0;
        for values in [&numbers[..], &texts[..]] {
            let n = values.len();
            for i in 0..n.pow(3) {
                let [a, b, c] = [i / (n * n), i / n % n, i % n].map(|i| values[i]);
                for value in [
                    format!("when n {{ 0 {{ {a} }} 1 {{ {b} }} _ {{ {c} }} }}"),
                    format!("if n > 1 {{ {a} }} else if n > 0 {{ {b} }} else {{ {c} }}"),
                    format!("n > 1 ? {a} : n > 0 ? {b} : {c}"),
                ] {
                    let src = format!("{TYPES}fn main() {{\n    let n = 1\n    let x = {value}\n}}\n");
                    // `return` can't be written after `?`.
                    let Ok(program) = lexer::lex(&src).and_then(|t| parser::parse(&t)) else {
                        continue;
                    };
                    // Most mixes don't fit together, so the checker refuses them.
                    if let Ok(registry) = checker::check(&program) {
                        accepted += 1;
                        let done = verify(&lower(&program, &registry));
                        assert!(done.is_ok(), "{value}: {done:?}");
                    }
                }
            }
        }
        assert_eq!(accepted, 709);
    }

    /// `none` gives the same type whether it comes first or last.
    #[test]
    fn none_fits_any_branch() {
        for value in ["n > 1 ? none : maybe()", "n > 1 ? maybe() : none", "n > 1 ? none : n > 0 ? none : maybe()"] {
            lower_src(&format!(
                "fn maybe() -> u8? {{ return 1 }}
fn main() {{
    let n = 1
    let x = {value}
    let y = x else {{ return }}
    let z: u8 = y
}}"
            ));
        }
        let src = "fn main() { let n = 1; let x = n > 1 ? none : [] }";
        let program = parser::parse(&lexer::lex(src).expect("lex ok")).expect("parse ok");
        let errors = checker::check(&program).expect_err("no type for the items");
        assert!(errors[0].message.starts_with("nothing says what this `[]` will hold"), "{errors:?}");
    }

    #[test]
    fn elides_bounds_check_on_zero_to_len_loop() {
        let src = r#"
fn sum(xs: &[int]) -> int {
    let mut total = 0
    for i in 0..xs.len() {
        total += xs[i]
    }
    return total
}
"#;
        let module = lower_src(src);
        let text = module.format_ir();
        assert!(
            text.contains("/*unchecked*/"),
            "expected bounds-check elision on `0..xs.len()`, got:\n{text}"
        );

        // Mutating `xs` inside `0..xs.len()` must NOT elide bounds checks!
        let mut_src = r#"
fn shrink_loop(xs: &mut [int]) {
    for i in 0..xs.len() {
        let _ = xs.pop()
        print(xs[i])
    }
}
"#;
        let mut_mod = lower_src(mut_src);
        let mut_text = mut_mod.format_ir();
        assert!(
            !mut_text.contains("/*unchecked*/"),
            "must NOT elide bounds check when list is mutated in loop:\n{mut_text}"
        );
    }

    #[test]
    fn preserves_drop_on_overwrite() {
        let src = r#"
struct User { tags: [str] }
fn add_tag(u: &mut User, tag: &str) {
    u.tags.push(tag.copy())
}
fn overwrite(u: &mut User) {
    u.tags = []
}
"#;
        let module = lower_src(src);
        let text = module.format_ir();
        assert!(text.contains("drop_place %0.tags"), "expected drop_place before overwrite, got:\n{text}");
    }

    #[test]
    fn inserts_drop_flags_for_conditional_moves_and_early_return() {
        let src = r#"
struct User { name: str }
fn store(u: User) { print(&u.name) }

fn demo(flag: bool) {
    let a = User(name: str("Alice"))
    if flag {
        store(a)
    }
    let s = str("tmp")
    if flag {
        print(&s)
        return
    }
}
"#;
        let module = lower_src(src);
        let text = module.format_ir();
        assert!(text.contains("flag %"));
        assert!(text.contains("drop %"));
    }

    #[test]
    fn lowers_fixed_arrays_and_elides_bounds_checks() {
        let src = r#"
fn fill_and_read(a: &mut [int; 4]) -> int {
    let mut b = [0; 4]
    for i in 0..a.len() {
        a[i] = i as int
        b[i] = a[i]
    }
    let g = a.get(2) else { return 0 }
    return a[0] + b[3] + *g
}
"#;
        let module = lower_src(src);
        let text = module.format_ir();
        assert!(text.contains("array_repeat<i64; 4>"), "got:\n{text}");
        assert!(text.contains("array_get("), "got:\n{text}");
        // Both `a[i]` (even though `a` is mutated!) and constant `a[0]` / `b[3]` elide bounds checks.
        assert!(
            text.contains("/*unchecked*/"),
            "expected bounds-check elision on fixed array loop and const index:\n{text}"
        );
    }

    #[test]
    fn elides_bounds_checks_with_swap_nonneg_start_and_len_alias() {
        // 1. `xs.swap(...)` never changes `xs.len()`, so `xs[i]` still elides.
        let swap_src = r#"
fn swap_scan(xs: &mut [int]) -> int {
    let mut s = 0
    for i in 0..xs.len() {
        xs.swap(i, 0)
        s += xs[i]
    }
    return s
}
"#;
        let swap_text = lower_src(swap_src).format_ir();
        assert!(
            swap_text.contains("/*unchecked*/"),
            "expected bounds-check elision when loop only calls `.swap()`:\n{swap_text}"
        );

        // 2. Non-negative start literal `1..xs.len()` still elides `xs[i]`.
        let nonneg_src = r#"
fn tail_sum(xs: &[int]) -> int {
    let mut s = 0
    for i in 1..xs.len() {
        s += xs[i]
    }
    return s
}
"#;
        let nonneg_text = lower_src(nonneg_src).format_ir();
        assert!(
            nonneg_text.contains("/*unchecked*/"),
            "expected bounds-check elision on `1..xs.len()`:\n{nonneg_text}"
        );

        // 3. Immutable `let n = xs.len()` alias elides `xs[i]` in `0..n` when `xs` is not resized.
        let alias_src = r#"
fn alias_loop(xs: &mut [int]) -> int {
    let n = xs.len()
    let mut s = 0
    for i in 0..n {
        xs[i] += 1
        s += xs[i]
    }
    return s
}
"#;
        let alias_text = lower_src(alias_src).format_ir();
        assert!(
            alias_text.contains("/*unchecked*/") && !alias_text.contains("branch_likely"),
            "expected static bounds-check elision (no runtime guard) on `let n = xs.len(); for i in 0..n`:\n{alias_text}"
        );

        // 4. Soundness: mutating `xs` after `let n = xs.len()` MUST invalidate the static alias
        // (any `/*unchecked*/` access may only appear behind a runtime `branch_likely` loop-version
        // guard alongside a checked fallback path).
        for (label, bad_src) in [
            (
                "pop_before_loop",
                r#"
fn bad(xs: &mut [int]) -> int {
    let n = xs.len()
    let _ = xs.pop()
    let mut s = 0
    for i in 0..n { s += xs[i] }
    return s
}
"#,
            ),
            (
                "pop_in_enclosing_while",
                r#"
fn bad(xs: &mut [int]) -> int {
    let n = xs.len()
    let mut s = 0
    while xs.len() > 0 {
        for i in 0..n { s += xs[i] }
        let _ = xs.pop()
    }
    return s
}
"#,
            ),
            (
                "mutable_len_alias",
                r#"
fn bad(xs: &[int]) -> int {
    let mut n = xs.len()
    n += 5
    let mut s = 0
    for i in 0..n { s += xs[i] }
    return s
}
"#,
            ),
        ] {
            let bad_text = lower_src(bad_src).format_ir();
            if bad_text.contains("/*unchecked*/") {
                assert!(
                    bad_text.contains("branch_likely")
                        && bad_text
                            .lines()
                            .any(|l| l.contains("load %0[") && !l.contains("/*unchecked*/")),
                    "{label}: static alias was NOT invalidated (missing runtime guard or checked fallback):\n{bad_text}"
                );
            }
        }
    }

    /// `y` in `xs[y + i]` can change through a method, if the method takes `&mut self`.
    #[test]
    fn a_method_can_change_a_number() {
        let checks_before = |call: &str| {
            let src = format!(
                "trait Step {{\n    fn step(&mut self)\n    fn look(&self) -> int\n    fn give(self) -> int\n}}\nimpl Step for int {{\n    \
                 fn step(&mut self) {{ *self += 2 }}\n    fn look(&self) -> int {{ return *self }}\n    fn give(self) -> int {{ return self }}\n}}\n\
                 fn f(xs: &[int], n: int) -> int {{\n    let mut y = n\n    let mut sum = 0\n    for i in 0..3 {{\n        sum += xs[y + i]\n        \
                 {call}\n    }}\n    y += 1\n    return sum + y\n}}\nfn main() {{ print(f(&[1, 2, 3], 0)) }}\n"
            );
            lower_src(&src).format_ir().contains("/*unchecked*/")
        };
        for call in ["sum += 1", "sum += y.look()", "sum += y.give()", "sum += y.abs().min(y)", "sum += y.max(3)"] {
            assert!(checks_before(call), "`{call}` changes nothing");
        }
        for call in ["y += 2", "y.step()", "if sum > 3 { y.step() }", "Step.step(&mut y)"] {
            assert!(!checks_before(call), "`{call}` changes `y`");
        }
    }

    #[test]
    fn lowers_for_lines_as_streaming_lines_next() {
        let stream_src = r#"
fn count_lines(s: &str) -> int {
    let mut n = 0
    for line in s.lines() {
        if line.len() > 0 { n += 1 }
    }
    return n
}
"#;
        let stream_text = lower_src(stream_src).format_ir();
        assert!(
            stream_text.contains("lines_next("),
            "expected streaming `lines_next` for `for line in s.lines()`:\n{stream_text}"
        );
        assert!(
            !stream_text.contains("str_lines("),
            "should not allocate `[&str]` list for `for line in s.lines()`:\n{stream_text}"
        );

        // A user struct with its own `.lines()` method must NOT be lowered as `lines_next`.
        let custom_src = r#"
struct Book {
    nums: [int]
    fn lines(&self) -> [int] { return self.nums.copy() }
}
fn sum_book(b: &Book) -> int {
    let mut s = 0
    for x in b.lines() { s += x }
    return s
}
"#;
        let custom_text = lower_src(custom_src).format_ir();
        assert!(
            !custom_text.contains("lines_next("),
            "must NOT use `lines_next` for user struct `.lines()`:\n{custom_text}"
        );
    }
}
